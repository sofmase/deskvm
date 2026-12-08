package main

import (
	"context"
	"fmt"
	"io"
	"log"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/ipn"
	"tailscale.com/tsnet"
)

// tailscaleOverlay makes the VM its own node on a tailnet, with tsnet (userspace, no root).
type tailscaleOverlay struct {
	o     options
	guest guestDialer
	srv   *tsnet.Server
	lc    *local.Client

	mu     sync.Mutex
	st     Status
	names  map[string][]net.IPAddr
	routes []netip.Prefix
}

var tailnetRanges = []netip.Prefix{
	netip.MustParsePrefix("100.64.0.0/10"),
	netip.MustParsePrefix("fd7a:115c:a1e0::/48"),
}

func newTailscale(o options, guest guestDialer) *tailscaleOverlay {
	return &tailscaleOverlay{o: o, guest: guest, st: Status{State: "starting"}}
}

func (t *tailscaleOverlay) Start(ctx context.Context) error {
	_ = os.MkdirAll(t.o.stateDir, 0o700)
	t.srv = &tsnet.Server{
		Dir:        t.o.stateDir,
		Hostname:   t.o.hostname,
		AuthKey:    readKey(t.o.keyFile),
		ControlURL: t.o.controlURL,
		UserLogf:   log.Printf,
		Logf:       func(string, ...any) {},
	}
	if err := t.srv.Start(); err != nil {
		t.fail(err)
		return err
	}
	lc, err := t.srv.LocalClient()
	if err != nil {
		t.fail(err)
		return err
	}
	t.lc = lc
	// Connections from the tailnet to this node, on any port, go to the guest.
	t.srv.RegisterFallbackTCPHandler(func(_, dst netip.AddrPort) (func(net.Conn), bool) {
		return func(c net.Conn) {
			dctx, cancel := context.WithTimeout(ctx, 10*time.Second)
			defer cancel()
			g, err := t.guest(dctx, dst.Port())
			if err != nil {
				c.Close()
				return
			}
			pipe(c, g)
		}, true
	})
	prefsSet := false
	for {
		if !prefsSet {
			// Use subnet routes other nodes advertise (like `tailscale up --accept-routes`).
			if _, err := lc.EditPrefs(ctx, &ipn.MaskedPrefs{Prefs: ipn.Prefs{RouteAll: true}, RouteAllSet: true}); err == nil {
				prefsSet = true
			}
		}
		t.refresh(ctx)
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(3 * time.Second):
		}
	}
}

func (t *tailscaleOverlay) fail(err error) {
	t.mu.Lock()
	t.st = Status{State: "error", Error: err.Error()}
	t.mu.Unlock()
}

func (t *tailscaleOverlay) refresh(ctx context.Context) {
	sctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	s, err := t.lc.Status(sctx)
	if err != nil {
		t.fail(err)
		return
	}
	st := Status{AuthURL: s.AuthURL}
	switch s.BackendState {
	case "Running":
		st.State = "connected"
	case "NeedsLogin", "NeedsMachineAuth":
		st.State = "needs-login"
		if s.BackendState == "NeedsMachineAuth" {
			st.Detail = "waiting for an admin to approve this machine"
		}
	case "Stopped":
		st.State = "off"
	default:
		st.State = "starting"
	}
	if s.Self != nil {
		st.Name = strings.TrimSuffix(s.Self.DNSName, ".")
	}
	for _, ip := range s.TailscaleIPs {
		st.IPs = append(st.IPs, ip.String())
	}
	if s.CurrentTailnet != nil {
		st.Detail = strings.TrimSpace(st.Detail + " tailnet " + s.CurrentTailnet.Name)
	}
	if len(s.Health) > 0 && st.State != "connected" {
		st.Error = strings.Join(s.Health, "; ")
	}
	names := map[string][]net.IPAddr{}
	routes := append([]netip.Prefix{}, tailnetRanges...)
	for _, p := range s.Peer {
		st.Peers++
		var ips []net.IPAddr
		for _, ip := range p.TailscaleIPs {
			ips = append(ips, net.IPAddr{IP: ip.AsSlice()})
		}
		if n := normName(p.DNSName); n != "" {
			names[n] = ips
			if short, _, ok := strings.Cut(n, "."); ok {
				if _, taken := names[short]; !taken {
					names[short] = ips
				}
			}
		}
		if p.PrimaryRoutes != nil {
			for _, r := range p.PrimaryRoutes.All() {
				if r.Bits() > 0 { // not an exit-node default route
					routes = append(routes, r)
				}
			}
		}
	}
	st.Search = s.MagicDNSSuffix
	if s.MagicDNSSuffix != "" && t.o.stateDir != "" {
		// Offered to the guest as a DHCP search domain from the next start, so short names work.
		_ = os.WriteFile(filepath.Join(t.o.stateDir, "search-domain"), []byte(s.MagicDNSSuffix), 0o644)
	}
	t.mu.Lock()
	t.st, t.names, t.routes = st, names, routes
	t.mu.Unlock()
}

func (t *tailscaleOverlay) Routes(ip netip.Addr) bool {
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.lc == nil || t.st.State != "connected" {
		return false
	}
	for _, p := range t.routes {
		if p.Contains(ip) {
			return true
		}
	}
	return false
}

func (t *tailscaleOverlay) Dial(ctx context.Context, network, address string) (net.Conn, error) {
	return t.srv.Dial(ctx, network, address)
}

func (t *tailscaleOverlay) Lookup(name string) ([]net.IPAddr, bool) {
	t.mu.Lock()
	defer t.mu.Unlock()
	n := normName(name)
	if ips, ok := t.names[n]; ok {
		return ips, true
	}
	return nil, false
}

func (t *tailscaleOverlay) Status() Status {
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.st
}

func (t *tailscaleOverlay) GuestPorts([]uint16) {} // the fallback handler takes every port

func (t *tailscaleOverlay) Close() error {
	if t.srv != nil {
		return t.srv.Close()
	}
	return nil
}

var _ = fmt.Sprint
var _ = io.EOF
