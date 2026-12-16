// deskvm-net is the network for a deskvm VM: gvproxy's user-mode network (DHCP, DNS, NAT,
// port forwarding) plus an optional private network, Tailscale, Cloudflare WARP or WireGuard,
// that the guest uses without installing anything. Tailnet addresses (or everything, for a WireGuard
// full tunnel) are dialed through the embedded client; the rest goes out through the Mac.
package main

import (
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/netip"
	"os"
	"os/signal"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/containers/gvisor-tap-vsock/pkg/services/dns"
	"github.com/containers/gvisor-tap-vsock/pkg/services/forwarder"
	"github.com/containers/gvisor-tap-vsock/pkg/types"
	"github.com/containers/gvisor-tap-vsock/pkg/virtualnetwork"
	dnswire "github.com/miekg/dns"
)

// Status is what deskvm shows for the private network.
type Status struct {
	Mode    string   `json:"mode"`
	State   string   `json:"state"` // off, starting, needs-login, connected, error
	Name    string   `json:"name,omitempty"`
	IPs     []string `json:"ips,omitempty"`
	AuthURL string   `json:"auth_url,omitempty"`
	Error   string   `json:"error,omitempty"`
	Peers   int      `json:"peers"`
	Detail  string   `json:"detail,omitempty"`
	Search  string   `json:"search,omitempty"` // DNS suffix for short names (Tailscale MagicDNS)
	Paused  bool     `json:"paused"`           // turned off: the guest's traffic goes direct
}

// paused turns the private network off without restarting anything: new connections and DNS
// lookups go direct while it is set (connections already open finish where they are).
var paused atomic.Bool

// Overlay is a private network the guest's traffic can go through.
type Overlay interface {
	Start(ctx context.Context) error
	// Routes reports whether traffic to ip goes through the overlay.
	Routes(ip netip.Addr) bool
	Dial(ctx context.Context, network, address string) (net.Conn, error)
	// Lookup answers a DNS name from the overlay (MagicDNS, or the tunnel's DNS server).
	Lookup(name string) ([]net.IPAddr, bool)
	Status() Status
	Close() error
}

type options struct {
	listenQemu, services, api string
	sshPort                   int
	deviceMAC                 string
	guestIP                   string
	mode, stateDir, hostname  string
	controlURL, keyFile       string
	wgConfig, logFile         string
	pidFile                   string
	egressFile                string
	oauthCA                   string
}

const defaultGuestIP = "192.168.127.2"

func main() {
    if len(os.Args)==4 && os.Args[1]=="workspace-connect" {
        if err:=workspaceConnect(os.Args[2],os.Args[3]);err!=nil{os.Exit(1)}
        return
    }
    if len(os.Args)==2 && os.Args[1]=="workspace-https" {
        if err:=workspaceHTTPS();err!=nil{fmt.Fprintln(os.Stderr,err);os.Exit(1)}
        return
    }
	var o options
	flag.StringVar(&o.listenQemu, "listen-qemu", "", "unix:///path QEMU stream socket for the VM's network")
	flag.StringVar(&o.services, "services", "", "unix:///path gvproxy services API (port forwarding)")
	flag.StringVar(&o.api, "api", "", "unix:///path private network status API")
	flag.IntVar(&o.sshPort, "ssh-port", 0, "forward 127.0.0.1:PORT to the guest's SSH")
	flag.StringVar(&o.deviceMAC, "device-mac", "", "the guest's MAC for the DHCP lease")
	flag.StringVar(&o.guestIP, "guest-ip", defaultGuestIP, "the guest's IPv4 address on its isolated /24 network")
	flag.StringVar(&o.mode, "mode", "none", "private network: none, tailscale, warp, cloudflare, wireguard")
	flag.StringVar(&o.stateDir, "state", "", "directory for the private network's identity")
	flag.StringVar(&o.hostname, "hostname", "deskvm", "the VM's name on the private network")
	flag.StringVar(&o.controlURL, "control-url", "", "custom control server (Headscale) or Cloudflare One team")
	flag.StringVar(&o.keyFile, "key-file", "", "file holding the auth or setup key")
	flag.StringVar(&o.wgConfig, "wg-config", "", "WireGuard wg-quick .conf (Surfshark, Mullvad, Proton, your own)")
	flag.StringVar(&o.logFile, "log-file", "", "log here instead of stderr")
	flag.StringVar(&o.pidFile, "pid-file", "", "write the process id here")
	flag.StringVar(&o.egressFile, "egress", "", "egress policy file (mode open|limited, allow NAME|*.NAME|CIDR); reread on POST /egress/reload")
	flag.StringVar(&o.oauthCA, "oauth-ca", "", "path prefix of the VM's OAuth proxy CA (PREFIX.crt, PREFIX.key; created on first use)")
	startPaused := flag.Bool("paused", false, "start with the private network turned off")
	flag.Parse()
	paused.Store(*startPaused)
	// deskvm starts one helper per VM, and its VMs end with it: when deskvm is gone (killed or
	// crashed, so no clean stop), exit instead of lingering as an orphan.
	go func(parent int) {
		for range time.Tick(2 * time.Second) {
			if os.Getppid() != parent {
				log.Printf("deskvm (pid %d) is gone; exiting", parent)
				os.Exit(0)
			}
		}
	}(os.Getppid())

	if o.logFile != "" {
		f, err := os.OpenFile(o.logFile, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o644)
		if err == nil {
			log.SetOutput(f)
			os.Stderr = f
		}
	}
	if o.pidFile != "" {
		_ = os.WriteFile(o.pidFile, []byte(strconv.Itoa(os.Getpid())), 0o644)
	}
	if err := run(o); err != nil {
		log.Fatal(err)
	}
}

func run(o options) error {
	addr, err := netip.ParseAddr(o.guestIP)
	if err != nil || !addr.Is4() || addr.As4()[3] < 2 || addr.As4()[3] > 253 {
		return fmt.Errorf("invalid guest IPv4 address: %q", o.guestIP)
	}
	guestIP := addr.String()
	subnet := netip.PrefixFrom(addr, 24).Masked().String()
	peer := addr.As4()
	peer[3] = 1
	gatewayIP := netip.AddrFrom4(peer).String()
	peer[3] = 254
	hostIP := netip.AddrFrom4(peer).String()

	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()

	var searchDomains []string
	if o.stateDir != "" {
		if b, err := os.ReadFile(filepath.Join(o.stateDir, "search-domain")); err == nil && len(strings.TrimSpace(string(b))) > 0 {
			searchDomains = []string{strings.TrimSpace(string(b))}
		}
	}
	leases := map[string]string{}
	if o.deviceMAC != "" {
		leases[guestIP] = o.deviceMAC
	}
	forwards := map[string]string{}
	if o.sshPort > 0 {
		forwards[fmt.Sprintf("127.0.0.1:%d", o.sshPort)] = guestIP + ":22"
	}
	config := types.Configuration{
		MTU:               1500,
		Subnet:            subnet,
		GatewayIP:         gatewayIP,
		GatewayMacAddress: "5a:94:ef:e4:0c:dd",
		DHCPStaticLeases:  leases,
		DNSSearchDomains:  searchDomains,
		Forwards:          forwards,
		NAT:               map[string]string{hostIP: "127.0.0.1"},
		GatewayVirtualIPs: []string{hostIP},
		DNS: []types.Zone{{
			Name: "deskvm.internal.",
			Records: []types.Record{
				{Name: "gateway", IP: net.ParseIP(gatewayIP)},
				{Name: "host", IP: net.ParseIP(hostIP)},
			},
		}, {
			Name: "containers.internal.",
			Records: []types.Record{
				{Name: "gateway", IP: net.ParseIP(gatewayIP)},
				{Name: "host", IP: net.ParseIP(hostIP)},
			},
		}},
		Protocol: types.QemuProtocol,
	}
	vn, err := virtualnetwork.New(&config)
	if err != nil {
		return err
	}

	guestDial := func(ctx context.Context, port uint16) (net.Conn, error) {
		return vn.DialContextTCP(ctx, net.JoinHostPort(guestIP, strconv.Itoa(int(port))))
	}

	ov, err := newOverlay(o, guestDial)
	if err != nil {
		return err
	}
	egress := newEgressPolicy(o.egressFile)
	if err := egress.load(); err != nil {
		return fmt.Errorf("egress policy %s: %w", o.egressFile, err)
	}
	dns.Gate = egress.Name
	dns.Learn = egress.Learn
	var direct net.Dialer
	forwarder.Dial = func(ctx context.Context, network, address string) (net.Conn, error) {
		if host, port, err := net.SplitHostPort(address); err == nil {
			if ip, err := netip.ParseAddr(host); err == nil {
				n, _ := strconv.Atoi(port)
				if !egress.Addr(ip, n, network) {
					return nil, fmt.Errorf("egress to %s refused by the VM's policy", address)
				}
			}
		}
		if ov != nil && !paused.Load() {
			host, _, _ := net.SplitHostPort(address)
			if ip, err := netip.ParseAddr(host); err == nil && !ip.IsLoopback() && ov.Routes(ip.Unmap()) {
				return ov.Dial(ctx, network, address)
			}
		}
		return direct.DialContext(ctx, network, address)
	}
	dns.Overlay = func(name string) ([]net.IPAddr, bool) {
		if ov == nil || paused.Load() {
			return nil, false
		}
		return ov.Lookup(name)
	}
	if warp, ok := ov.(*cloudflareOverlay); ok {
		dns.TunnelExchange = func(query *dnswire.Msg) (*dnswire.Msg, bool) {
			if paused.Load() {
				return nil, false
			}
			return warp.exchangeDNS(query), true
		}
	}
	oauth := newOAuthProxy(o.oauthCA)
	forwarder.Intercept = oauth.intercept
	forwarder.AllowDirectICMP = func(addr netip.Addr) bool {
		if !egress.Addr(addr, 0, "icmp") {
			return false
		}
		if _, warp := ov.(*cloudflareOverlay); warp {
			// A full tunnel: external ping would bypass it on the host.
			return paused.Load() || addr.IsLoopback()
		}
		return true
	}
	if ov != nil {
		go func() {
			if err := ov.Start(ctx); err != nil {
				log.Printf("%s: %v", o.mode, err)
			}
		}()
		defer ov.Close()
	}

	if o.services != "" {
		ln, err := listenUnix(o.services)
		if err != nil {
			return err
		}
		go func() { _ = http.Serve(ln, vn.Mux()) }()
	}
	if o.api != "" {
		ln, err := listenUnix(o.api)
		if err != nil {
			return err
		}
		go func() { _ = http.Serve(ln, apiMux(o, ov, egress, oauth)) }()
	}

	ln, err := listenUnix(o.listenQemu)
	if err != nil {
		return err
	}
	go func() {
		for {
			conn, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				if err := vn.AcceptQemu(ctx, conn); err != nil && ctx.Err() == nil {
					log.Printf("vm connection: %v", err)
				}
			}()
		}
	}()
	log.Printf("deskvm-net ready (private network: %s)", o.mode)
	<-ctx.Done()
	return nil
}

func listenUnix(uri string) (net.Listener, error) {
	path := strings.TrimPrefix(uri, "unix://")
	_ = os.Remove(path)
	return net.Listen("unix", path)
}

func readKey(path string) string {
	if path == "" {
		return ""
	}
	b, err := os.ReadFile(path)
	if err != nil {
		return ""
	}
	return strings.TrimSpace(string(b))
}

func newOverlay(o options, guest guestDialer) (Overlay, error) {
	switch o.mode {
	case "", "none":
		return nil, nil
	case "tailscale":
		return newTailscale(o, guest), nil
	case "wireguard":
		return newWireGuard(o)
	case "cloudflare":
		return newCloudflare(o), nil
	case "warp": // Cloudflare WARP: free, WARP+ with a key, or a Cloudflare One team (-control-url)
		return newCloudflare(o), nil
	}
	return nil, fmt.Errorf("unknown private network %q", o.mode)
}

type guestDialer func(ctx context.Context, port uint16) (net.Conn, error)

// apiMux serves GET /status, /status.txt and POST /pause.
func apiMux(o options, ov Overlay, egress *egressPolicy, oauth *oauthProxy) http.Handler {
	mux := http.NewServeMux()
	// GET /egress.txt?after=SEQ&wait=SECONDS: the policy mode and the refusals recorded after
	// SEQ, waiting up to SECONDS (at most 55) for one. See writeEgressText for the format.
	mux.HandleFunc("/egress.txt", func(w http.ResponseWriter, r *http.Request) {
		after, _ := strconv.ParseUint(r.URL.Query().Get("after"), 10, 64)
		wait, _ := strconv.Atoi(r.URL.Query().Get("wait"))
		wait = min(max(wait, 0), 55)
		blocks, latest, limited := egress.Since(after, time.Duration(wait)*time.Second)
		w.Header().Set("Content-Type", "text/plain; charset=utf-8")
		writeEgressText(w, limited, latest, blocks)
	})
	// POST /egress/reload rereads the policy file; it answers "ok" or the error.
	// POST /oauth replaces the OAuth providers served (JSON oauthState; tokens stay in memory).
	// GET /oauth.txt lists them without tokens.
	mux.HandleFunc("/oauth", func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost {
			http.Error(w, "POST only", http.StatusMethodNotAllowed)
			return
		}
		var st oauthState
		if err := json.NewDecoder(io.LimitReader(r.Body, 1<<20)).Decode(&st); err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		if err := oauth.Set(st); err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		log.Printf("oauth: serving %q (version %s)", st.providersText(), st.Version)
		fmt.Fprintln(w, "ok")
	})
	mux.HandleFunc("/oauth.txt", func(w http.ResponseWriter, _ *http.Request) {
		oauth.writeText(w)
	})
	mux.HandleFunc("/egress/reload", func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost {
			http.Error(w, "POST only", http.StatusMethodNotAllowed)
			return
		}
		if err := egress.load(); err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		fmt.Fprintln(w, "ok")
	})
	mux.HandleFunc("/status", func(w http.ResponseWriter, _ *http.Request) {
		st := Status{Mode: o.mode, State: "off"}
		if ov != nil {
			st = ov.Status()
			st.Mode = o.mode
		}
		st.Paused = paused.Load()
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(st)
	})
	// The same as key=value lines, for deskvm (no JSON parser needed there).
	mux.HandleFunc("/status.txt", func(w http.ResponseWriter, _ *http.Request) {
		st := Status{Mode: o.mode, State: "off"}
		if ov != nil {
			st = ov.Status()
			st.Mode = o.mode
		}
		one := func(s string) string { return strings.ReplaceAll(s, "\n", " ") }
		fmt.Fprintf(w, "mode=%s\nstate=%s\nname=%s\nips=%s\nauth_url=%s\nerror=%s\ndetail=%s\npeers=%d\nsearch=%s\npaused=%t\n",
			one(st.Mode), one(st.State), one(st.Name), strings.Join(st.IPs, ","), one(st.AuthURL), one(st.Error), one(st.Detail), st.Peers, one(st.Search), paused.Load())
	})
	// POST /pause with "1" turns the private network off, "0" back on; it answers the new state.
	mux.HandleFunc("/pause", func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost {
			b, _ := io.ReadAll(io.LimitReader(r.Body, 16))
			paused.Store(strings.TrimSpace(string(b)) == "1")
		}
		fmt.Fprintf(w, "paused=%t\n", paused.Load())
	})
	return mux
}

// pipe copies both ways until either side closes.
func pipe(a, b net.Conn) {
	var once sync.Once
	done := func() { once.Do(func() { a.Close(); b.Close() }) }
	go func() { _, _ = io.Copy(a, b); done() }()
	_, _ = io.Copy(b, a)
	done()
}

// serveInbound accepts connections from the private network and hands them to the guest.
func serveInbound(ctx context.Context, ln net.Listener, port uint16, guest guestDialer) {
	for {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		go func() {
			dctx, cancel := context.WithTimeout(ctx, 10*time.Second)
			defer cancel()
			g, err := guest(dctx, port)
			if err != nil {
				c.Close()
				return
			}
			pipe(c, g)
		}()
	}
}

func normName(name string) string {
	return strings.ToLower(strings.TrimSuffix(name, "."))
}
