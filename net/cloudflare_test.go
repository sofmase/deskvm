package main

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/miekg/dns"
	"golang.zx2c4.com/wireguard/conn"
)

func TestHedgedExchange(t *testing.T) {
	a, b := netip.MustParseAddr("192.0.2.1"), netip.MustParseAddr("192.0.2.2")
	q := new(dns.Msg).SetQuestion("example.com.", dns.TypeA)
	from := func(protocol string, s netip.Addr) *dns.Msg {
		return new(dns.Msg).SetQuestion(protocol+"."+s.String()+".", dns.TypeA)
	}
	run := func(exchange func(context.Context, string, netip.Addr, *dns.Msg) *dns.Msg) (string, time.Duration) {
		ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
		defer cancel()
		start := time.Now()
		r := hedgedExchange(ctx, []netip.Addr{a, b}, q, exchange)
		if r == nil {
			return "", time.Since(start)
		}
		return r.Question[0].Name, time.Since(start)
	}

	// The first resolver's answer is lost: the second, asked after hedgeDelay, answers.
	got, took := run(func(ctx context.Context, protocol string, s netip.Addr, _ *dns.Msg) *dns.Msg {
		if s == a {
			<-ctx.Done()
			return nil
		}
		return from(protocol, s)
	})
	if got != "udp.192.0.2.2." || took > 2*hedgeDelay {
		t.Fatalf("lost UDP answer: got %q after %v", got, took)
	}

	// A truncated answer moves to TCP at once.
	got, took = run(func(_ context.Context, protocol string, s netip.Addr, _ *dns.Msg) *dns.Msg {
		m := from(protocol, s)
		m.Truncated = protocol == "udp"
		return m
	})
	if got != "tcp.192.0.2.1." || took > hedgeDelay/2 {
		t.Fatalf("truncated answer: got %q after %v", got, took)
	}

	// A truncated answer goes to TCP with the server that sent it, not the first one.
	got, _ = run(func(ctx context.Context, protocol string, s netip.Addr, _ *dns.Msg) *dns.Msg {
		if s == a {
			<-ctx.Done()
			return nil
		}
		m := from(protocol, s)
		m.Truncated = protocol == "udp"
		return m
	})
	if got != "tcp.192.0.2.2." {
		t.Fatalf("truncated answer from the second server: got %q", got)
	}

	// A SERVFAIL waits for the other server; when every server fails, the SERVFAIL is the answer.
	got, _ = run(func(_ context.Context, protocol string, s netip.Addr, _ *dns.Msg) *dns.Msg {
		m := from(protocol, s)
		if s == a {
			m.Rcode = dns.RcodeServerFailure
		}
		return m
	})
	if got != "udp.192.0.2.2." {
		t.Fatalf("SERVFAIL from the first server: got %q", got)
	}
	got, _ = run(func(_ context.Context, protocol string, s netip.Addr, _ *dns.Msg) *dns.Msg {
		m := from(protocol, s)
		m.Rcode = dns.RcodeServerFailure
		return m
	})
	if got == "" {
		t.Fatal("SERVFAIL everywhere: want the SERVFAIL, got nothing")
	}

	// Nothing answers: nil once every query has failed, well before the deadline.
	got, took = run(func(context.Context, string, netip.Addr, *dns.Msg) *dns.Msg { return nil })
	if got != "" || took > 2*hedgeDelay {
		t.Fatalf("no answers: got %q after %v", got, took)
	}

	// A resolver that never answers ends at the deadline.
	got, took = run(func(ctx context.Context, _ string, _ netip.Addr, _ *dns.Msg) *dns.Msg {
		<-ctx.Done()
		return nil
	})
	if got != "" || took < 3*time.Second {
		t.Fatalf("silent resolvers: got %q after %v", got, took)
	}
}

func TestPathDead(t *testing.T) {
	probes := 0
	lost := func() bool { probes++; return false }
	if pathDead(false, lost) || probes != 0 {
		t.Fatal("a tunnel that is not stalled is not probed")
	}
	if !pathDead(true, lost) || probes != 2 {
		t.Fatal("two lost probes in a row are a dead path")
	}
	answered := 0
	second := func() bool { answered++; return answered == 2 }
	if pathDead(true, second) {
		t.Fatal("one answered probe is a live path")
	}
}

func TestStalled(t *testing.T) {
	for _, c := range []struct {
		quiet      time.Duration
		unanswered int64
		received   bool
		want       bool
	}{
		{time.Second, 4000, true, false},           // receiving
		{10 * time.Second, 32, true, false},        // one keepalive, no answer: idle
		{80 * time.Second, 96, true, false},        // keepalives only: idle
		{10 * time.Second, 300, true, true},        // queries going out, nothing back
		{10 * time.Second, 300, false, false},      // never received: the handshake clock decides
		{5 * time.Minute, 32*13 + 200, true, true}, // more than keepalives over a long quiet
	} {
		if got := stalledAt(c.quiet, c.unanswered, c.received); got != c.want {
			t.Errorf("stalledAt(%v, %d, %v) = %v", c.quiet, c.unanswered, c.received, got)
		}
	}
}

func TestCfTeam(t *testing.T) {
	for in, want := range map[string]string{
		"":                                   "",
		"acme":                               "acme",
		"acme.cloudflareaccess.com":          "acme",
		"https://acme.cloudflareaccess.com/": "acme",
		" https://acme.cloudflareaccess.com/warp ": "acme",
	} {
		if got := cfTeam(in); got != want {
			t.Errorf("cfTeam(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestTeamToken(t *testing.T) {
	dir := t.TempDir()
	key := filepath.Join(dir, "overlay.key")
	c := &cloudflareOverlay{o: options{keyFile: key}}
	for in, want := range map[string]string{
		"eyJhbGciOi.payload.sig\n": "eyJhbGciOi.payload.sig",
		"com.cloudflare.warp://acme.cloudflareaccess.com/auth?token=eyJ.a.b":                     "eyJ.a.b",
		"com.cloudflare.warp://acme.cloudflareaccess.com/auth?token=eyJ.a%2Bb.c&x=1":             "eyJ.a+b.c",
		`<meta http-equiv="refresh" content="0;url=com.cloudflare.warp://x/auth?token=eyJ.q.r">`: "eyJ.q.r",
	} {
		if err := os.WriteFile(key, []byte(in), 0o600); err != nil {
			t.Fatal(err)
		}
		if got := c.teamToken(); got != want {
			t.Errorf("teamToken(%q) = %q, want %q", in, got, want)
		}
	}
}

// A registration reply in the shape the client API returns (values made up).
const sampleReply = `{
  "id": "t-123", "token": "tok", "account": {"account_type": "team", "managed": "true"},
  "config": {
    "client_id": "` + "AQID" + `",
    "peers": [{"public_key": "bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=",
      "endpoint": {"v4": "162.159.193.5:0", "v6": "[2606:4700:100::a29f:c105]:0", "host": "engage.cloudflareclient.com:2408"}}],
    "interface": {"addresses": {"v4": "172.16.0.2", "v6": "2606:4700:110:8a36::1"}}
  }
}`

func TestWGConfigFromReply(t *testing.T) {
	var r cfRegistration
	if err := json.Unmarshal([]byte(sampleReply), &r); err != nil {
		t.Fatal(err)
	}
	r.PrivateKey = base64.StdEncoding.EncodeToString(make([]byte, 32))
	cfg, reserved, err := r.wgConfig()
	if err != nil {
		t.Fatal(err)
	}
	if reserved != [3]byte{1, 2, 3} {
		t.Errorf("reserved = %v", reserved)
	}
	if len(cfg.addresses) != 2 || cfg.addresses[0].String() != "172.16.0.2" {
		t.Errorf("addresses = %v", cfg.addresses)
	}
	if cfg.peers[0].endpoint != "162.159.193.5:2408" {
		t.Errorf("endpoint = %q", cfg.peers[0].endpoint)
	}
	if len(cfg.peers[0].allowed) != 2 {
		t.Errorf("allowed = %v", cfg.peers[0].allowed)
	}
	if _, err := b64hex(cfg.peers[0].publicKey); err != nil {
		t.Errorf("public key: %v", err)
	}
}

type fakeBind struct {
	conn.Bind
	sent [][]byte
	in   [][]byte
}

func (f *fakeBind) Open(uint16) ([]conn.ReceiveFunc, uint16, error) {
	return []conn.ReceiveFunc{func(p [][]byte, sizes []int, _ []conn.Endpoint) (int, error) {
		for i, b := range f.in {
			sizes[i] = copy(p[i], b)
		}
		return len(f.in), nil
	}}, 1, nil
}

func (f *fakeBind) Send(bufs [][]byte, _ conn.Endpoint) error {
	for _, b := range bufs {
		f.sent = append(f.sent, append([]byte(nil), b...))
	}
	return nil
}

func TestReservedBind(t *testing.T) {
	fb := &fakeBind{in: [][]byte{{4, 9, 9, 9, 0xaa}}}
	b := &cfBind{Bind: fb, r: [3]byte{1, 2, 3}}
	if err := b.Send([][]byte{{1, 0, 0, 0, 0xbb}}, nil); err != nil {
		t.Fatal(err)
	}
	if got := fb.sent[0][:4]; got[1] != 1 || got[2] != 2 || got[3] != 3 || got[0] != 1 {
		t.Errorf("sent header = %v", got)
	}
	fns, _, _ := b.Open(0)
	p := [][]byte{make([]byte, 16)}
	sizes := []int{0}
	n, _ := fns[0](p, sizes, make([]conn.Endpoint, 1))
	if n != 1 || p[0][0] != 4 || p[0][1] != 0 || p[0][2] != 0 || p[0][3] != 0 || p[0][4] != 0xaa {
		t.Errorf("received = %v", p[0][:5])
	}
	if reservedBind([3]byte{}) == nil {
		t.Error("nil default bind")
	}
}

func TestApplyLicense(t *testing.T) {
	var gotAuth, gotBody, gotMethod string
	refuse := false
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/reg/dev1/account" {
			t.Errorf("path %s", r.URL.Path)
		}
		gotMethod, gotAuth = r.Method, r.Header.Get("Authorization")
		b, _ := io.ReadAll(r.Body)
		gotBody = string(b)
		if refuse {
			http.Error(w, `{"success":false}`, http.StatusBadRequest)
			return
		}
		_, _ = w.Write([]byte(`{"account_type":"limited","warp_plus":true}`))
	}))
	defer srv.Close()
	old := cfAPI
	cfAPI = srv.URL
	defer func() { cfAPI = old }()

	dir := t.TempDir()
	key := filepath.Join(dir, "overlay.key")
	_ = os.WriteFile(key, []byte("ab12-cd34-ef56\n"), 0o600)
	c := &cloudflareOverlay{o: options{keyFile: key, stateDir: dir}}
	r := &cfRegistration{ID: "dev1", Token: "tok"}
	r.Account.AccountType = "free"
	c.applyLicense(context.Background(), r)
	if gotMethod != "PUT" || gotAuth != "Bearer tok" || gotBody != `{"license":"ab12-cd34-ef56"}` {
		t.Errorf("request: %s %q %s", gotMethod, gotAuth, gotBody)
	}
	if !c.plus || r.License != "ab12-cd34-ef56" || c.Status().Name != "" && c.keyNote != "" {
		t.Errorf("plus=%v license=%q note=%q", c.plus, r.License, c.keyNote)
	}
	if b, _ := os.ReadFile(c.regFile()); !strings.Contains(string(b), `"deskvm_license": "ab12-cd34-ef56"`) {
		t.Errorf("not saved: %s", b)
	}
	// The same key is not sent again.
	gotMethod = ""
	c.applyLicense(context.Background(), r)
	if gotMethod != "" {
		t.Error("key sent twice")
	}
	// A refused key leaves free WARP running with a note.
	refuse = true
	_ = os.WriteFile(key, []byte("bad-key"), 0o600)
	c2 := &cloudflareOverlay{o: options{keyFile: key, stateDir: dir}}
	r2 := &cfRegistration{ID: "dev1", Token: "tok"}
	r2.Account.AccountType = "free"
	c2.applyLicense(context.Background(), r2)
	if c2.plus || c2.keyNote == "" || r2.License != "" {
		t.Errorf("refused: plus=%v note=%q license=%q", c2.plus, c2.keyNote, r2.License)
	}
}

func TestFitMTU(t *testing.T) {
	for in, want := range map[int]int{1500: 1420, 1300: 1220, 1280: 1200, 600: 576} {
		if got := fitMTU(in); got != want {
			t.Errorf("fitMTU(%d) = %d, want %d", in, got, want)
		}
	}
	// The route to a local address exists on any Mac; its interface carries full packets.
	if mtu, via, ok := routeMTU("127.0.0.1:9"); !ok || via == "" || mtu < 576 {
		t.Errorf("routeMTU(loopback) = %d, %q, %v", mtu, via, ok)
	}
}
