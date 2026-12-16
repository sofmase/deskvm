// OAuth accounts. deskvm pushes, per VM, the providers the VM may use: their API hosts, the
// placeholder the guest holds instead of a token, and the current access token. For a guest
// connection to port 443 whose TLS server name is one of those hosts, deskvm-net terminates TLS
// with a certificate from the VM's own CA, replaces the placeholder in the request's credentials
// with the token and relays the request to the real host over verified TLS. Every other
// connection is relayed untouched and is never decrypted. Tokens exist here only in memory; they
// come from deskvm over the API socket, never from the guest.
package main

import (
	"bufio"
	"crypto"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/base64"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"log"
	"math/big"
	"net"
	"net/http"
	"os"
	"sort"
	"strings"
	"sync"
	"time"
)

const placeholderPrefix = "deskvm-oauth-"

type oauthProvider struct {
	ID          string   `json:"id"`
	Hosts       []string `json:"hosts"`
	Placeholder string   `json:"placeholder"`
	Token       string   `json:"token"`
}

type oauthState struct {
	Version   string          `json:"version"`
	Providers []oauthProvider `json:"providers"`
}

type oauthProxy struct {
	caPrefix string // <vm>/oauth-ca: .crt and .key are created on first use

	mu      sync.RWMutex
	state   oauthState
	ca      *x509.Certificate
	caKey   crypto.Signer
	leafKey *ecdsa.PrivateKey
	leaves  map[string]*tls.Certificate

	roots       *x509.CertPool // roots for the real hosts; nil means the Mac's
	peekTimeout time.Duration
}

func newOAuthProxy(caPrefix string) *oauthProxy {
	return &oauthProxy{caPrefix: caPrefix, leaves: map[string]*tls.Certificate{}, peekTimeout: 10 * time.Second}
}

func validProviderID(id string) bool {
	if len(id) == 0 || len(id) > 32 {
		return false
	}
	for _, c := range id {
		if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-') {
			return false
		}
	}
	return true
}

func validOAuthHost(h string) bool {
	name := strings.TrimPrefix(h, "*.")
	if name == "" || len(name) > 253 || !strings.Contains(name, ".") {
		return false
	}
	for _, label := range strings.Split(name, ".") {
		if len(label) == 0 || len(label) > 63 {
			return false
		}
		for _, c := range label {
			if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-') {
				return false
			}
		}
	}
	return true
}

// A value that goes into an HTTP header: printable ASCII only, so nothing can be smuggled into
// the request.
func headerSafe(s string) bool {
	for i := 0; i < len(s); i++ {
		if s[i] < 0x21 || s[i] > 0x7e {
			return false
		}
	}
	return s != ""
}

func (st oauthState) validate() error {
	seen := map[string]bool{}
	for _, p := range st.Providers {
		if !validProviderID(p.ID) || seen[p.ID] {
			return fmt.Errorf("bad or repeated provider %q", p.ID)
		}
		seen[p.ID] = true
		if len(p.Hosts) == 0 {
			return fmt.Errorf("%s: no API hosts", p.ID)
		}
		for _, h := range p.Hosts {
			if !validOAuthHost(h) {
				return fmt.Errorf("%s: bad host %q", p.ID, h)
			}
		}
		if !strings.HasPrefix(p.Placeholder, placeholderPrefix) || len(p.Placeholder) < 24 || !headerSafe(p.Placeholder) {
			return fmt.Errorf("%s: bad placeholder", p.ID)
		}
		if !headerSafe(p.Token) || strings.Contains(p.Token, p.Placeholder) {
			return fmt.Errorf("%s: bad token", p.ID)
		}
	}
	return nil
}

// Set replaces what the proxy serves. An empty list turns it off.
func (p *oauthProxy) Set(st oauthState) error {
	if err := st.validate(); err != nil {
		return err
	}
	if len(st.Providers) > 0 {
		if err := p.loadCA(); err != nil {
			return err
		}
	}
	p.mu.Lock()
	p.state = st
	p.mu.Unlock()
	return nil
}

func (p *oauthProxy) active() bool {
	p.mu.RLock()
	defer p.mu.RUnlock()
	return len(p.state.Providers) > 0
}

// writeText lists what is served, without tokens.
func (p *oauthProxy) writeText(w io.Writer) {
	p.mu.RLock()
	defer p.mu.RUnlock()
	fmt.Fprintf(w, "version=%s\n", p.state.Version)
	for _, pr := range p.state.Providers {
		fmt.Fprintf(w, "provider\t%s\t%s\n", pr.ID, strings.Join(pr.Hosts, ","))
	}
}

func hostMatches(pattern, host string) bool {
	if suffix, ok := strings.CutPrefix(pattern, "*"); ok {
		return strings.HasSuffix(host, suffix) && len(host) > len(suffix)
	}
	return pattern == host
}

// provider returns the provider whose API host is host, as it is now.
func (p *oauthProxy) provider(host string) (oauthProvider, bool) {
	host = strings.TrimSuffix(strings.ToLower(host), ".")
	p.mu.RLock()
	defer p.mu.RUnlock()
	for _, pr := range p.state.Providers {
		for _, h := range pr.Hosts {
			if hostMatches(h, host) {
				return pr, true
			}
		}
	}
	return oauthProvider{}, false
}

func writeFileAtomic(path string, data []byte, mode os.FileMode) error {
	tmp := fmt.Sprintf("%s.%d.tmp", path, os.Getpid())
	f, err := os.OpenFile(tmp, os.O_CREATE|os.O_EXCL|os.O_WRONLY, mode)
	if err != nil {
		return err
	}
	if _, err := f.Write(data); err != nil {
		f.Close()
		os.Remove(tmp)
		return err
	}
	if err := f.Close(); err != nil {
		os.Remove(tmp)
		return err
	}
	return os.Rename(tmp, path)
}

// loadCA reads the VM's CA, creating it the first time. The key stays on the Mac (0600).
func (p *oauthProxy) loadCA() error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.ca != nil {
		return nil
	}
	if p.caPrefix == "" {
		return errors.New("deskvm-net was started without -oauth-ca")
	}
	crtPath, keyPath := p.caPrefix+".crt", p.caPrefix+".key"
	crtPEM, err1 := os.ReadFile(crtPath)
	keyPEM, err2 := os.ReadFile(keyPath)
	if err1 != nil || err2 != nil {
		key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		if err != nil {
			return err
		}
		serial, err := rand.Int(rand.Reader, new(big.Int).Lsh(big.NewInt(1), 127))
		if err != nil {
			return err
		}
		tmpl := &x509.Certificate{
			SerialNumber:          serial,
			Subject:               pkix.Name{CommonName: "DeskVM OAuth proxy", Organization: []string{"DeskVM"}},
			NotBefore:             time.Now().Add(-time.Hour),
			NotAfter:              time.Now().AddDate(10, 0, 0),
			IsCA:                  true,
			BasicConstraintsValid: true,
			MaxPathLenZero:        true,
			KeyUsage:              x509.KeyUsageCertSign | x509.KeyUsageCRLSign,
		}
		der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &key.PublicKey, key)
		if err != nil {
			return err
		}
		keyDER, err := x509.MarshalPKCS8PrivateKey(key)
		if err != nil {
			return err
		}
		keyPEM = pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: keyDER})
		crtPEM = pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
		if err := writeFileAtomic(keyPath, keyPEM, 0o600); err != nil {
			return err
		}
		if err := writeFileAtomic(crtPath, crtPEM, 0o644); err != nil {
			return err
		}
	}
	if fi, err := os.Stat(keyPath); err == nil && fi.Mode().Perm()&0o077 != 0 {
		_ = os.Chmod(keyPath, 0o600)
	}
	pair, err := tls.X509KeyPair(crtPEM, keyPEM)
	if err != nil {
		return fmt.Errorf("oauth CA: %w", err)
	}
	ca, err := x509.ParseCertificate(pair.Certificate[0])
	if err != nil {
		return err
	}
	signer, ok := pair.PrivateKey.(crypto.Signer)
	if !ok || !ca.IsCA {
		return errors.New("oauth CA: not a CA key pair")
	}
	leafKey, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return err
	}
	p.ca, p.caKey, p.leafKey = ca, signer, leafKey
	return nil
}

// leaf returns a certificate for host from the VM's CA (cached for a few days).
func (p *oauthProxy) leaf(host string) (*tls.Certificate, error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.ca == nil {
		return nil, errors.New("no oauth CA")
	}
	if c, ok := p.leaves[host]; ok && time.Until(c.Leaf.NotAfter) > 24*time.Hour {
		return c, nil
	}
	serial, err := rand.Int(rand.Reader, new(big.Int).Lsh(big.NewInt(1), 127))
	if err != nil {
		return nil, err
	}
	tmpl := &x509.Certificate{
		SerialNumber: serial,
		Subject:      pkix.Name{CommonName: host},
		DNSNames:     []string{host},
		NotBefore:    time.Now().Add(-time.Hour),
		NotAfter:     time.Now().Add(7 * 24 * time.Hour),
		KeyUsage:     x509.KeyUsageDigitalSignature,
		ExtKeyUsage:  []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, p.ca, &p.leafKey.PublicKey, p.caKey)
	if err != nil {
		return nil, err
	}
	leaf, err := x509.ParseCertificate(der)
	if err != nil {
		return nil, err
	}
	c := &tls.Certificate{Certificate: [][]byte{der, p.ca.Raw}, PrivateKey: p.leafKey, Leaf: leaf}
	if len(p.leaves) > 256 {
		p.leaves = map[string]*tls.Certificate{}
	}
	p.leaves[host] = c
	return c, nil
}

// recordConn remembers what was read, so the bytes read to find the server name can be replayed.
type recordConn struct {
	net.Conn
	buf []byte
}

func (c *recordConn) Read(b []byte) (int, error) {
	n, err := c.Conn.Read(b)
	c.buf = append(c.buf, b[:n]...)
	return n, err
}

func (c *recordConn) Write([]byte) (int, error) { return 0, errors.New("read only") }

// prefixConn reads prefix before the connection.
type prefixConn struct {
	net.Conn
	prefix []byte
}

func (c *prefixConn) Read(b []byte) (int, error) {
	if len(c.prefix) > 0 {
		n := copy(b, c.prefix)
		c.prefix = c.prefix[n:]
		return n, nil
	}
	return c.Conn.Read(b)
}

func (c *prefixConn) CloseWrite() error { return closeWrite(c.Conn) }

// bufConn reads through a bufio.Reader that may hold bytes already read from the connection.
type bufConn struct {
	net.Conn
	r *bufio.Reader
}

func (c *bufConn) Read(b []byte) (int, error) { return c.r.Read(b) }
func (c *bufConn) CloseWrite() error          { return closeWrite(c.Conn) }

func closeWrite(c net.Conn) error {
	if cw, ok := c.(interface{ CloseWrite() error }); ok {
		return cw.CloseWrite()
	}
	return c.Close()
}

var errPeeked = errors.New("peeked")

// peekServerName reads the TLS ClientHello and returns its server name ("" when there is none
// or the bytes are not TLS). Every byte read stays in c.buf.
func peekServerName(c *recordConn) string {
	var name string
	srv := tls.Server(c, &tls.Config{GetConfigForClient: func(h *tls.ClientHelloInfo) (*tls.Config, error) {
		name = h.ServerName
		return nil, errPeeked
	}})
	_ = srv.Handshake()
	return strings.TrimSuffix(strings.ToLower(name), ".")
}

// relay copies both ways until both sides are done.
func relay(a, b net.Conn) {
	done := make(chan struct{}, 2)
	go func() { _, _ = io.Copy(b, a); _ = closeWrite(b); done <- struct{}{} }()
	go func() { _, _ = io.Copy(a, b); _ = closeWrite(a); done <- struct{}{} }()
	<-done
	<-done
}

// intercept is forwarder.Intercept: it takes port 443 while any provider is served.
func (p *oauthProxy) intercept(guest, outbound net.Conn, port uint16) bool {
	if port != 443 || !p.active() {
		return false
	}
	p.handle(guest, outbound)
	return true
}

func (p *oauthProxy) handle(guest, outbound net.Conn) {
	defer guest.Close()
	defer outbound.Close()
	rec := &recordConn{Conn: guest}
	_ = guest.SetReadDeadline(time.Now().Add(p.peekTimeout))
	name := peekServerName(rec)
	_ = guest.SetReadDeadline(time.Time{})
	pr, ok := p.provider(name)
	replay := &prefixConn{Conn: guest, prefix: rec.buf}
	if !ok {
		relay(replay, outbound)
		return
	}
	if err := p.serve(replay, outbound, name, pr.ID); err != nil {
		log.Printf("oauth %s via %s: %v", pr.ID, name, err)
	}
}

// serve terminates the guest's TLS for host and relays its requests to the real host.
func (p *oauthProxy) serve(guest, outbound net.Conn, host, id string) error {
	cert, err := p.leaf(host)
	if err != nil {
		return err
	}
	g := tls.Server(guest, &tls.Config{Certificates: []tls.Certificate{*cert}, NextProtos: []string{"http/1.1"}, MinVersion: tls.VersionTLS12})
	_ = g.SetDeadline(time.Now().Add(30 * time.Second))
	if err := g.Handshake(); err != nil {
		return fmt.Errorf("guest handshake: %w", err)
	}
	_ = g.SetDeadline(time.Time{})
	u := tls.Client(outbound, &tls.Config{ServerName: host, RootCAs: p.roots, NextProtos: []string{"http/1.1"}, MinVersion: tls.VersionTLS12})
	_ = u.SetDeadline(time.Now().Add(30 * time.Second))
	if err := u.Handshake(); err != nil {
		return fmt.Errorf("%s: %w", host, err)
	}
	_ = u.SetDeadline(time.Time{})
	defer g.Close()
	defer u.Close()
	gc := &capped{r: g, n: -1}
	gr, ur := bufio.NewReader(gc), bufio.NewReader(u)
	for {
		// A request's line and headers are bounded in size and time; its body is not.
		gc.n = maxRequestHead
		_ = g.SetReadDeadline(time.Now().Add(requestIdle))
		req, err := http.ReadRequest(gr)
		gc.n = -1
		_ = g.SetReadDeadline(time.Time{})
		if err != nil {
			return nil
		}
		switch strings.ToUpper(req.Method) {
		case "TRACE", "TRACK", "CONNECT":
			// TRACE echoes the request, credentials included, back to the guest.
			_, _ = io.WriteString(g, "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
			return nil
		}
		// Only for a request addressed to the name the TLS session was made for (a shared front
		// end, a CDN, could route another Host to someone else's service), and only while that
		// name is still one of the provider's hosts.
		if pr, ok := p.provider(host); ok && pr.ID == id && sameHost(req, host) {
			swapCredentials(req.Header, pr)
		}
		if _, ok := req.Header["User-Agent"]; !ok {
			req.Header["User-Agent"] = []string{""} // Request.Write would add Go's own
		}
		if strings.EqualFold(req.Header.Get("Expect"), "100-continue") {
			// Answer it here: the body follows at once, and the host still sees the request.
			req.Header.Del("Expect")
			if _, err := io.WriteString(g, "HTTP/1.1 100 Continue\r\n\r\n"); err != nil {
				return nil
			}
		}
		if err := req.Write(u); err != nil {
			return nil
		}
		resp, err := http.ReadResponse(ur, req)
		if err != nil {
			return nil
		}
		if resp.StatusCode == http.StatusSwitchingProtocols {
			if err := resp.Write(g); err != nil {
				return nil
			}
			relay(&bufConn{Conn: g, r: gr}, &bufConn{Conn: u, r: ur})
			return nil
		}
		err = resp.Write(g)
		resp.Body.Close()
		if err != nil || req.Close || resp.Close {
			return nil
		}
	}
}

const (
	maxRequestHead = 1 << 20
	requestIdle    = 5 * time.Minute
)

var errRequestHead = errors.New("request line and headers too large")

// capped reads at most n more bytes (n < 0: no limit).
type capped struct {
	r io.Reader
	n int64
}

func (c *capped) Read(b []byte) (int, error) {
	if c.n < 0 {
		return c.r.Read(b)
	}
	if c.n == 0 {
		return 0, errRequestHead
	}
	if int64(len(b)) > c.n {
		b = b[:c.n]
	}
	k, err := c.r.Read(b)
	c.n -= int64(k)
	return k, err
}

// sameHost reports whether the request is addressed to host (Host header and any absolute URL).
func sameHost(req *http.Request, host string) bool {
	name := func(h string) string {
		if n, _, err := net.SplitHostPort(h); err == nil {
			h = n
		}
		return strings.TrimSuffix(strings.ToLower(h), ".")
	}
	if name(req.Host) != host {
		return false
	}
	return req.URL == nil || req.URL.Host == "" || name(req.URL.Host) == host
}

// swapCredentials puts the provider's token where the guest put its placeholder: the
// Authorization header (Bearer, token, or the password of Basic) and GitLab's Private-Token.
// A request without the placeholder is left as it is.
func swapCredentials(h http.Header, pr oauthProvider) bool {
	changed := false
	if v := h.Get("Authorization"); v != "" {
		if strings.Contains(v, pr.Placeholder) {
			h.Set("Authorization", strings.ReplaceAll(v, pr.Placeholder, pr.Token))
			changed = true
		} else if scheme, enc, ok := strings.Cut(v, " "); ok && strings.EqualFold(scheme, "basic") {
			if dec, err := base64.StdEncoding.DecodeString(strings.TrimSpace(enc)); err == nil {
				if user, pass, ok := strings.Cut(string(dec), ":"); ok && pass == pr.Placeholder {
					h.Set("Authorization", "Basic "+base64.StdEncoding.EncodeToString([]byte(user+":"+pr.Token)))
					changed = true
				}
			}
		}
	}
	if v := h.Get("Private-Token"); v != "" && strings.TrimSpace(v) == pr.Placeholder {
		h.Del("Private-Token")
		h.Set("Authorization", "Bearer "+pr.Token)
		changed = true
	}
	return changed
}

// providersText is the provider list for logs (no tokens).
func (st oauthState) providersText() string {
	var ids []string
	for _, p := range st.Providers {
		ids = append(ids, p.ID)
	}
	sort.Strings(ids)
	return strings.Join(ids, ",")
}
