package main

import (
	"context"
	"crypto/tls"
	"encoding/binary"
	"io"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/containers/gvisor-tap-vsock/pkg/services/forwarder"
	"github.com/containers/gvisor-tap-vsock/pkg/types"
	"github.com/containers/gvisor-tap-vsock/pkg/virtualnetwork"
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
)

// guestStack is a second network stack standing in for the VM. It is plugged into the virtual
// network the way QEMU is: Ethernet frames, each after a 4-byte big-endian length.
func guestStack(t *testing.T, ctx context.Context, vn *virtualnetwork.VirtualNetwork) *stack.Stack {
	t.Helper()
	host, guest := net.Pipe()
	go func() { _ = vn.AcceptQemu(ctx, host) }()
	link := channel.New(512, 1500, tcpip.LinkAddress("\x5a\x94\xef\x00\x00\x02"))
	s := stack.New(stack.Options{
		NetworkProtocols:   []stack.NetworkProtocolFactory{ipv4.NewProtocol, arp.NewProtocol},
		TransportProtocols: []stack.TransportProtocolFactory{tcp.NewProtocol},
	})
	if err := s.CreateNIC(1, ethernet.New(link)); err != nil {
		t.Fatal(err)
	}
	addr := tcpip.AddressWithPrefix{Address: tcpip.AddrFrom4([4]byte{192, 168, 127, 2}), PrefixLen: 24}
	if err := s.AddProtocolAddress(1, tcpip.ProtocolAddress{Protocol: ipv4.ProtocolNumber, AddressWithPrefix: addr}, stack.AddressProperties{}); err != nil {
		t.Fatal(err)
	}
	s.SetRouteTable([]tcpip.Route{{Destination: header.IPv4EmptySubnet, Gateway: tcpip.AddrFrom4([4]byte{192, 168, 127, 1}), NIC: 1}})
	go func() {
		for {
			pkt := link.ReadContext(ctx)
			if pkt == nil {
				return
			}
			v := pkt.ToView()
			b := append([]byte(nil), v.AsSlice()...)
			v.Release()
			pkt.DecRef()
			frame := binary.BigEndian.AppendUint32(nil, uint32(len(b)))
			if _, err := guest.Write(append(frame, b...)); err != nil {
				return
			}
		}
	}()
	go func() {
		var hdr [4]byte
		for {
			if _, err := io.ReadFull(guest, hdr[:]); err != nil {
				return
			}
			b := make([]byte, binary.BigEndian.Uint32(hdr[:]))
			if _, err := io.ReadFull(guest, b); err != nil {
				return
			}
			pkt := stack.NewPacketBuffer(stack.PacketBufferOptions{Payload: buffer.MakeWithData(b)})
			link.InjectInbound(0, pkt)
			pkt.DecRef()
		}
	}()
	return s
}

// The whole path a VM's connection takes: the guest's TCP stack, the virtual network's switch
// and gateway, the TCP forwarder with its Intercept hook, and the proxy.
func TestOAuthThroughTheVirtualNetwork(t *testing.T) {
	addr, roots, leaf := upstream(t)
	p := newTestProxy(t, roots)
	vn, err := virtualnetwork.New(&types.Configuration{
		MTU:               1500,
		Subnet:            "192.168.127.0/24",
		GatewayIP:         "192.168.127.1",
		GatewayMacAddress: "5a:94:ef:e4:0c:dd",
		Protocol:          types.QemuProtocol,
	})
	if err != nil {
		t.Fatal(err)
	}
	oldDial, oldIntercept := forwarder.Dial, forwarder.Intercept
	t.Cleanup(func() { forwarder.Dial, forwarder.Intercept = oldDial, oldIntercept })
	var dialed []string
	forwarder.Dial = func(ctx context.Context, network, address string) (net.Conn, error) {
		dialed = append(dialed, address)
		var d net.Dialer
		return d.DialContext(ctx, "tcp", addr) // every address is the fake upstream here
	}
	forwarder.Intercept = p.intercept
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	s := guestStack(t, ctx, vn)
	dialPort := func(port uint16) net.Conn {
		c, err := gonet.DialContextTCP(ctx, s, tcpip.FullAddress{NIC: 1, Addr: tcpip.AddrFrom4([4]byte{203, 0, 113, 7}), Port: port}, ipv4.ProtocolNumber)
		if err != nil {
			t.Fatal(err)
		}
		return c
	}
	dial := func() net.Conn { return dialPort(443) }

	// Any other port is the plain relay, with the hook installed.
	c := tls.Client(dialPort(8443), &tls.Config{ServerName: "api.example.test", RootCAs: roots})
	got := roundTrip(t, c, "GET / HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
	c.Close()
	if !strings.Contains(got, "auth=Bearer "+testPlaceholder+"|") {
		t.Fatalf("port 8443: %q", got)
	}

	c = tls.Client(dial(), &tls.Config{ServerName: "api.example.test", RootCAs: proxyRoots(t, p)})
	got = roundTrip(t, c, "GET /user HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
	c.Close()
	if !strings.Contains(got, "auth=Bearer "+testToken+"|") {
		t.Fatalf("token not swapped through the virtual network: %q", got)
	}

	c = tls.Client(dial(), &tls.Config{ServerName: "other.example.test", RootCAs: roots})
	got = roundTrip(t, c, "GET / HTTP/1.1\r\nHost: other.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
	if !strings.Contains(got, "auth=Bearer "+testPlaceholder+"|") || !c.ConnectionState().PeerCertificates[0].Equal(leaf) {
		t.Fatalf("other host was not passed through untouched: %q", got)
	}
	c.Close()

	// With nothing served, port 443 is a plain relay again.
	if err := p.Set(oauthState{}); err != nil {
		t.Fatal(err)
	}
	c = tls.Client(dial(), &tls.Config{ServerName: "api.example.test", RootCAs: roots})
	got = roundTrip(t, c, "GET / HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
	if !strings.Contains(got, "auth=Bearer "+testPlaceholder+"|") {
		t.Fatalf("after removal: %q", got)
	}
	c.Close()
	for _, a := range dialed {
		if a != "203.0.113.7:443" && a != "203.0.113.7:8443" {
			t.Fatalf("forwarder dialed %q", a)
		}
	}
}
