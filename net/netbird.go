package main

import (
	"context"
	"io"
	"log"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/netbirdio/netbird/client/embed"
)

// netbirdOverlay makes the VM its own peer on a NetBird network (userspace, no root).
type netbirdOverlay struct {
	o     options
	guest guestDialer
	c     *embed.Client
	ctx   context.Context

	mu        sync.Mutex
	st        Status
	names     map[string][]net.IPAddr
	routes    []netip.Prefix
	listeners map[uint16]net.Listener
}

var netbirdRange = netip.MustParsePrefix("100.64.0.0/10")

func newNetBird(o options, guest guestDialer) (*netbirdOverlay, error) {
	_ = os.MkdirAll(o.stateDir, 0o700)
	c, err := embed.New(embed.Options{
		DeviceName:    o.hostname,
		SetupKey:      readKey(o.keyFile),
		ManagementURL: o.controlURL,
		ConfigPath:    filepath.Join(o.stateDir, "config.json"),
		StatePath:     filepath.Join(o.stateDir, "state.json"),
		LogOutput:     io.Discard,
		LogLevel:      "error",
	})
	if err != nil {
		return nil, err
	}
	return &netbirdOverlay{o: o, guest: guest, c: c, st: Status{State: "starting"}, listeners: map[uint16]net.Listener{}}, nil
}

func (n *netbirdOverlay) Start(ctx context.Context) error {
	n.ctx = ctx
	for {
		sctx, cancel := context.WithTimeout(ctx, 60*time.Second)
		err := n.c.Start(sctx)
		cancel()
		if err == nil {
			break
		}
		n.mu.Lock()
		n.st = Status{State: "error", Error: err.Error()}
		if readKey(n.o.keyFile) == "" {
			n.st = Status{State: "needs-login", Error: "add a setup key (NetBird dashboard → Setup Keys)"}
		}
		n.mu.Unlock()
		log.Printf("netbird: %v", err)
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(15 * time.Second):
		}
	}
	for {
		n.refresh()
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(3 * time.Second):
		}
	}
}

func (n *netbirdOverlay) refresh() {
	fs, err := n.c.Status()
	if err != nil {
		n.mu.Lock()
		n.st = Status{State: "error", Error: err.Error()}
		n.mu.Unlock()
		return
	}
	st := Status{State: "starting"}
	if fs.ManagementState.Connected {
		st.State = "connected"
	} else if fs.ManagementState.Error != nil {
		st.Error = fs.ManagementState.Error.Error()
	}
	st.Name = strings.TrimSuffix(fs.LocalPeerState.FQDN, ".")
	if ip := fs.LocalPeerState.IP; ip != "" {
		st.IPs = append(st.IPs, strings.Split(ip, "/")[0])
	}
	names := map[string][]net.IPAddr{}
	routes := []netip.Prefix{netbirdRange}
	if p, err := netip.ParsePrefix(fs.LocalPeerState.IP); err == nil {
		routes = append(routes, p.Masked())
	}
	for _, p := range fs.Peers {
		st.Peers++
		ip := net.ParseIP(strings.Split(p.IP, "/")[0])
		if ip == nil {
			continue
		}
		if f := normName(p.FQDN); f != "" {
			names[f] = []net.IPAddr{{IP: ip}}
		}
		for r := range p.GetRoutes() {
			if pr, err := netip.ParsePrefix(r); err == nil && pr.Bits() > 0 {
				routes = append(routes, pr)
			}
		}
	}
	n.mu.Lock()
	n.st, n.names, n.routes = st, names, routes
	n.mu.Unlock()
}

func (n *netbirdOverlay) Routes(ip netip.Addr) bool {
	n.mu.Lock()
	defer n.mu.Unlock()
	if n.st.State != "connected" {
		return false
	}
	for _, p := range n.routes {
		if p.Contains(ip) {
			return true
		}
	}
	return false
}

func (n *netbirdOverlay) Dial(ctx context.Context, network, address string) (net.Conn, error) {
	return n.c.Dial(ctx, network, address)
}

func (n *netbirdOverlay) Lookup(name string) ([]net.IPAddr, bool) {
	n.mu.Lock()
	defer n.mu.Unlock()
	ips, ok := n.names[normName(name)]
	return ips, ok
}

func (n *netbirdOverlay) Status() Status {
	n.mu.Lock()
	defer n.mu.Unlock()
	return n.st
}

// GuestPorts listens on the NetBird address for each port the guest listens on.
func (n *netbirdOverlay) GuestPorts(ports []uint16) {
	n.mu.Lock()
	defer n.mu.Unlock()
	if n.st.State != "connected" || n.ctx == nil {
		return
	}
	want := map[uint16]bool{}
	for _, p := range ports {
		want[p] = true
		if _, ok := n.listeners[p]; ok {
			continue
		}
		ln, err := n.c.ListenTCP(net.JoinHostPort("0.0.0.0", itoa(p)))
		if err != nil {
			log.Printf("netbird: listen %d: %v", p, err)
			continue
		}
		n.listeners[p] = ln
		go serveInbound(n.ctx, ln, p, n.guest)
	}
	for p, ln := range n.listeners {
		if !want[p] {
			ln.Close()
			delete(n.listeners, p)
		}
	}
}

func (n *netbirdOverlay) Close() error {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	return n.c.Stop(ctx)
}

func itoa(p uint16) string { return fmtUint(p) }

func fmtUint(p uint16) string {
	b := []byte{}
	if p == 0 {
		return "0"
	}
	for p > 0 {
		b = append([]byte{byte('0' + p%10)}, b...)
		p /= 10
	}
	return string(b)
}
