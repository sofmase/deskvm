// Workspace gateway requests always use the configured proxy. Local Direct can
// explicitly select the built-in TCP transport for a command-scoped tunnel.
package main

import (
	"bufio"
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"strings"
	"time"
)

type workspaceRequest struct {
	Recipient string `json:"recipient,omitempty"`
	Host      string `json:"host"`
	Path      string `json:"path"`
	Proxy     string `json:"proxy"`
	TrustedCA string `json:"trusted_ca"`
}

var nonPublic = func() []netip.Prefix {
	var out []netip.Prefix
	for _, prefix := range strings.Fields("0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12 192.0.0.0/24 192.0.2.0/24 192.31.196.0/24 192.52.193.0/24 192.88.99.0/24 192.168.0.0/16 192.175.48.0/24 198.18.0.0/15 198.51.100.0/24 203.0.113.0/24 224.0.0.0/4 240.0.0.0/4 2001::/23 2001:db8::/32 2002::/16 2620:4f:8000::/48 3fff::/20") {
		out = append(out, netip.MustParsePrefix(prefix))
	}
	return out
}()

func permittedAddress(addr netip.Addr, local []netip.Prefix) bool {
	addr = addr.Unmap()
	if !addr.IsGlobalUnicast() || addr.IsPrivate() ||
		(addr.Is6() && !netip.MustParsePrefix("2000::/3").Contains(addr)) {
		return false
	}
	for _, list := range [][]netip.Prefix{nonPublic, local} {
		for _, p := range list {
			if p.Contains(addr) {
				return false
			}
		}
	}
	return true
}

func workspaceGET(ctx context.Context, req workspaceRequest, lookup func(context.Context, string, string) ([]netip.Addr, error)) ([]byte, error) {
	return workspaceTransfer(ctx, req, lookup, false)
}

func workspaceConnect(host, proxy string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 90*time.Second)
	defer cancel()
	_, err := workspaceTransfer(ctx, workspaceRequest{Host: host, Proxy: proxy, Path: "/"}, net.DefaultResolver.LookupNetIP, true)
	return err
}

// Resolve once, validate every answer and pin the numeric destination for this socket.
func workspaceAddress(ctx context.Context, req workspaceRequest, lookup func(context.Context, string, string) ([]netip.Addr, error)) (string, error) {
	locals, err := net.InterfaceAddrs()
	if err != nil {
		return "", errors.New("could not check Mac interface addresses")
	}
	var prefixes []netip.Prefix
	for _, a := range locals {
		p, e := netip.ParsePrefix(a.String())
		if e != nil {
			return "", errors.New("could not verify a Mac interface prefix")
		}
		prefixes = append(prefixes, p)
	}
	addrs, err := lookup(ctx, "ip", req.Host+".")
	if err != nil || len(addrs) == 0 {
		return "", errors.New("approved destination could not be resolved")
	}
	for _, addr := range addrs {
		if !permittedAddress(addr, prefixes) {
			return "", errors.New("destination resolves to a local or reserved address")
		}
	}
	dest := netip.AddrPortFrom(addrs[0].Unmap(), 443).String()
	return dest, nil
}

func workspaceTransfer(ctx context.Context, req workspaceRequest, lookup func(context.Context, string, string) ([]netip.Addr, error), tunnel bool) ([]byte, error) {
	proxy, err := netip.ParseAddrPort(req.Proxy)
	builtin := tunnel && req.Proxy == "builtin"
	if !builtin && (err != nil || proxy.Port() == 0 || !proxy.Addr().IsLoopback()) {
		return nil, errors.New("the workspace requires its configured loopback CONNECT proxy")
	}
	if len(req.Host) > 253 || !strings.Contains(req.Host, ".") || strings.HasSuffix(req.Host, ".") {
		return nil, errors.New("invalid approved destination")
	}
	for _, label := range strings.Split(req.Host, ".") {
		if len(label) == 0 || len(label) > 63 || label[0] == '-' || label[len(label)-1] == '-' {
			return nil, errors.New("invalid destination label")
		}
		for _, c := range label {
			if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-') {
				return nil, errors.New("invalid destination name")
			}
		}
	}
	if !strings.HasPrefix(req.Path, "/") || strings.HasPrefix(req.Path, "//") || len(req.Path) > 4096 {
		return nil, errors.New("invalid HTTPS request path")
	}
	uri, err := url.ParseRequestURI(req.Path)
	if err != nil || uri.IsAbs() || uri.Host != "" || uri.Fragment != "" {
		return nil, errors.New("invalid HTTPS request path")
	}
	uri.Scheme = "https"
	uri.Host = req.Host
	cfg := &tls.Config{ServerName: req.Host, MinVersion: tls.VersionTLS12}
	if req.TrustedCA != "" {
		roots := x509.NewCertPool()
		if !roots.AppendCertsFromPEM([]byte(req.TrustedCA)) {
			return nil, errors.New("invalid workspace CA certificate")
		}
		cfg.RootCAs = roots
	}
	var raw net.Conn
	var dest string
	if builtin {
		dest, err = workspaceAddress(ctx, req, lookup)
		if err != nil {
			return nil, err
		}
		raw, err = (&net.Dialer{}).DialContext(ctx, "tcp", dest)
		if err != nil {
			return nil, errors.New("approved destination unavailable")
		}
	} else {
		raw, err = (&net.Dialer{}).DialContext(ctx, "tcp", proxy.String())
		if err != nil {
			return nil, fmt.Errorf("configured proxy unavailable: %w", err)
		}
	}
	defer raw.Close()
	stop := context.AfterFunc(ctx, func() { raw.Close() })
	defer stop()
	if deadline, ok := ctx.Deadline(); ok {
		raw.SetDeadline(deadline)
	}
	if !builtin {
		dest, err = workspaceAddress(ctx, req, lookup)
		if err != nil {
			return nil, err
		}
		connect := &http.Request{Method: "CONNECT", URL: &url.URL{Opaque: dest}, Host: dest}
		if err = connect.Write(raw); err != nil {
			return nil, err
		}
		br := bufio.NewReader(io.LimitReader(raw, 32768))
		resp, err := http.ReadResponse(br, connect)
		if err != nil || resp.StatusCode != 200 || br.Buffered() != 0 {
			return nil, errors.New("configured proxy refused the destination")
		}
	}
	if tunnel {
		// The guest handles TLS. This socket carries no operator-injected headers.
		if _, err = fmt.Fprintln(os.Stdout, `{"ok":true}`); err != nil {
			return nil, err
		}
		go func() { _, _ = io.Copy(raw, os.Stdin); raw.Close() }()
		_, err = io.Copy(os.Stdout, raw)
		return nil, err
	}
	secure := tls.Client(raw, cfg)
	if err = secure.HandshakeContext(ctx); err != nil {
		return nil, fmt.Errorf("destination TLS: %w", err)
	}
	// http.Transport enforces bounded headers and HTTP framing. Its only dial
	// hook yields this already-authenticated tunnel for this one transaction.
	tr := &http.Transport{DisableKeepAlives: true, DisableCompression: true, MaxResponseHeaderBytes: 32768,
		DialTLSContext: func(context.Context, string, string) (net.Conn, error) { return secure, nil },
		DialContext: func(context.Context, string, string) (net.Conn, error) {
			return nil, errors.New("direct route unavailable")
		}}
	defer tr.CloseIdleConnections()
	request, err := http.NewRequestWithContext(ctx, "GET", uri.String(), nil)
	if err != nil {
		return nil, err
	}
	if req.Recipient != "" {
		if len(req.Recipient) != 64 || strings.Trim(req.Recipient, "0123456789abcdef") != "" || !strings.HasPrefix(req.Path, "/deskvm/v1/") {
			return nil, errors.New("invalid Direct recipient")
		}
		request.Header.Set("DeskVM-Recipient", req.Recipient)
	}
	result, err := tr.RoundTrip(request)
	if err != nil {
		return nil, err
	}
	defer result.Body.Close()
	if result.StatusCode < 200 || result.StatusCode >= 300 {
		return nil, fmt.Errorf("destination returned HTTP %d", result.StatusCode)
	}
	const limit = 4 << 20
	data, err := io.ReadAll(io.LimitReader(result.Body, limit+1))
	if len(data) > limit {
		return nil, errors.New("response exceeds 4 MiB")
	}
	return data, err
}

func workspaceHTTPS() error {
	reader := bufio.NewReaderSize(os.Stdin, 32768)
	line, err := reader.ReadSlice('\n')
	if errors.Is(err, bufio.ErrBufferFull) {
		return errors.New("oversized HTTPS configuration")
	}
	if err != nil {
		return err
	}
	var request workspaceRequest
	if err = json.Unmarshal(line, &request); err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	go func() { reader.ReadByte(); cancel() }()
	data, err := workspaceGET(ctx, request, net.DefaultResolver.LookupNetIP)
	if err != nil {
		return err
	}
	_, err = os.Stdout.Write(data)
	return err
}
