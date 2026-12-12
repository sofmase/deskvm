package main

import (
	"context"
	"io"
	"net"
	"net/netip"
	"strings"
	"testing"
	"time"
)

func TestWorkspaceDestinationAddresses(t *testing.T) {
	local := []netip.Prefix{netip.MustParsePrefix("8.8.8.0/24")}
	for _, s := range strings.Fields("0.0.0.0 127.1.2.3 10.0.0.1 100.64.0.1 169.254.169.254 192.0.2.1 224.0.0.1 255.255.255.255 ::1 ::ffff:127.0.0.1 fd12::1 fe80::1 64:ff9b::1 2001:db8::1 2002::1 2620:4f:8000::1 8.8.8.42") {
		if permittedAddress(netip.MustParseAddr(s), local) {
			t.Errorf("accepted restricted or locally assigned address %s", s)
		}
	}
	for _, s := range []string{"1.1.1.1", "2606:4700:4700::1111"} {
		if !permittedAddress(netip.MustParseAddr(s), local) {
			t.Errorf("rejected public address %s", s)
		}
	}
}

func TestWorkspaceChecksEveryDNSAnswerBeforeCONNECT(t *testing.T) {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	got := make(chan string, 1)
	go func() {
		c, err := listener.Accept()
		if err != nil {
			got <- err.Error()
			return
		}
		defer c.Close()
		_ = c.SetReadDeadline(time.Now().Add(2 * time.Second))
		data, _ := io.ReadAll(c)
		got <- string(data)
	}()
	req := workspaceRequest{Host: "example.com", Path: "/", Proxy: listener.Addr().String()}
	lookup := func(_ context.Context, _, _ string) ([]netip.Addr, error) {
		return []netip.Addr{netip.MustParseAddr("1.1.1.1"), netip.MustParseAddr("::ffff:127.0.0.1")}, nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	if _, err := workspaceGET(ctx, req, lookup); err == nil || !strings.Contains(err.Error(), "local or reserved") {
		t.Fatalf("unexpected mixed-address outcome: %v", err)
	}
	if got := <-got; got != "" {
		t.Fatalf("unexpected proxy request %q", got)
	}
}

func TestWorkspaceProxyFailureHasNoDirectFallback(t *testing.T) {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	proxy := listener.Addr().String()
	listener.Close()
	req := workspaceRequest{Host: "example.com", Path: "/", Proxy: proxy}
	lookup := func(_ context.Context, _, _ string) ([]netip.Addr, error) {
		t.Fatal("resolved a destination with no configured proxy available")
		return nil, nil
	}
	if _, err := workspaceGET(context.Background(), req, lookup); err == nil || !strings.Contains(err.Error(), "proxy unavailable") {
		t.Fatalf("unexpected proxy failure: %v", err)
	}
	req.TrustedCA = "invalid certificate"
	if _, err := workspaceGET(context.Background(), req, lookup); err == nil || !strings.Contains(err.Error(), "CA certificate") {
		t.Fatalf("unexpected CA result: %v", err)
	}
}

func TestLocalDirectTransport(t *testing.T) {
	req := workspaceRequest{Host: "registry.example.org", Path: "/", Proxy: "builtin"}
	calls := 0
	lookup := func(_ context.Context, _, name string) ([]netip.Addr, error) {
		calls++
		if name != "registry.example.org." {
			t.Fatal("unexpected lookup")
		}
		return []netip.Addr{netip.MustParseAddr("1.1.1.1"), netip.MustParseAddr("127.0.0.1")}, nil
	}
	if _, e := workspaceGET(context.Background(), req, lookup); e == nil || calls != 0 {
		t.Fatal("GET must require the proxy")
	}
	if _, e := workspaceTransfer(context.Background(), req, lookup, true); e == nil || !strings.Contains(e.Error(), "local or reserved") || calls != 1 {
		t.Fatal("unapproved route", e)
	}
	dest, err := workspaceAddress(context.Background(), req, func(context.Context, string, string) ([]netip.Addr, error) {
		return []netip.Addr{netip.MustParseAddr("1.1.1.1")}, nil
	})
	if err != nil || dest != "1.1.1.1:443" {
		t.Fatal(dest, err)
	}
}
