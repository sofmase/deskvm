package main

import (
	"bufio"
	"context"
	"encoding/binary"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	dnswire "github.com/miekg/dns"
	"gvisor.dev/gvisor/pkg/buffer"
	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/adapters/gonet"
	"gvisor.dev/gvisor/pkg/tcpip/header"
	"gvisor.dev/gvisor/pkg/tcpip/link/channel"
	"gvisor.dev/gvisor/pkg/tcpip/link/ethernet"
	"gvisor.dev/gvisor/pkg/tcpip/network/arp"
	"gvisor.dev/gvisor/pkg/tcpip/network/ipv4"
	"gvisor.dev/gvisor/pkg/tcpip/stack"
	"gvisor.dev/gvisor/pkg/tcpip/transport/tcp"
	"gvisor.dev/gvisor/pkg/tcpip/transport/udp"
)

// testGuest is a userspace network stack standing in for the VM: it speaks the QEMU stream
// protocol (4-byte big-endian length, then an Ethernet frame) to deskvm-net's -listen-qemu.
type testGuest struct {
	s *stack.Stack
}

func newTestGuest(t *testing.T, sock string) *testGuest {
	t.Helper()
	var conn net.Conn
	var err error
	for i := 0; i < 100; i++ {
		if conn, err = net.Dial("unix", sock); err == nil {
			break
		}
		time.Sleep(50 * time.Millisecond)
	}
	if err != nil {
		t.Fatalf("connect to deskvm-net: %v", err)
	}
	t.Cleanup(func() { conn.Close() })

	s := stack.New(stack.Options{
		NetworkProtocols:   []stack.NetworkProtocolFactory{ipv4.NewProtocol, arp.NewProtocol},
		TransportProtocols: []stack.TransportProtocolFactory{tcp.NewProtocol, udp.NewProtocol},
	})
	ch := channel.New(512, 1500, tcpip.LinkAddress("\x5a\x94\xef\x00\x00\x02"))
	if e := s.CreateNIC(1, ethernet.New(ch)); e != nil {
		t.Fatalf("nic: %v", e)
	}
	guest := tcpip.AddrFrom4([4]byte{192, 168, 127, 2})
	if e := s.AddProtocolAddress(1, tcpip.ProtocolAddress{
		Protocol:          ipv4.ProtocolNumber,
		AddressWithPrefix: tcpip.AddressWithPrefix{Address: guest, PrefixLen: 24},
	}, stack.AddressProperties{}); e != nil {
		t.Fatalf("address: %v", e)
	}
	subnet, _ := tcpip.NewSubnet(tcpip.AddrFrom4([4]byte{192, 168, 127, 0}), tcpip.MaskFromBytes([]byte{255, 255, 255, 0}))
	s.SetRouteTable([]tcpip.Route{
		{Destination: subnet, NIC: 1},
		{Destination: header.IPv4EmptySubnet, Gateway: tcpip.AddrFrom4([4]byte{192, 168, 127, 1}), NIC: 1},
	})

	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	var wmu sync.Mutex
	go func() { // guest → deskvm-net
		for {
			pkt := ch.ReadContext(ctx)
			if pkt == nil {
				return
			}
			frame := pkt.ToView().AsSlice()
			var hdr [4]byte
			binary.BigEndian.PutUint32(hdr[:], uint32(len(frame)))
			wmu.Lock()
			_, err := conn.Write(append(hdr[:], frame...))
			wmu.Unlock()
			pkt.DecRef()
			if err != nil {
				return
			}
		}
	}()
	go func() { // deskvm-net → guest
		r := bufio.NewReader(conn)
		var hdr [4]byte
		for {
			if _, err := io.ReadFull(r, hdr[:]); err != nil {
				return
			}
			frame := make([]byte, binary.BigEndian.Uint32(hdr[:]))
			if _, err := io.ReadFull(r, frame); err != nil {
				return
			}
			pkt := stack.NewPacketBuffer(stack.PacketBufferOptions{Payload: buffer.MakeWithData(frame)})
			ch.InjectInbound(0, pkt)
			pkt.DecRef()
		}
	}()
	return &testGuest{s: s}
}

func (g *testGuest) dial(ip [4]byte, port uint16) (net.Conn, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	return gonet.DialContextTCP(ctx, g.s, tcpip.FullAddress{NIC: 1, Addr: tcpip.AddrFrom4(ip), Port: port}, ipv4.ProtocolNumber)
}

// lookup asks deskvm-net's DNS server (on the gateway) for name's A records over UDP.
func (g *testGuest) lookup(t *testing.T, name string) *dnswire.Msg {
	t.Helper()
	gw := tcpip.FullAddress{NIC: 1, Addr: tcpip.AddrFrom4([4]byte{192, 168, 127, 1}), Port: 53}
	conn, err := gonet.DialUDP(g.s, nil, &gw, ipv4.ProtocolNumber)
	if err != nil {
		t.Fatalf("udp: %v", err)
	}
	defer conn.Close()
	q := new(dnswire.Msg)
	q.SetQuestion(dnswire.Fqdn(name), dnswire.TypeA)
	q.SetEdns0(1232, false)
	b, _ := q.Pack()
	for try := 0; try < 3; try++ {
		_ = conn.SetDeadline(time.Now().Add(3 * time.Second))
		if _, err := conn.Write(b); err != nil {
			t.Fatalf("dns write: %v", err)
		}
		buf := make([]byte, 4096)
		n, err := conn.Read(buf)
		if err != nil {
			continue
		}
		m := new(dnswire.Msg)
		if err := m.Unpack(buf[:n]); err != nil {
			t.Fatalf("dns unpack: %v", err)
		}
		return m
	}
	t.Fatalf("no DNS answer for %s", name)
	return nil
}

func unixClient(sock string) *http.Client {
	return &http.Client{Timeout: 10 * time.Second, Transport: &http.Transport{
		DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			var d net.Dialer
			return d.DialContext(ctx, "unix", sock)
		},
	}}
}

// TestEgressEndToEnd runs the real deskvm-net (run) with a limited policy and a userspace guest:
// a refused name gets NXDOMAIN with EDE 15 and is listed on /egress.txt, a connection to the
// Mac (host.deskvm.internal, NAT to 127.0.0.1) is refused until the policy allows that name,
// and POST /egress/reload applies the change without a restart.
func TestEgressEndToEnd(t *testing.T) {
	if testing.Short() {
		t.Skip("starts deskvm-net")
	}
	dir, err := os.MkdirTemp("/tmp", "egress-e2e-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(dir) })
	policy := filepath.Join(dir, "egress")
	if err := os.WriteFile(policy, []byte("mode limited\nallow example.org\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	qemu, api := filepath.Join(dir, "q.sock"), filepath.Join(dir, "a.sock")
	go func() {
		if err := run(options{listenQemu: "unix://" + qemu, api: "unix://" + api, mode: "none", guestIP: defaultGuestIP, egressFile: policy}); err != nil {
			t.Errorf("run: %v", err)
		}
	}()

	// A server on the Mac's loopback, reached from the guest as host.deskvm.internal.
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			_, _ = c.Write([]byte("hello\n"))
			c.Close()
		}
	}()
	port := uint16(ln.Addr().(*net.TCPAddr).Port)

	g := newTestGuest(t, qemu)
	api2 := unixClient(api)

	// 1. A name outside the policy: NXDOMAIN, EDE 15, recorded.
	m := g.lookup(t, "blocked.deskvm-test.example")
	if m.Rcode != dnswire.RcodeNameError {
		t.Fatalf("refused name: rcode %s, want NXDOMAIN", dnswire.RcodeToString[m.Rcode])
	}
	ede := false
	if opt := m.IsEdns0(); opt != nil {
		for _, o := range opt.Option {
			if e, ok := o.(*dnswire.EDNS0_EDE); ok && e.InfoCode == dnswire.ExtendedErrorCodeBlocked {
				ede = true
			}
		}
	}
	if !ede {
		t.Fatalf("refused name: no EDE Blocked in %v", m)
	}

	// 2. The Mac's address resolves (a local name) but a connection to it is refused.
	m = g.lookup(t, egressHostName)
	if m.Rcode != dnswire.RcodeSuccess || len(m.Answer) == 0 {
		t.Fatalf("%s: %v", egressHostName, m)
	}
	if c, err := g.dial([4]byte{192, 168, 127, 254}, port); err == nil {
		c.Close()
		t.Fatal("connection to the Mac allowed under a limited policy without host.deskvm.internal")
	}

	// Both refusals are listed.
	resp, err := api2.Get("http://x/egress.txt?after=0&wait=0")
	if err != nil {
		t.Fatal(err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	text := string(body)
	if !strings.Contains(text, "mode=limited") || !strings.Contains(text, "blocked.deskvm-test.example") || !strings.Contains(text, "name\t"+egressHostName+"\t") {
		t.Fatalf("egress.txt missing refusals:\n%s", text)
	}

	// 3. Allow the Mac, reload, and the same connection works.
	if err := os.WriteFile(policy, []byte(fmt.Sprintf("mode limited\nallow example.org\nallow %s\n", egressHostName)), 0o600); err != nil {
		t.Fatal(err)
	}
	resp, err = api2.Post("http://x/egress/reload", "text/plain", nil)
	if err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("reload: %v %v", err, resp)
	}
	resp.Body.Close()
	c, err := g.dial([4]byte{192, 168, 127, 254}, port)
	if err != nil {
		t.Fatalf("connection to the Mac after allowing it: %v", err)
	}
	line, _ := bufio.NewReader(c).ReadString('\n')
	c.Close()
	if line != "hello\n" {
		t.Fatalf("got %q from the Mac", line)
	}

	// 4. A malformed policy is refused and the previous one stays in force.
	if err := os.WriteFile(policy, []byte("mode closed\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	resp, err = api2.Post("http://x/egress/reload", "text/plain", nil)
	if err != nil || resp.StatusCode != http.StatusBadRequest {
		t.Fatalf("malformed reload: %v %v", err, resp)
	}
	resp.Body.Close()
	if c, err := g.dial([4]byte{192, 168, 127, 254}, port); err != nil {
		t.Fatalf("previous policy not kept after a bad reload: %v", err)
	} else {
		c.Close()
	}

	// 5. Open mode: names resolve without a check (the refusal list stops growing).
	if err := os.WriteFile(policy, []byte("mode open\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	resp, err = api2.Post("http://x/egress/reload", "text/plain", nil)
	if err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("open reload: %v %v", err, resp)
	}
	resp.Body.Close()
	m = g.lookup(t, "blocked.deskvm-test.example")
	if opt := m.IsEdns0(); opt != nil {
		for _, o := range opt.Option {
			if e, ok := o.(*dnswire.EDNS0_EDE); ok && e.InfoCode == dnswire.ExtendedErrorCodeBlocked {
				t.Fatal("open mode still blocks names")
			}
		}
	}
}
