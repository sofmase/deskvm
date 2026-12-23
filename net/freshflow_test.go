package main

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"fmt"
	"net"
	"net/netip"
	"strings"
	"sync"
	"testing"
	"time"

	"golang.org/x/crypto/curve25519"
	"golang.zx2c4.com/wireguard/conn"
	"golang.zx2c4.com/wireguard/device"
	"golang.zx2c4.com/wireguard/tun/netstack"
)

func testKey(t *testing.T) (priv, pub string) {
	t.Helper()
	k := make([]byte, 32)
	if _, err := rand.Read(k); err != nil {
		t.Fatal(err)
	}
	k[0] &= 248
	k[31] = (k[31] & 127) | 64
	p, err := curve25519.X25519(k, curve25519.Basepoint)
	if err != nil {
		t.Fatal(err)
	}
	return base64.StdEncoding.EncodeToString(k), base64.StdEncoding.EncodeToString(p)
}

// deadFlowRelay forwards UDP between one client and a server, and drops everything from the
// first client port it sees: that flow's path is dead, a new local port's path works.
type deadFlowRelay struct {
	pc      net.PacketConn
	server  *net.UDPAddr
	mu      sync.Mutex
	dead    int // the client port whose path died
	client  net.Addr
	dropped int
	doomed  int // how many of the next new ports die too: the network is not back yet
}

func (r *deadFlowRelay) run() {
	buf := make([]byte, 65535)
	for {
		n, from, err := r.pc.ReadFrom(buf)
		if err != nil {
			return
		}
		u := from.(*net.UDPAddr)
		if u.Port == r.server.Port {
			r.mu.Lock()
			c := r.client
			r.mu.Unlock()
			if c != nil {
				_, _ = r.pc.WriteTo(buf[:n], c)
			}
			continue
		}
		r.mu.Lock()
		if r.dead == 0 {
			r.dead = u.Port
		}
		if u.Port != r.dead && r.client == nil && r.doomed > 0 {
			r.doomed--
			r.dead = u.Port
		}
		if u.Port == r.dead {
			r.dropped++
			r.mu.Unlock()
			continue
		}
		r.client = from
		r.mu.Unlock()
		_, _ = r.pc.WriteTo(buf[:n], r.server)
	}
}

// kill makes the current client port's path dead, both ways, and the next doomed ones as well.
func (r *deadFlowRelay) kill(doomed int) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.dead, r.client, r.doomed = r.client.(*net.UDPAddr).Port, nil, doomed
}

// moved says a new client port carries the tunnel.
func (r *deadFlowRelay) moved() bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.client != nil && r.client.(*net.UDPAddr).Port != r.dead
}

// flowRig is a WireGuard server, a relay in front of it, and a client overlay (not started) that
// reaches it through the relay. dead is the relay's first dead port: 0 for the first one it sees.
func flowRig(t *testing.T, dead int) (*deadFlowRelay, *wireguardOverlay, string) {
	t.Helper()
	serverPriv, serverPub := testKey(t)
	clientPriv, clientPub := testKey(t)
	hexKey := func(s string) string {
		h, err := b64hex(s)
		if err != nil {
			t.Fatal(err)
		}
		return h
	}
	stun, _, err := netstack.CreateNetTUN([]netip.Addr{netip.MustParseAddr("10.77.0.1")}, nil, 1280)
	if err != nil {
		t.Fatal(err)
	}
	server := device.NewDevice(stun, conn.NewDefaultBind(), device.NewLogger(device.LogLevelError, "server: "))
	t.Cleanup(server.Close)
	if err := server.IpcSet(fmt.Sprintf("private_key=%s\nlisten_port=0\npublic_key=%s\nallowed_ip=10.77.0.2/32\n",
		hexKey(serverPriv), hexKey(clientPub))); err != nil {
		t.Fatal(err)
	}
	if err := server.Up(); err != nil {
		t.Fatal(err)
	}
	pc, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = pc.Close() })
	relay := &deadFlowRelay{pc: pc, dead: dead, server: &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1), Port: listenPort(t, server)}}
	go relay.run()
	wg := &wireguardOverlay{st: Status{State: "starting"}, cfg: &wgConfig{
		privateKey: clientPriv,
		addresses:  []netip.Addr{netip.MustParseAddr("10.77.0.2")},
		mtu:        1280,
		peers: []wgPeer{{publicKey: serverPub, endpoint: pc.LocalAddr().String(), keepalive: 1,
			allowed: []netip.Prefix{netip.MustParsePrefix("10.77.0.0/24")}}},
	}}
	return relay, wg, hexKey(serverPub)
}

func within(d time.Duration, ok func() bool) bool {
	for end := time.Now().Add(d); time.Now().Before(end); time.Sleep(200 * time.Millisecond) {
		if ok() {
			return true
		}
	}
	return false
}

// When a tunnel's local flow dies, trying other server ports from the same socket never gets a
// handshake back; a fresh flow (new local port, peer added again) does.
func TestFreshFlowRecoversADeadLocalPath(t *testing.T) {
	t.Parallel()
	relay, wg, pub := flowRig(t, 0)
	endpoint := wg.cfg.peers[0].endpoint
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go func() { _ = wg.Start(ctx) }()
	defer wg.Close()

	connected := func(d time.Duration) bool {
		return within(d, func() bool { return wg.Status().State == "connected" })
	}
	if connected(4 * time.Second) {
		t.Fatal("connected through a dead flow")
	}
	wg.mu.Lock()
	dev := wg.dev
	wg.mu.Unlock()
	// What the retry used to do: another endpoint, same local socket. Still nothing.
	if err := dev.IpcSet(fmt.Sprintf("public_key=%s\nupdate_only=true\nendpoint=%s\n", pub, endpoint)); err != nil {
		t.Fatal(err)
	}
	if connected(4 * time.Second) {
		t.Fatal("connected without a new local port")
	}
	if err := freshFlow(wg, dev, endpoint); err != nil {
		t.Fatal(err)
	}
	if !connected(8 * time.Second) {
		relay.mu.Lock()
		defer relay.mu.Unlock()
		t.Fatalf("no handshake after a fresh flow (dropped %d packets from port %d)", relay.dropped, relay.dead)
	}
	relay.mu.Lock()
	defer relay.mu.Unlock()
	if relay.dropped == 0 || relay.client == nil || relay.client.(*net.UDPAddr).Port == relay.dead {
		t.Fatalf("the handshake did not move to a new local port: dead %d, client %v", relay.dead, relay.client)
	}
}

func listenPort(t *testing.T, d *device.Device) int {
	t.Helper()
	out, err := d.IpcGet()
	if err != nil {
		t.Fatal(err)
	}
	var port int
	for _, l := range strings.Split(out, "\n") {
		if _, err := fmt.Sscanf(l, "listen_port=%d", &port); err == nil {
			return port
		}
	}
	t.Fatal("no listen_port")
	return 0
}
