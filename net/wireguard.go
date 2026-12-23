package main

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/hex"
	"fmt"
	"log"
	"net"
	"net/netip"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"

	"golang.zx2c4.com/wireguard/conn"
	"golang.zx2c4.com/wireguard/device"
	"golang.zx2c4.com/wireguard/tun/netstack"
)

// wireguardOverlay sends the guest's traffic through a WireGuard tunnel (any provider that
// gives you a wg-quick .conf: Surfshark, Mullvad, Proton, your own server). Userspace, no root.
type wireguardOverlay struct {
	o       options
	cfg     *wgConfig
	tnet    *netstack.Net
	dev     *device.Device
	mu      sync.Mutex
	st      Status
	started bool
	bind    conn.Bind // nil: the default UDP bind
	hint    string    // shown while no handshake has ever arrived
	rx, tx  int64     // bytes received and sent, as of the last refresh
	rxAt    time.Time // when rx last grew
	txAtRx  int64     // tx when rx last grew
	ep      string    // the peer's endpoint, as the device last reported it
	rotates bool      // another loop starts this tunnel's fresh flows (WARP)

	clock func() (time.Time, time.Duration) // for sleepWatch; nil: the Mac's clocks
}

type wgConfig struct {
	privateKey string
	addresses  []netip.Addr
	dns        []netip.Addr
	mtu        int
	peers      []wgPeer
}

type wgPeer struct {
	publicKey, presharedKey, endpoint string
	allowed                           []netip.Prefix
	keepalive                         int
}

func newWireGuard(o options) (*wireguardOverlay, error) {
	cfg, err := parseWGConfig(o.wgConfig)
	if err != nil {
		return nil, fmt.Errorf("WireGuard config: %w", err)
	}
	return &wireguardOverlay{o: o, cfg: cfg, st: Status{State: "starting"}}, nil
}

// parseWGConfig reads the wg-quick format.
func parseWGConfig(path string) (*wgConfig, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	c := &wgConfig{mtu: 1420}
	section := ""
	sc := bufio.NewScanner(f)
	for sc.Scan() {
		line := strings.TrimSpace(sc.Text())
		if i := strings.IndexByte(line, '#'); i >= 0 {
			line = strings.TrimSpace(line[:i])
		}
		if line == "" {
			continue
		}
		if strings.HasPrefix(line, "[") {
			section = strings.ToLower(strings.Trim(line, "[]"))
			if section == "peer" {
				c.peers = append(c.peers, wgPeer{})
			}
			continue
		}
		k, v, ok := strings.Cut(line, "=")
		if !ok {
			continue
		}
		k, v = strings.ToLower(strings.TrimSpace(k)), strings.TrimSpace(v)
		list := func() []string {
			var out []string
			for _, x := range strings.Split(v, ",") {
				if x = strings.TrimSpace(x); x != "" {
					out = append(out, x)
				}
			}
			return out
		}
		switch section {
		case "interface":
			switch k {
			case "privatekey":
				c.privateKey = v
			case "address":
				for _, a := range list() {
					p, err := netip.ParsePrefix(a)
					if err != nil {
						addr, err2 := netip.ParseAddr(a)
						if err2 != nil {
							return nil, fmt.Errorf("Address %q: %v", a, err)
						}
						c.addresses = append(c.addresses, addr)
						continue
					}
					c.addresses = append(c.addresses, p.Addr())
				}
			case "dns":
				for _, a := range list() {
					if addr, err := netip.ParseAddr(a); err == nil {
						c.dns = append(c.dns, addr)
					}
				}
			case "mtu":
				if m, err := strconv.Atoi(v); err == nil && m > 0 {
					c.mtu = m
				}
			}
		case "peer":
			p := &c.peers[len(c.peers)-1]
			switch k {
			case "publickey":
				p.publicKey = v
			case "presharedkey":
				p.presharedKey = v
			case "endpoint":
				p.endpoint = v
			case "allowedips":
				for _, a := range list() {
					pr, err := netip.ParsePrefix(a)
					if err != nil {
						return nil, fmt.Errorf("AllowedIPs %q: %v", a, err)
					}
					p.allowed = append(p.allowed, pr)
				}
			case "persistentkeepalive":
				p.keepalive, _ = strconv.Atoi(v)
			}
		}
	}
	if c.privateKey == "" || len(c.addresses) == 0 || len(c.peers) == 0 {
		return nil, fmt.Errorf("needs [Interface] PrivateKey and Address, and a [Peer]")
	}
	return c, sc.Err()
}

func b64hex(s string) (string, error) {
	b, err := base64.StdEncoding.DecodeString(s)
	if err != nil || len(b) != 32 {
		return "", fmt.Errorf("bad key")
	}
	return hex.EncodeToString(b), nil
}

func (w *wireguardOverlay) Start(ctx context.Context) error {
	mtu := w.cfg.mtu
	if len(w.cfg.peers) > 0 && w.cfg.peers[0].endpoint != "" {
		if fit, via, ok := routeMTU(w.cfg.peers[0].endpoint); ok && fit < mtu {
			log.Printf("wireguard: %s carries %d-byte packets; tunnel MTU %d instead of %d", via, fit+wgOverhead, fit, mtu)
			mtu = fit
		}
	}
	tdev, tnet, err := netstack.CreateNetTUN(w.cfg.addresses, w.cfg.dns, mtu)
	if err != nil {
		return w.fail(err)
	}
	bind := w.bind
	if bind == nil {
		bind = conn.NewDefaultBind()
	}
	dev := device.NewDevice(tdev, bind, device.NewLogger(device.LogLevelError, "wireguard: "))
	var uapi strings.Builder
	pk, err := b64hex(w.cfg.privateKey)
	if err != nil {
		return w.fail(fmt.Errorf("PrivateKey: %v", err))
	}
	fmt.Fprintf(&uapi, "private_key=%s\n", pk)
	for _, p := range w.cfg.peers {
		pub, err := b64hex(p.publicKey)
		if err != nil {
			return w.fail(fmt.Errorf("PublicKey: %v", err))
		}
		fmt.Fprintf(&uapi, "public_key=%s\n", pub)
		if p.presharedKey != "" {
			psk, err := b64hex(p.presharedKey)
			if err != nil {
				return w.fail(fmt.Errorf("PresharedKey: %v", err))
			}
			fmt.Fprintf(&uapi, "preshared_key=%s\n", psk)
		}
		if p.endpoint != "" {
			ua, err := net.ResolveUDPAddr("udp", p.endpoint)
			if err != nil {
				return w.fail(fmt.Errorf("Endpoint %s: %v", p.endpoint, err))
			}
			fmt.Fprintf(&uapi, "endpoint=%s\n", ua.String())
		}
		keep := p.keepalive
		if keep == 0 {
			keep = 25 // behind the Mac's NAT
		}
		fmt.Fprintf(&uapi, "persistent_keepalive_interval=%d\n", keep)
		for _, a := range p.allowed {
			fmt.Fprintf(&uapi, "allowed_ip=%s\n", a.String())
		}
	}
	if err := dev.IpcSet(uapi.String()); err != nil {
		return w.fail(err)
	}
	if err := dev.Up(); err != nil {
		return w.fail(err)
	}
	w.mu.Lock()
	w.dev, w.tnet, w.started = dev, tnet, true
	w.mu.Unlock()
	watch := sleepWatch{clock: w.clock}
	watch.slept()
	recovering, broken, rounds := false, false, 0
	for {
		w.refresh()
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(3 * time.Second):
		}
		if w.rotates || len(w.cfg.peers) == 0 || w.cfg.peers[0].endpoint == "" {
			continue
		}
		// After the Mac slept the tunnel's old flow is usually dead. Start a fresh one, and
		// another every 6 seconds until the server answers: the Mac's own network needs a moment.
		if asleep := watch.slept(); asleep > 0 {
			log.Printf("wireguard: the Mac slept for %s; new local port and handshake", asleep.Round(time.Second))
			recovering, broken, rounds = true, true, 0
		} else if recovering && !broken && w.Status().State == "connected" {
			recovering = false
		}
		if !recovering {
			continue
		}
		// A flow that failed to start (the server's name does not resolve yet) leaves the old
		// session's status behind: that is not an answer, so try again on the next round.
		if broken || rounds%2 == 0 {
			err := freshFlow(w, dev, w.cfg.peers[0].endpoint)
			if broken = err != nil; broken {
				log.Printf("wireguard: %v", err)
			}
		}
		rounds++
	}
}

func (w *wireguardOverlay) fail(err error) error {
	w.mu.Lock()
	w.st = Status{State: "error", Error: err.Error()}
	w.mu.Unlock()
	return err
}

// refresh reads the handshake time: a handshake in the last 3 minutes means connected.
func (w *wireguardOverlay) refresh() {
	out, err := w.dev.IpcGet()
	if err != nil {
		return
	}
	var newest int64
	var rx, tx int64
	var ep string
	for _, l := range strings.Split(out, "\n") {
		k, v, _ := strings.Cut(l, "=")
		n, _ := strconv.ParseInt(v, 10, 64)
		switch k {
		case "endpoint":
			ep = v
		case "last_handshake_time_sec":
			if n > newest {
				newest = n
			}
		case "rx_bytes":
			rx += n
		case "tx_bytes":
			tx += n
		}
	}
	st := Status{State: "starting", Peers: len(w.cfg.peers)}
	for _, a := range w.cfg.addresses {
		st.IPs = append(st.IPs, a.String())
	}
	if len(w.cfg.peers) > 0 {
		st.Name = w.cfg.peers[0].endpoint
	}
	if newest > 0 && time.Since(time.Unix(newest, 0)) < 3*time.Minute {
		st.State = "connected"
	} else if newest == 0 {
		st.Detail = "waiting for the server's handshake"
		w.mu.Lock()
		if w.hint != "" {
			st.Detail = w.hint
		}
		w.mu.Unlock()
	}
	st.Detail = strings.TrimSpace(fmt.Sprintf("%s %s in, %s out", st.Detail, human(rx), human(tx)))
	w.mu.Lock()
	w.st = st
	if rx != w.rx {
		w.rx, w.rxAt, w.txAtRx = rx, time.Now(), tx
	}
	w.tx, w.ep = tx, ep
	w.mu.Unlock()
}

// stalled says the tunnel has sent more than keepalives since it last received anything, at
// least pathQuiet ago (as of the last refresh, every 3 seconds): traffic goes out and nothing
// comes back. An idle tunnel is never stalled.
func (w *wireguardOverlay) stalled() bool {
	w.mu.Lock()
	defer w.mu.Unlock()
	return stalledAt(time.Since(w.rxAt), w.tx-w.txAtRx, !w.rxAt.IsZero())
}

func stalledAt(quiet time.Duration, unanswered int64, received bool) bool {
	if !received || quiet < pathQuiet {
		return false
	}
	// A keepalive is 32 bytes every 25 seconds, and the server does not answer it.
	return unanswered > 32*(int64(quiet/(25*time.Second))+1)
}

// endpoint is the peer's endpoint as the device last reported it.
func (w *wireguardOverlay) endpoint() string {
	w.mu.Lock()
	defer w.mu.Unlock()
	return w.ep
}

func human(n int64) string {
	switch {
	case n >= 1<<30:
		return fmt.Sprintf("%.1f GB", float64(n)/(1<<30))
	case n >= 1<<20:
		return fmt.Sprintf("%.1f MB", float64(n)/(1<<20))
	case n >= 1<<10:
		return fmt.Sprintf("%.0f KB", float64(n)/(1<<10))
	}
	return fmt.Sprintf("%d B", n)
}

func (w *wireguardOverlay) Routes(ip netip.Addr) bool {
	w.mu.Lock()
	ok := w.started
	w.mu.Unlock()
	if !ok {
		// Until the tunnel is up, a full tunnel must not leak out through the Mac.
		return w.fullTunnel()
	}
	for _, p := range w.cfg.peers {
		for _, a := range p.allowed {
			if a.Contains(ip) {
				return true
			}
		}
	}
	return false
}

func (w *wireguardOverlay) fullTunnel() bool {
	for _, p := range w.cfg.peers {
		for _, a := range p.allowed {
			if a.Bits() == 0 {
				return true
			}
		}
	}
	return false
}

func (w *wireguardOverlay) Dial(ctx context.Context, network, address string) (net.Conn, error) {
	w.mu.Lock()
	tn := w.tnet
	w.mu.Unlock()
	if tn == nil {
		return nil, fmt.Errorf("the WireGuard tunnel is not up yet")
	}
	return tn.DialContext(ctx, network, address)
}

// Lookup resolves every name through the tunnel's DNS server, so DNS does not leak.
func (w *wireguardOverlay) Lookup(name string) ([]net.IPAddr, bool) {
	if len(w.cfg.dns) == 0 {
		return nil, false
	}
	w.mu.Lock()
	tn := w.tnet
	w.mu.Unlock()
	if tn == nil {
		return nil, true
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	hosts, err := tn.LookupContextHost(ctx, normName(name))
	if err != nil {
		return nil, true
	}
	var out []net.IPAddr
	for _, h := range hosts {
		if ip := net.ParseIP(h); ip != nil {
			out = append(out, net.IPAddr{IP: ip})
		}
	}
	return out, true
}

func (w *wireguardOverlay) Status() Status {
	w.mu.Lock()
	defer w.mu.Unlock()
	return w.st
}

func (w *wireguardOverlay) Close() error {
	if w.dev != nil {
		w.dev.Close()
	}
	return nil
}

// wgOverhead is what WireGuard adds to each packet: 40 (IPv6) + 8 (UDP) + 32 (WireGuard).
const wgOverhead = 80

// routeMTU is the largest tunnel MTU whose packets fit the Mac interface that carries them to
// endpoint, and that interface's name. A VPN on the Mac often has a smaller MTU than the
// tunnel's own, and packets that do not fit vanish without an error: every connection then
// stalls for seconds while the far end's TCP gives up on full-size segments.
func routeMTU(endpoint string) (int, string, bool) {
	c, err := net.Dial("udp", endpoint) // picks the route; sends nothing
	if err != nil {
		return 0, "", false
	}
	local := c.LocalAddr().(*net.UDPAddr).IP
	_ = c.Close()
	ifs, err := net.Interfaces()
	if err != nil {
		return 0, "", false
	}
	for _, ifc := range ifs {
		addrs, _ := ifc.Addrs()
		for _, a := range addrs {
			if ipn, ok := a.(*net.IPNet); ok && ipn.IP.Equal(local) {
				return fitMTU(ifc.MTU), ifc.Name, true
			}
		}
	}
	return 0, "", false
}

// fitMTU is the tunnel MTU for a carrying interface's MTU, never below IPv4's 576.
func fitMTU(ifaceMTU int) int {
	return max(ifaceMTU-wgOverhead, 576)
}

// restartPeer removes the first peer and adds it again at endpoint. The device forgets the
// session and, with a persistent keepalive set, starts a handshake at once.
func (w *wireguardOverlay) restartPeer(dev *device.Device, endpoint string) error {
	if len(w.cfg.peers) == 0 {
		return fmt.Errorf("no peer")
	}
	p := w.cfg.peers[0]
	pub, err := b64hex(p.publicKey)
	if err != nil {
		return err
	}
	ua, err := net.ResolveUDPAddr("udp", endpoint)
	if err != nil {
		return err
	}
	var uapi strings.Builder
	fmt.Fprintf(&uapi, "public_key=%s\nremove=true\npublic_key=%s\nendpoint=%s\n", pub, pub, ua)
	if p.presharedKey != "" {
		psk, err := b64hex(p.presharedKey)
		if err != nil {
			return err
		}
		fmt.Fprintf(&uapi, "preshared_key=%s\n", psk)
	}
	keep := p.keepalive
	if keep == 0 {
		keep = 25
	}
	fmt.Fprintf(&uapi, "persistent_keepalive_interval=%d\n", keep)
	for _, a := range p.allowed {
		fmt.Fprintf(&uapi, "allowed_ip=%s\n", a)
	}
	return dev.IpcSet(uapi.String())
}
