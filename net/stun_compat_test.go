package main

import (
	"errors"
	"net"
	"testing"

	"github.com/pion/stun/v3"
	"github.com/pion/transport/v3"
)

// NetBird supplies its own v3 dialer. A failed dial must be returned to
// NetBird without retrying through the host's default network.
type recordedSTUNNet struct {
	transport.Net
	calls            int
	network, address string
	failure          error
}

func (n *recordedSTUNNet) Dial(network, address string) (net.Conn, error) {
	n.calls++
	n.network, n.address = network, address
	return nil, n.failure
}

func TestSTUNUsesProvidedTransport(t *testing.T) {
	n := &recordedSTUNNet{failure: errors.New("fixture declined")}
	uri, err := stun.ParseURI("stun:fixture.invalid:3478")
	if err != nil {
		t.Fatal(err)
	}
	c, err := stun.DialURI(uri, &stun.DialConfig{Net: n})
	if c != nil || !errors.Is(err, n.failure) || n.calls != 1 || n.network != "udp" || n.address != "fixture.invalid:3478" {
		t.Fatalf("unexpected dial %d %q %q, err=%v", n.calls, n.network, n.address, err)
	}
}

func TestSTUNDefaultTransport(t *testing.T) {
	peer, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer peer.Close()
	uri, err := stun.ParseURI("stun:" + peer.LocalAddr().String())
	if err != nil {
		t.Fatal(err)
	}
	c, err := stun.DialURI(uri, &stun.DialConfig{})
	if err != nil {
		t.Fatal(err)
	}
	if err := c.Close(); err != nil {
		t.Fatal(err)
	}
}

func TestSTUNAddressRoundTrip(t *testing.T) {
	for _, host := range []string{"192.0.2.2", "2001:db8::1"} {
		want := &stun.XORMappedAddress{IP: net.ParseIP(host), Port: 17111}
		msg, err := stun.Build(stun.TransactionID, stun.BindingSuccess, want)
		if err != nil {
			t.Fatal(err)
		}
		var got stun.XORMappedAddress
		if err := got.GetFrom(msg); err != nil {
			t.Fatal(err)
		}
		if !got.IP.Equal(want.IP) || got.Port != want.Port {
			t.Errorf("got %v, want %v", &got, want)
		}
	}
}
