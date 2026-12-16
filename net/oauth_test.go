package main

import (
	"bufio"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/base64"
	"fmt"
	"io"
	"math/big"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const (
	testPlaceholder = "deskvm-oauth-github-0123456789ab"
	testToken       = "gho_realtoken123"
)

// upstream is a TLS server for api.example.test and other.example.test, signed by its own CA.
// It answers each request with the credentials it received.
func upstream(t *testing.T) (addr string, roots *x509.CertPool, leaf *x509.Certificate) {
	t.Helper()
	caKey, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	caTmpl := &x509.Certificate{SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "test upstream CA"},
		NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour), IsCA: true, BasicConstraintsValid: true,
		KeyUsage: x509.KeyUsageCertSign}
	caDER, _ := x509.CreateCertificate(rand.Reader, caTmpl, caTmpl, &caKey.PublicKey, caKey)
	ca, _ := x509.ParseCertificate(caDER)
	key, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	tmpl := &x509.Certificate{SerialNumber: big.NewInt(2), Subject: pkix.Name{CommonName: "upstream"},
		DNSNames: []string{"api.example.test", "other.example.test"}, NotBefore: time.Now().Add(-time.Hour),
		NotAfter: time.Now().Add(time.Hour), ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}
	der, _ := x509.CreateCertificate(rand.Reader, tmpl, ca, &key.PublicKey, caKey)
	leaf, _ = x509.ParseCertificate(der)
	roots = x509.NewCertPool()
	roots.AddCert(ca)
	ln, err := tls.Listen("tcp", "127.0.0.1:0", &tls.Config{Certificates: []tls.Certificate{{Certificate: [][]byte{der}, PrivateKey: key}}})
	if err != nil {
		t.Fatal(err)
	}
	srv := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		fmt.Fprintf(w, "auth=%s|private=%s|ua=%s|body=%s", r.Header.Get("Authorization"), r.Header.Get("Private-Token"), r.Header.Get("User-Agent"), body)
	})}
	go srv.Serve(ln)
	t.Cleanup(func() { srv.Close() })
	return ln.Addr().String(), roots, leaf
}

// proxied opens a guest connection through the proxy to the upstream and returns the guest end.
func proxied(t *testing.T, p *oauthProxy, upstreamAddr string) net.Conn {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		guest, err := ln.Accept()
		if err != nil {
			return
		}
		out, err := net.Dial("tcp", upstreamAddr)
		if err != nil {
			guest.Close()
			return
		}
		if !p.intercept(guest, out, 443) {
			relay(guest, out)
			guest.Close()
			out.Close()
		}
	}()
	c, err := net.Dial("tcp", ln.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	return c
}

func newTestProxy(t *testing.T, roots *x509.CertPool) *oauthProxy {
	t.Helper()
	p := newOAuthProxy(filepath.Join(t.TempDir(), "oauth-ca"))
	p.roots = roots
	if err := p.Set(oauthState{Version: "1", Providers: []oauthProvider{{ID: "github", Hosts: []string{"api.example.test"}, Placeholder: testPlaceholder, Token: testToken}}}); err != nil {
		t.Fatal(err)
	}
	return p
}

func proxyRoots(t *testing.T, p *oauthProxy) *x509.CertPool {
	t.Helper()
	pemBytes, err := os.ReadFile(p.caPrefix + ".crt")
	if err != nil {
		t.Fatal(err)
	}
	pool := x509.NewCertPool()
	if !pool.AppendCertsFromPEM(pemBytes) {
		t.Fatal("bad CA PEM")
	}
	return pool
}

func roundTrip(t *testing.T, c net.Conn, req string) string {
	t.Helper()
	if _, err := io.WriteString(c, req); err != nil {
		t.Fatal(err)
	}
	_ = c.SetReadDeadline(time.Now().Add(10 * time.Second))
	resp, err := http.ReadResponse(bufio.NewReader(c), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	b, _ := io.ReadAll(resp.Body)
	return string(b)
}

func TestOAuthSwapsThePlaceholder(t *testing.T) {
	addr, roots, _ := upstream(t)
	p := newTestProxy(t, roots)
	c := tls.Client(proxied(t, p, addr), &tls.Config{ServerName: "api.example.test", RootCAs: proxyRoots(t, p)})
	defer c.Close()
	got := roundTrip(t, c, "GET /user HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
	if !strings.Contains(got, "auth=Bearer "+testToken+"|") {
		t.Fatalf("token not swapped in: %q", got)
	}
	if !strings.Contains(got, "|ua=|") {
		t.Fatalf("a User-Agent was added: %q", got)
	}
	// Keep-alive: a second request on the same connection, GitHub's "token" scheme.
	got = roundTrip(t, c, "POST /x HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: token "+testPlaceholder+"\r\nContent-Length: 5\r\n\r\nhello")
	if !strings.Contains(got, "auth=token "+testToken+"|") || !strings.Contains(got, "body=hello") {
		t.Fatalf("second request: %q", got)
	}
}

func TestOAuthOpenConnectionFollowsTheState(t *testing.T) {
	addr, roots, _ := upstream(t)
	p := newTestProxy(t, roots)
	c := tls.Client(proxied(t, p, addr), &tls.Config{ServerName: "api.example.test", RootCAs: proxyRoots(t, p)})
	defer c.Close()
	req := "GET / HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer " + testPlaceholder + "\r\n\r\n"
	if got := roundTrip(t, c, req); !strings.Contains(got, "auth=Bearer "+testToken+"|") {
		t.Fatalf("token not swapped in: %q", got)
	}
	// The provider no longer covers this host: the open connection stops getting the token.
	if err := p.Set(oauthState{Version: "2", Providers: []oauthProvider{{ID: "github", Hosts: []string{"other.example.test"}, Placeholder: testPlaceholder, Token: testToken}}}); err != nil {
		t.Fatal(err)
	}
	if got := roundTrip(t, c, req); strings.Contains(got, testToken) {
		t.Fatalf("token served after the host was dropped: %q", got)
	}
}

func TestOAuthRefusesTraceAndEndlessHeaders(t *testing.T) {
	addr, roots, _ := upstream(t)
	p := newTestProxy(t, roots)
	c := tls.Client(proxied(t, p, addr), &tls.Config{ServerName: "api.example.test", RootCAs: proxyRoots(t, p)})
	defer c.Close()
	if _, err := io.WriteString(c, "TRACE / HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n"); err != nil {
		t.Fatal(err)
	}
	_ = c.SetReadDeadline(time.Now().Add(10 * time.Second))
	resp, err := http.ReadResponse(bufio.NewReader(c), nil)
	if err != nil || resp.StatusCode != http.StatusMethodNotAllowed {
		t.Fatalf("TRACE: %v %v", resp, err)
	}

	c2 := tls.Client(proxied(t, p, addr), &tls.Config{ServerName: "api.example.test", RootCAs: proxyRoots(t, p)})
	defer c2.Close()
	done := make(chan error, 1)
	go func() {
		_, err := io.WriteString(c2, "GET / HTTP/1.1\r\nHost: api.example.test\r\nX-Long: ")
		chunk := strings.Repeat("a", 64<<10)
		for i := 0; err == nil && i < 64; i++ { // 4 MiB, never ending the line
			_, err = io.WriteString(c2, chunk)
		}
		done <- err
	}()
	_ = c2.SetReadDeadline(time.Now().Add(10 * time.Second))
	if _, err := c2.Read(make([]byte, 1)); err == nil {
		t.Fatal("the proxy answered an endless header line")
	}
	if err := <-done; err == nil {
		t.Fatal("the proxy kept reading past the limit")
	}
}

func TestOAuthBasicPrivateTokenAndExpect(t *testing.T) {
	addr, roots, _ := upstream(t)
	p := newTestProxy(t, roots)
	c := tls.Client(proxied(t, p, addr), &tls.Config{ServerName: "api.example.test", RootCAs: proxyRoots(t, p)})
	defer c.Close()
	basic := base64.StdEncoding.EncodeToString([]byte("x-access-token:" + testPlaceholder))
	got := roundTrip(t, c, "GET /repo.git/info/refs HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Basic "+basic+"\r\n\r\n")
	want := base64.StdEncoding.EncodeToString([]byte("x-access-token:" + testToken))
	if !strings.Contains(got, "auth=Basic "+want+"|") {
		t.Fatalf("basic: %q", got)
	}
	got = roundTrip(t, c, "GET /api/v4/user HTTP/1.1\r\nHost: api.example.test\r\nPrivate-Token: "+testPlaceholder+"\r\n\r\n")
	if !strings.Contains(got, "auth=Bearer "+testToken+"|private=|") {
		t.Fatalf("private token: %q", got)
	}
	// Expect: 100-continue is answered by the proxy, then the body goes through.
	if _, err := io.WriteString(c, "PUT /up HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\nContent-Length: 3\r\nExpect: 100-continue\r\n\r\n"); err != nil {
		t.Fatal(err)
	}
	br := bufio.NewReader(c)
	line, _ := br.ReadString('\n')
	if !strings.HasPrefix(line, "HTTP/1.1 100") {
		t.Fatalf("no 100 Continue: %q", line)
	}
	br.ReadString('\n')
	io.WriteString(c, "abc")
	resp, err := http.ReadResponse(br, nil)
	if err != nil {
		t.Fatal(err)
	}
	b, _ := io.ReadAll(resp.Body)
	if !strings.Contains(string(b), "body=abc") {
		t.Fatalf("expect: %q", b)
	}
}

func TestOAuthLeavesOtherCredentialsAlone(t *testing.T) {
	addr, roots, _ := upstream(t)
	p := newTestProxy(t, roots)
	c := tls.Client(proxied(t, p, addr), &tls.Config{ServerName: "api.example.test", RootCAs: proxyRoots(t, p)})
	defer c.Close()
	got := roundTrip(t, c, "GET / HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer deskvm-oauth-github-wrong000000\r\n\r\n")
	if !strings.Contains(got, "auth=Bearer deskvm-oauth-github-wrong000000|") {
		t.Fatalf("a different placeholder was changed: %q", got)
	}
	got = roundTrip(t, c, "GET / HTTP/1.1\r\nHost: api.example.test\r\n\r\n")
	if !strings.Contains(got, "auth=|") {
		t.Fatalf("credentials were added: %q", got)
	}
	// Another Host on the same TLS session (domain fronting) gets no token.
	got = roundTrip(t, c, "GET / HTTP/1.1\r\nHost: other.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
	if !strings.Contains(got, "auth=Bearer "+testPlaceholder+"|") {
		t.Fatalf("a fronted Host got the token: %q", got)
	}
	got = roundTrip(t, c, "GET https://other.example.test/ HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
	if !strings.Contains(got, "auth=Bearer "+testPlaceholder+"|") {
		t.Fatalf("an absolute URL to another host got the token: %q", got)
	}
	got = roundTrip(t, c, "GET / HTTP/1.1\r\nHost: API.example.test:443\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
	if !strings.Contains(got, "auth=Bearer "+testToken+"|") {
		t.Fatalf("the same host with a port and other case: %q", got)
	}
}

func TestOAuthOtherHostsAreNotDecrypted(t *testing.T) {
	addr, roots, leaf := upstream(t)
	p := newTestProxy(t, roots)
	// The guest trusts only the upstream's CA here: the handshake succeeds only if it reaches the
	// real server, so the proxy did not terminate TLS.
	c := tls.Client(proxied(t, p, addr), &tls.Config{ServerName: "other.example.test", RootCAs: roots})
	defer c.Close()
	got := roundTrip(t, c, "GET / HTTP/1.1\r\nHost: other.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
	if !strings.Contains(got, "auth=Bearer "+testPlaceholder+"|") {
		t.Fatalf("passthrough changed the request: %q", got)
	}
	if !c.ConnectionState().PeerCertificates[0].Equal(leaf) {
		t.Fatal("the guest did not see the real server's certificate")
	}
}

func TestOAuthUnverifiedUpstreamGetsNoToken(t *testing.T) {
	addr, _, _ := upstream(t)
	p := newTestProxy(t, x509.NewCertPool()) // trusts nothing: the "real host" cannot be verified
	c := tls.Client(proxied(t, p, addr), &tls.Config{ServerName: "api.example.test", RootCAs: proxyRoots(t, p)})
	defer c.Close()
	if err := c.Handshake(); err == nil {
		io.WriteString(c, "GET / HTTP/1.1\r\nHost: api.example.test\r\nAuthorization: Bearer "+testPlaceholder+"\r\n\r\n")
		_ = c.SetReadDeadline(time.Now().Add(5 * time.Second))
		if resp, err := http.ReadResponse(bufio.NewReader(c), nil); err == nil {
			b, _ := io.ReadAll(resp.Body)
			t.Fatalf("an unverified host answered: %q", b)
		}
	}
}

func TestOAuthOffMeansPlainRelay(t *testing.T) {
	p := newOAuthProxy("")
	if p.intercept(nil, nil, 443) {
		t.Fatal("intercepted with nothing to serve")
	}
	if err := p.Set(oauthState{Providers: []oauthProvider{{ID: "github", Hosts: []string{"api.github.com"}, Placeholder: testPlaceholder, Token: "t"}}}); err == nil {
		t.Fatal("served without a CA path")
	}
}

func TestOAuthStateIsValidated(t *testing.T) {
	ok := oauthProvider{ID: "github", Hosts: []string{"api.github.com", "*.googleapis.com"}, Placeholder: testPlaceholder, Token: "gho_x"}
	if err := (oauthState{Providers: []oauthProvider{ok}}).validate(); err != nil {
		t.Fatal(err)
	}
	for _, bad := range []oauthProvider{
		{ID: "Git Hub", Hosts: ok.Hosts, Placeholder: ok.Placeholder, Token: ok.Token},
		{ID: "github", Hosts: []string{"localhost"}, Placeholder: ok.Placeholder, Token: ok.Token},
		{ID: "github", Hosts: []string{"*"}, Placeholder: ok.Placeholder, Token: ok.Token},
		{ID: "github", Hosts: ok.Hosts, Placeholder: "short", Token: ok.Token},
		{ID: "github", Hosts: ok.Hosts, Placeholder: ok.Placeholder, Token: "a\r\nX-Evil: 1"},
		{ID: "github", Hosts: ok.Hosts, Placeholder: ok.Placeholder, Token: ""},
	} {
		if err := (oauthState{Providers: []oauthProvider{bad}}).validate(); err == nil {
			t.Fatalf("accepted %+v", bad)
		}
	}
	if hostMatches("*.googleapis.com", "googleapis.com") || !hostMatches("*.googleapis.com", "www.googleapis.com") {
		t.Fatal("wildcard match")
	}
}

func TestOAuthCAKeyIsPrivate(t *testing.T) {
	_, roots, _ := upstream(t)
	p := newTestProxy(t, roots)
	fi, err := os.Stat(p.caPrefix + ".key")
	if err != nil {
		t.Fatal(err)
	}
	if fi.Mode().Perm() != 0o600 {
		t.Fatalf("key mode %v", fi.Mode().Perm())
	}
	// A second proxy for the same VM reuses the CA.
	q := newOAuthProxy(p.caPrefix)
	if err := q.loadCA(); err != nil {
		t.Fatal(err)
	}
	if !q.ca.Equal(p.ca) {
		t.Fatal("CA was recreated")
	}
}
