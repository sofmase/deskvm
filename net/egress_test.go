package main

import (
	"bytes"
	"net/netip"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

func limitedPolicy(t *testing.T, text string) *egressPolicy {
	t.Helper()
	path := filepath.Join(t.TempDir(), "egress")
	if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
		t.Fatal(err)
	}
	p := newEgressPolicy(path)
	if err := p.load(); err != nil {
		t.Fatal(err)
	}
	return p
}

func TestEgressOpenChecksNothing(t *testing.T) {
	p := newEgressPolicy(filepath.Join(t.TempDir(), "missing"))
	if err := p.load(); err != nil {
		t.Fatal(err)
	}
	if !p.Name("anything.example.") || !p.Addr(netip.MustParseAddr("1.2.3.4"), 443, "tcp") || !p.Addr(netip.MustParseAddr("127.0.0.1"), 22, "tcp") {
		t.Fatal("open policy refused something")
	}
	if len(p.All()) != 0 {
		t.Fatal("open policy recorded a refusal")
	}
}

func TestEgressNames(t *testing.T) {
	p := limitedPolicy(t, "# test\nmode limited\nallow github.com\nallow *.githubusercontent.com\nallow 10.1.0.0/16\nallow 192.0.2.7\n")
	cases := map[string]bool{
		"github.com.":                     true,
		"GitHub.com":                      true,
		"api.github.com.":                 false, // exact only
		"raw.githubusercontent.com.":      true,
		"githubusercontent.com.":          false, // the wildcard is below the name
		"evilgithubusercontent.com.":      false,
		"example.org.":                    false,
		"1.0.0.127.in-addr.arpa.":         false,
		"printer.local.":                  false,
		"host.deskvm.internal.":           false,
		"objects.githubusercontent.com..": false,
	}
	for name, want := range cases {
		if got := p.Name(name); got != want {
			t.Errorf("Name(%q) = %v, want %v", name, got, want)
		}
	}
	var targets []string
	for _, b := range p.All() {
		targets = append(targets, b.Target)
	}
	got := strings.Join(targets, ",")
	// Quiet names (reverse lookups, .local) are refused without a record.
	if strings.Contains(got, "arpa") || strings.Contains(got, "printer.local") {
		t.Fatalf("quiet names recorded: %s", got)
	}
	if !strings.Contains(got, "example.org") || !strings.Contains(got, "api.github.com") {
		t.Fatalf("refusals not recorded: %s", got)
	}
}

func TestEgressAddresses(t *testing.T) {
	p := limitedPolicy(t, "mode limited\nallow github.com\nallow 10.1.0.0/16\nallow 192.0.2.7\n")
	now := time.Unix(1_000_000, 0)
	p.now = func() time.Time { return now }
	gh := netip.MustParseAddr("140.82.112.3")
	if p.Addr(gh, 443, "tcp") {
		t.Fatal("an address no allowed name resolved to was allowed")
	}
	p.Learn("github.com.", []netip.Addr{gh}, 30)
	p.Learn("example.org.", []netip.Addr{netip.MustParseAddr("93.184.215.14")}, 30)
	if !p.Addr(gh, 443, "tcp") {
		t.Fatal("an address github.com resolved to was refused")
	}
	if p.Addr(netip.MustParseAddr("93.184.215.14"), 443, "tcp") {
		t.Fatal("a refused name's address was learned")
	}
	if !p.Addr(netip.MustParseAddr("10.1.200.9"), 22, "tcp") || !p.Addr(netip.MustParseAddr("192.0.2.7"), 53, "udp") {
		t.Fatal("an allowed network was refused")
	}
	if !p.Addr(netip.MustParseAddr("::ffff:10.1.0.1"), 80, "tcp") {
		t.Fatal("an IPv4-mapped address in an allowed network was refused")
	}
	// The Mac (NAT to loopback) needs host.deskvm.internal.
	if p.Addr(netip.MustParseAddr("127.0.0.1"), 8080, "tcp") {
		t.Fatal("the Mac was reachable without host.deskvm.internal")
	}
	// Learned addresses expire: TTL (at least 60 s) plus the grace.
	now = now.Add(60*time.Second + egressGrace + time.Second)
	if p.Addr(gh, 443, "tcp") {
		t.Fatal("an expired answer still allowed its address")
	}
	var refused []string
	for _, b := range p.All() {
		refused = append(refused, b.Kind+":"+b.Target+":"+b.Name)
	}
	got := strings.Join(refused, ",")
	if !strings.Contains(got, "address:140.82.112.3:github.com") || !strings.Contains(got, "name:host.deskvm.internal:") {
		t.Fatalf("refusals: %s", got)
	}
}

func TestEgressReloadAllowsAndClears(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "egress")
	os.WriteFile(path, []byte("mode limited\n"), 0o600)
	p := newEgressPolicy(path)
	if err := p.load(); err != nil {
		t.Fatal(err)
	}
	if p.Name("api.example.com.") {
		t.Fatal("allowed before the owner allowed it")
	}
	if len(p.All()) != 1 {
		t.Fatalf("refusals = %d, want 1", len(p.All()))
	}
	os.WriteFile(path, []byte("mode limited\nallow api.example.com\n"), 0o600)
	if err := p.load(); err != nil {
		t.Fatal(err)
	}
	if !p.Name("api.example.com.") {
		t.Fatal("still refused after reload")
	}
	if len(p.All()) != 0 {
		t.Fatal("the allowed refusal was not cleared")
	}
	// A malformed file keeps the policy in force.
	os.WriteFile(path, []byte("mode limited\nallow exa mple\n"), 0o600)
	if err := p.load(); err == nil {
		t.Fatal("malformed policy accepted")
	}
	if !p.Limited() || !p.Name("api.example.com.") {
		t.Fatal("a malformed file changed the policy")
	}
	for _, bad := range []string{"mode closed\n", "deny x.com\n", "allow *.\n", "allow -\x00\n"} {
		if _, _, _, _, err := parseEgress(strings.NewReader(bad)); err == nil {
			t.Errorf("accepted %q", bad)
		}
	}
}

func TestEgressSinceWaitsForARefusal(t *testing.T) {
	p := limitedPolicy(t, "mode limited\n")
	p.Name("first.example.")
	_, seq, _ := p.Since(0, 0)
	done := make(chan []egressBlock, 1)
	go func() {
		b, _, _ := p.Since(seq, 5*time.Second)
		done <- b
	}()
	time.Sleep(50 * time.Millisecond)
	p.Name("first.example.") // a repeat counts and comes with the next answer
	p.Name("second.example.")
	select {
	case b := <-done:
		if len(b) != 2 || b[0].Target != "first.example" || b[0].Count != 2 || b[1].Target != "second.example" {
			t.Fatalf("woke with %+v", b)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("Since did not wake on a new refusal")
	}
	all := p.All()
	if all[0].Target != "first.example" || all[0].Count != 2 {
		t.Fatalf("repeat not counted: %+v", all[0])
	}
	var buf bytes.Buffer
	writeEgressText(&buf, true, seq, all)
	if !strings.HasPrefix(buf.String(), "mode=limited\nseq=1\nblock\t2\tname\tfirst.example\t0\tdns\t\t2\t") {
		t.Fatalf("text format:\n%s", buf.String())
	}
}

func TestEgressBlockListIsBounded(t *testing.T) {
	p := limitedPolicy(t, "mode limited\n")
	base := time.Unix(1_000_000, 0)
	i := 0
	p.now = func() time.Time { i++; return base.Add(time.Duration(i) * time.Second) }
	for n := 0; n < egressMaxBlocks+20; n++ {
		p.Name("host" + strings.Repeat("x", n%5) + string(rune('a'+n%26)) + "-" + strconv.Itoa(n) + ".example.")
	}
	if got := len(p.All()); got != egressMaxBlocks {
		t.Fatalf("kept %d refusals, want %d", got, egressMaxBlocks)
	}
}

func TestEgressMacAndSharedAddresses(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "egress")
	write := func(text string) {
		if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	write("mode limited\nallow *.internal\nallow 192.168.0.0/16\nallow a.example\nallow b.example\n")
	p := newEgressPolicy(path)
	p.macAddrs = func() ([]netip.Addr, error) { return []netip.Addr{netip.MustParseAddr("192.168.1.5")}, nil }
	if err := p.load(); err != nil {
		t.Fatal(err)
	}
	// No wildcard covers the Mac's name, and the Mac's own LAN address is the Mac.
	if p.Name("host.deskvm.internal.") || !p.Name("other.internal.") {
		t.Fatal("*.internal must not cover host.deskvm.internal")
	}
	if p.Addr(netip.MustParseAddr("127.0.0.1"), 22, "tcp") || p.Addr(netip.MustParseAddr("192.168.1.5"), 22, "tcp") {
		t.Fatal("the Mac was reachable without an exact host.deskvm.internal")
	}
	if !p.Addr(netip.MustParseAddr("192.168.1.6"), 22, "tcp") {
		t.Fatal("another address in an allowed network was refused")
	}
	// Two allowed names share one CDN address: dropping one keeps the other working.
	cdn := netip.MustParseAddr("151.101.1.1")
	p.Learn("a.example.", []netip.Addr{cdn}, 300)
	p.Learn("b.example.", []netip.Addr{cdn}, 300)
	write("mode limited\nallow b.example\nallow host.deskvm.internal\n")
	if err := p.load(); err != nil {
		t.Fatal(err)
	}
	if !p.Addr(cdn, 443, "tcp") {
		t.Fatal("revoking a.example refused b.example's shared address")
	}
	if !p.Addr(netip.MustParseAddr("192.168.1.5"), 22, "tcp") || !p.Addr(netip.MustParseAddr("127.0.0.1"), 22, "tcp") {
		t.Fatal("the exact host.deskvm.internal entry did not allow the Mac")
	}
}

// The same table is in src/integrations.rs (valid_destination): DeskVM must never save an
// entry deskvm-net rejects, or every later reload fails.
func TestEgressEntriesMatchDeskVM(t *testing.T) {
	for entry, ok := range map[string]bool{
		"10.0.0.0/8": true, "10.0.0.0/08": false, "10.0.0.0/+8": false, "10.0.0.0/024": false,
		"10.0.0.0/33": false, "::1/128": true, "2001:db8::/32": true, "192.0.2.7": true,
		"*.example.com": true, "api.example.com": true, "_srv._tcp.example.com": true,
	} {
		_, _, _, _, err := parseEgress(strings.NewReader("mode limited\nallow " + entry + "\n"))
		if (err == nil) != ok {
			t.Errorf("%q: parse error %v, want ok=%v", entry, err, ok)
		}
	}
}

func TestEgressMacCheckFailsClosedAndMappedNetworks(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "egress")
	if err := os.WriteFile(path, []byte("mode limited\nallow 10.0.0.0/8\nallow ::ffff:192.0.2.0/120\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	p := newEgressPolicy(path)
	macs := []netip.Addr{}
	var macErr error
	p.macAddrs = func() ([]netip.Addr, error) { return macs, macErr }
	if err := p.load(); err != nil {
		t.Fatal(err)
	}
	// An IPv4-mapped network allows the IPv4 addresses it maps.
	if !p.Addr(netip.MustParseAddr("192.0.2.7"), 443, "tcp") || p.Addr(netip.MustParseAddr("192.0.3.7"), 443, "tcp") {
		t.Fatal("::ffff:192.0.2.0/120 must allow 192.0.2.0/24 and nothing else")
	}
	if !p.Addr(netip.MustParseAddr("10.1.2.3"), 443, "tcp") {
		t.Fatal("an allowed network")
	}
	// The Mac joins a network inside an allowed one: its new address is the Mac at once.
	macs = []netip.Addr{netip.MustParseAddr("10.1.2.3")}
	if p.Addr(netip.MustParseAddr("10.1.2.3"), 443, "tcp") {
		t.Fatal("the Mac's new address needs host.deskvm.internal")
	}
	// Unreadable Mac addresses: nothing but loopback can be told apart from the Mac, so nothing
	// else is reachable, even with the Mac's entry.
	macs, macErr = nil, os.ErrPermission
	if p.Addr(netip.MustParseAddr("10.9.9.9"), 443, "tcp") {
		t.Fatal("the Mac check must fail closed")
	}
	if err := os.WriteFile(path, []byte("mode limited\nallow 10.0.0.0/8\nallow host.deskvm.internal\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := p.load(); err != nil {
		t.Fatal(err)
	}
	if p.Addr(netip.MustParseAddr("8.8.8.8"), 443, "tcp") || p.Addr(netip.MustParseAddr("10.9.9.9"), 443, "tcp") {
		t.Fatal("the Mac's entry must not open other addresses when the Mac's cannot be read")
	}
	if !p.Addr(netip.MustParseAddr("127.0.0.1"), 22, "tcp") {
		t.Fatal("the Mac's loopback with its entry")
	}
}

func TestEgressRepeatedRefusalReachesTheApp(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "egress")
	if err := os.WriteFile(path, []byte("mode limited\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	p := newEgressPolicy(path)
	p.macAddrs = func() ([]netip.Addr, error) { return nil, nil }
	now := time.Unix(1000, 0)
	p.now = func() time.Time { return now }
	if err := p.load(); err != nil {
		t.Fatal(err)
	}
	p.Name("blocked.example.")
	_, seq, _ := p.Since(0, 0)
	wake := p.wake
	p.Name("blocked.example.") // within a second: no wake-up, but the next poll gets it
	if p.wake != wake {
		t.Fatal("a repeat within a second must not wake the reader")
	}
	got, seq, _ := p.Since(seq, 10*time.Millisecond)
	if len(got) != 1 || got[0].Count != 2 {
		t.Fatalf("a repeat must reach the reader's next poll with its count: %+v", got)
	}
	now = now.Add(2 * time.Second)
	p.Name("blocked.example.")
	if p.wake == wake {
		t.Fatal("a later repeat wakes the reader")
	}
	if got, _, _ := p.Since(seq, 0); len(got) != 1 || got[0].Count != 3 {
		t.Fatalf("a later repeat must reach the app with its count: %+v", got)
	}
}
