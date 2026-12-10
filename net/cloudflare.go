package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/miekg/dns"
	"golang.org/x/crypto/curve25519"
	"golang.zx2c4.com/wireguard/conn"
)

// Cloudflare WARP / Zero Trust (Cloudflare One). The device registers with Cloudflare's client
// API (the same one the WARP apps use), gets a WireGuard peer, and then it is plain WireGuard,
// with the device's client_id in the 3 reserved header bytes (Zero Trust drops packets without
// them). Team enrollment needs the team token from https://<team>.cloudflareaccess.com/warp.
//
// The API shape follows the MIT-licensed usque and wgcf projects.

const cfVersion = "a-6.35-4471"

var cfAPI = "https://api.cloudflareclient.com/v0a4471" // a var for tests

type cfRegistration struct {
	ID         string `json:"id"`
	Token      string `json:"token"`
	PrivateKey string `json:"deskvm_private_key"`
	Team       string `json:"deskvm_team"`
	License    string `json:"deskvm_license"`  // WARP+ key applied to this registration
	Endpoint   string `json:"deskvm_endpoint"` // the last endpoint that answered (port may differ from 2408)
	Account    struct {
		AccountType string `json:"account_type"`
		Managed     string `json:"managed"`
	} `json:"account"`
	Config struct {
		ClientID string `json:"client_id"`
		Peers    []struct {
			PublicKey string `json:"public_key"`
			Endpoint  struct {
				V4   string `json:"v4"`
				V6   string `json:"v6"`
				Host string `json:"host"`
			} `json:"endpoint"`
		} `json:"peers"`
		Interface struct {
			Addresses struct {
				V4 string `json:"v4"`
				V6 string `json:"v6"`
			} `json:"addresses"`
		} `json:"interface"`
	} `json:"config"`
}

type cloudflareOverlay struct {
	o    options
	team string

	mu      sync.Mutex
	wg      *wireguardOverlay
	st      Status
	plus    bool   // WARP+ (a license key is on the account)
	keyNote string // why a WARP+ key was not applied
}

func newCloudflare(o options) *cloudflareOverlay {
	return &cloudflareOverlay{o: o, team: cfTeam(o.controlURL), st: Status{State: "starting"}}
}

// cfTeam accepts "acme", "acme.cloudflareaccess.com" or a URL; "" means consumer WARP.
func cfTeam(s string) string {
	s = strings.TrimSpace(s)
	s = strings.TrimPrefix(strings.TrimPrefix(s, "https://"), "http://")
	s = strings.SplitN(s, "/", 2)[0]
	return strings.TrimSuffix(s, ".cloudflareaccess.com")
}

func (c *cloudflareOverlay) set(st Status) {
	c.mu.Lock()
	c.st = st
	c.mu.Unlock()
}

func (c *cloudflareOverlay) regFile() string { return filepath.Join(c.o.stateDir, "cloudflare.json") }

// teamToken reads the key file: the bare token, or the com.cloudflare.warp://…?token=… link the
// success page's "Open Cloudflare WARP" button points to.
func (c *cloudflareOverlay) teamToken() string {
	b, err := os.ReadFile(c.o.keyFile)
	if err != nil {
		return ""
	}
	s := strings.TrimSpace(string(b))
	if i := strings.Index(s, "token="); i >= 0 {
		s = s[i+len("token="):]
		if j := strings.IndexAny(s, "&\" '"); j >= 0 {
			s = s[:j]
		}
		if u, err := url.QueryUnescape(s); err == nil {
			s = u
		}
	}
	return s
}

func (c *cloudflareOverlay) load() (*cfRegistration, error) {
	b, err := os.ReadFile(c.regFile())
	if err != nil {
		return nil, err
	}
	var r cfRegistration
	if err := json.Unmarshal(b, &r); err != nil {
		return nil, err
	}
	if r.Team != c.team || r.PrivateKey == "" || len(r.Config.Peers) == 0 {
		return nil, fmt.Errorf("stale registration")
	}
	return &r, nil
}

func (c *cloudflareOverlay) register(ctx context.Context, jwt string) (*cfRegistration, error) {
	var priv [32]byte
	if _, err := rand.Read(priv[:]); err != nil {
		return nil, err
	}
	priv[0] &= 248
	priv[31] = (priv[31] & 127) | 64
	pub, err := curve25519.X25519(priv[:], curve25519.Basepoint)
	if err != nil {
		return nil, err
	}
	model := "PC"
	body, _ := json.Marshal(map[string]string{
		"key":           base64.StdEncoding.EncodeToString(pub),
		"install_id":    "",
		"fcm_token":     "",
		"tos":           time.Now().Format("2006-01-02T15:04:05.000-07:00"),
		"model":         model,
		"serial_number": "",
		"os_version":    "",
		"key_type":      "curve25519",
		"tunnel_type":   "wireguard",
		"locale":        "en_US",
		"name":          c.o.hostname,
	})
	req, err := http.NewRequestWithContext(ctx, "POST", cfAPI+"/reg", bytes.NewReader(body))
	if err != nil {
		return nil, err
	}
	req.Header.Set("User-Agent", "WARP for Android")
	req.Header.Set("CF-Client-Version", cfVersion)
	req.Header.Set("Content-Type", "application/json; charset=UTF-8")
	if jwt != "" {
		req.Header.Set("CF-Access-Jwt-Assertion", jwt)
	}
	resp, err := (&http.Client{Timeout: 30 * time.Second}).Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if resp.StatusCode != http.StatusOK {
		msg := strings.TrimSpace(string(raw))
		if len(msg) > 200 {
			msg = msg[:200]
		}
		if jwt != "" && (resp.StatusCode == 401 || resp.StatusCode == 403) {
			return nil, fmt.Errorf("Cloudflare refused the team token (%s): sign in again for a fresh one", resp.Status)
		}
		return nil, fmt.Errorf("registration failed: %s %s", resp.Status, msg)
	}
	var r cfRegistration
	if err := json.Unmarshal(raw, &r); err != nil {
		return nil, fmt.Errorf("registration reply: %v", err)
	}
	if len(r.Config.Peers) == 0 || r.Config.Interface.Addresses.V4 == "" {
		return nil, fmt.Errorf("registration reply has no tunnel")
	}
	r.PrivateKey = base64.StdEncoding.EncodeToString(priv[:])
	r.Team = c.team
	out, _ := json.MarshalIndent(&r, "", "  ")
	if err := os.MkdirAll(c.o.stateDir, 0o700); err != nil {
		return nil, err
	}
	if err := os.WriteFile(c.regFile(), out, 0o600); err != nil {
		return nil, err
	}
	// The team token is single-use: drop it now that the device is enrolled.
	if jwt != "" {
		_ = os.Remove(c.o.keyFile)
	}
	return &r, nil
}

func (c *cloudflareOverlay) Start(ctx context.Context) error {
	r, err := c.load()
	if err != nil {
		jwt := ""
		if c.team != "" {
			jwt = c.teamToken()
			for jwt == "" {
				c.set(Status{
					State:   "needs-login",
					AuthURL: "https://" + c.team + ".cloudflareaccess.com/warp",
					Detail:  "Sign in, then paste the link of the “Open Cloudflare WARP” button as the key",
				})
				select {
				case <-ctx.Done():
					return nil
				case <-time.After(3 * time.Second):
				}
				jwt = c.teamToken()
			}
		}
		c.set(Status{State: "starting", Detail: "enrolling with Cloudflare"})
		for {
			r, err = c.register(ctx, jwt)
			if err == nil {
				break
			}
			st := Status{State: "error", Error: err.Error()}
			if c.team != "" {
				st.AuthURL = "https://" + c.team + ".cloudflareaccess.com/warp"
			}
			c.set(st)
			if jwt != "" {
				// A refused token will not start working: wait for a new one.
				for c.teamToken() == jwt || c.teamToken() == "" {
					select {
					case <-ctx.Done():
						return nil
					case <-time.After(3 * time.Second):
					}
				}
				jwt = c.teamToken()
				continue
			}
			select {
			case <-ctx.Done():
				return nil
			case <-time.After(30 * time.Second):
			}
		}
	}
	if c.team == "" {
		c.applyLicense(ctx, r)
	}
	cfg, reserved, err := r.wgConfig()
	if err != nil {
		c.set(Status{State: "error", Error: err.Error()})
		return err
	}
	if r.Endpoint != "" {
		cfg.peers[0].endpoint = r.Endpoint
	}
	wg := &wireguardOverlay{o: c.o, cfg: cfg, st: Status{State: "starting"}, bind: reservedBind(reserved)}
	c.mu.Lock()
	c.wg = wg
	c.mu.Unlock()
	go c.rotateEndpoints(ctx, r, wg)
	return wg.Start(ctx)
}

// WARP answers on several UDP ports; networks (and VPNs on the Mac) often block 2408.
var cfPorts = []string{"2408", "500", "1701", "4500", "854", "894", "7559", "8854"}

// rotateEndpoints moves to the next WARP port while no handshake comes back, and remembers
// the one that works.
func (c *cloudflareOverlay) rotateEndpoints(ctx context.Context, r *cfRegistration, wg *wireguardOverlay) {
	host, _, err := net.SplitHostPort(wg.cfg.peers[0].endpoint)
	if err != nil {
		return
	}
	pub, err := b64hex(wg.cfg.peers[0].publicKey)
	if err != nil {
		return
	}
	current := wg.cfg.peers[0].endpoint
	i, waited := 0, 0
	for {
		select {
		case <-ctx.Done():
			return
		case <-time.After(3 * time.Second):
		}
		if wg.Status().State == "connected" {
			waited = 0
			wg.mu.Lock()
			wg.hint = ""
			wg.mu.Unlock()
			if r.Endpoint != current {
				r.Endpoint = current
				if out, err := json.MarshalIndent(r, "", "  "); err == nil {
					_ = os.WriteFile(c.regFile(), out, 0o600)
				}
			}
			continue
		}
		waited += 3
		if waited < 12 {
			continue
		}
		waited = 0
		wg.mu.Lock()
		dev := wg.dev
		wg.mu.Unlock()
		if dev == nil {
			continue
		}
		next := net.JoinHostPort(host, cfPorts[i%len(cfPorts)])
		i++
		if next == current {
			next = net.JoinHostPort(host, cfPorts[i%len(cfPorts)])
			i++
		}
		if err := dev.IpcSet(fmt.Sprintf("public_key=%s\nupdate_only=true\nendpoint=%s\n", pub, next)); err == nil {
			log.Printf("cloudflare: no answer on %s, trying %s", current, next)
			current = next
			if i >= len(cfPorts) {
				wg.mu.Lock()
				if wg.hint == "" {
					log.Printf("cloudflare: no answer on any port yet; still trying")
				}
				wg.hint = "no Cloudflare server has answered on any port yet; still trying (an outage, or the network may block WARP)"
				wg.mu.Unlock()
			}
		}
	}
}

func (r *cfRegistration) wgConfig() (*wgConfig, [3]byte, error) {
	var reserved [3]byte
	if r.Config.ClientID != "" {
		if b, err := base64.StdEncoding.DecodeString(r.Config.ClientID); err == nil && len(b) >= 3 {
			copy(reserved[:], b[:3])
		}
	}
	cfg := &wgConfig{privateKey: r.PrivateKey, mtu: 1280}
	for _, a := range []string{r.Config.Interface.Addresses.V4, r.Config.Interface.Addresses.V6} {
		if a == "" {
			continue
		}
		ip, err := netip.ParseAddr(strings.SplitN(a, "/", 2)[0])
		if err != nil {
			return nil, reserved, fmt.Errorf("address %q: %v", a, err)
		}
		cfg.addresses = append(cfg.addresses, ip)
	}
	// Cloudflare's resolvers, through the tunnel (Zero Trust DNS policies apply there).
	cfg.dns = []netip.Addr{netip.MustParseAddr("162.159.36.1"), netip.MustParseAddr("162.159.46.1")}
	p := r.Config.Peers[0]
	// The v4 address (its port is often 0) on WARP's port 2408; the host name as a fallback.
	ep := p.Endpoint.V4
	if ep == "" {
		ep = p.Endpoint.Host
	}
	if h, _, err := net.SplitHostPort(ep); err == nil {
		ep = net.JoinHostPort(h, "2408")
	} else {
		ep = net.JoinHostPort(ep, "2408")
	}
	cfg.peers = []wgPeer{{
		publicKey: p.PublicKey,
		endpoint:  ep,
		allowed:   []netip.Prefix{netip.MustParsePrefix("0.0.0.0/0"), netip.MustParsePrefix("::/0")},
		keepalive: 25,
	}}
	return cfg, reserved, nil
}

// applyLicense puts the WARP+ key from the key file on a free registration (once per key).
func (c *cloudflareOverlay) applyLicense(ctx context.Context, r *cfRegistration) {
	b, _ := os.ReadFile(c.o.keyFile)
	key := strings.TrimSpace(string(b))
	if key == "" || key == r.License {
		c.mu.Lock()
		c.plus = key != "" && r.Account.AccountType != "free"
		c.mu.Unlock()
		return
	}
	body, _ := json.Marshal(map[string]string{"license": key})
	req, err := http.NewRequestWithContext(ctx, "PUT", cfAPI+"/reg/"+r.ID+"/account", bytes.NewReader(body))
	if err != nil {
		return
	}
	req.Header.Set("User-Agent", "WARP for Android")
	req.Header.Set("CF-Client-Version", cfVersion)
	req.Header.Set("Content-Type", "application/json; charset=UTF-8")
	req.Header.Set("Authorization", "Bearer "+r.Token)
	resp, err := (&http.Client{Timeout: 30 * time.Second}).Do(req)
	if err != nil {
		c.mu.Lock()
		c.keyNote = "WARP+ key not applied: " + err.Error()
		c.mu.Unlock()
		return
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if resp.StatusCode != http.StatusOK {
		c.mu.Lock()
		c.keyNote = "WARP+ key refused by Cloudflare (" + resp.Status + "); using free WARP"
		c.mu.Unlock()
		return
	}
	var acct struct {
		AccountType string `json:"account_type"`
	}
	_ = json.Unmarshal(raw, &acct)
	r.License = key
	r.Account.AccountType = acct.AccountType
	if out, err := json.MarshalIndent(r, "", "  "); err == nil {
		_ = os.WriteFile(c.regFile(), out, 0o600)
	}
	c.mu.Lock()
	c.plus, c.keyNote = acct.AccountType != "free", ""
	c.mu.Unlock()
}

func (c *cloudflareOverlay) inner() *wireguardOverlay {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.wg
}

func (c *cloudflareOverlay) Routes(ip netip.Addr) bool {
	if wg := c.inner(); wg != nil {
		return wg.Routes(ip)
	}
	return true // full tunnel: nothing leaks while enrolling
}

func (c *cloudflareOverlay) Dial(ctx context.Context, network, address string) (net.Conn, error) {
	if wg := c.inner(); wg != nil {
		return wg.Dial(ctx, network, address)
	}
	return nil, fmt.Errorf("Cloudflare is not connected yet")
}

func (c *cloudflareOverlay) Lookup(name string) ([]net.IPAddr, bool) {
	if wg := c.inner(); wg != nil {
		return wg.Lookup(name)
	}
	return nil, true
}

// Use Cloudflare's tunnel resolver for every record type, including SRV and TXT.
func (c *cloudflareOverlay) exchangeDNS(query *dns.Msg) *dns.Msg {
	wg := c.inner()
	if wg == nil {
		return nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	for _, server := range wg.cfg.dns {
		address := net.JoinHostPort(server.String(), "53")
		for _, protocol := range []string{"udp", "tcp"} {
			conn, err := wg.Dial(ctx, protocol, address)
			if err != nil {
				continue
			}
			client := dns.Client{Net: protocol}
			reply, _, err := client.ExchangeWithConnContext(ctx, query, &dns.Conn{Conn: conn})
			_ = conn.Close()
			if err == nil && reply != nil && !reply.Truncated {
				return reply
			}
		}
	}
	return nil
}

func (c *cloudflareOverlay) Status() Status {
	if wg := c.inner(); wg != nil {
		st := wg.Status()
		c.mu.Lock()
		plus, note := c.plus, c.keyNote
		c.mu.Unlock()
		st.Name = "Cloudflare WARP"
		if plus {
			st.Name = "Cloudflare WARP+"
		}
		if c.team != "" {
			st.Name = c.team + " (Cloudflare One)"
		}
		if note != "" {
			st.Error = note
		}
		return st
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.st
}

func (c *cloudflareOverlay) GuestPorts([]uint16) {}

func (c *cloudflareOverlay) Close() error {
	if wg := c.inner(); wg != nil {
		return wg.Close()
	}
	return nil
}

// reservedBind writes Cloudflare's client_id into bytes 1-3 of every WireGuard message and
// clears them on receive (wireguard-go checks that they are zero).
func reservedBind(r [3]byte) conn.Bind {
	if r == [3]byte{} {
		return conn.NewDefaultBind()
	}
	return &cfBind{Bind: conn.NewDefaultBind(), r: r}
}

type cfBind struct {
	conn.Bind
	r [3]byte
}

func (b *cfBind) Open(port uint16) ([]conn.ReceiveFunc, uint16, error) {
	fns, p, err := b.Bind.Open(port)
	if err != nil {
		return nil, 0, err
	}
	wrapped := make([]conn.ReceiveFunc, len(fns))
	for i, fn := range fns {
		fn := fn
		wrapped[i] = func(packets [][]byte, sizes []int, eps []conn.Endpoint) (int, error) {
			n, err := fn(packets, sizes, eps)
			for j := 0; j < n; j++ {
				if sizes[j] >= 4 {
					packets[j][1], packets[j][2], packets[j][3] = 0, 0, 0
				}
			}
			return n, err
		}
	}
	return wrapped, p, nil
}

func (b *cfBind) Send(bufs [][]byte, ep conn.Endpoint) error {
	for _, p := range bufs {
		if len(p) >= 4 {
			p[1], p[2], p[3] = b.r[0], b.r[1], b.r[2]
		}
	}
	return b.Bind.Send(bufs, ep)
}
