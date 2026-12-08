package main

import (
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"golang.zx2c4.com/wireguard/conn"
)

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
