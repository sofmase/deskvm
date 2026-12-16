package main

// Limited egress. With "mode limited" the VM reaches only the names and networks its policy
// allows. A name outside the policy gets NXDOMAIN at once (with an Extended DNS Error saying
// why), and a connection to an address no allowed name resolved to is refused. Each refusal is
// recorded, so DeskVM can show it to the owner, who can allow it; the policy file is then
// rewritten and reloaded, and the next attempt works. Nothing is held open while waiting.
//
// The policy file (-egress) has one directive per line:
//
//	mode limited          (or open, the default, which checks and records nothing)
//	allow github.com      (exactly this name)
//	allow *.github.com    (any name under it, not the name itself)
//	allow 140.82.112.0/20 (an address or network)
//	allow host.deskvm.internal (the Mac, which the guest reaches as its gateway's .254)

import (
	"bufio"
	"fmt"
	"io"
	"net"
	"net/netip"
	"os"
	"sort"
	"strings"
	"sync"
	"time"
)

const (
	// An allowed name's addresses stay usable this long after its answer's TTL, so a
	// connection opened from a cached answer is not refused.
	egressGrace = 10 * time.Minute
	// At most this many refusals are kept; the oldest go first.
	egressMaxBlocks = 256
	// The Mac, as the guest sees it.
	egressHostName = "host.deskvm.internal"
)

type egressBlock struct {
	Seq    uint64
	Kind   string // name or address
	Target string // the name, or the address
	Port   int
	Proto  string // dns, tcp, udp, icmp
	Name   string // for an address: the name it was last resolved from, if any
	Count  int
	First  time.Time
	Last   time.Time
	woke   time.Time // when it last woke a waiting reader
}

// learnedAddr holds the allowed names an address was resolved from (CDNs share addresses),
// each with when its answer expires, and the most recent one for refusal notes.
type learnedAddr struct {
	names map[string]time.Time
	last  string
}

// learnedNames bounds the names kept per address.
const learnedNames = 16

type egressPolicy struct {
	mu      sync.Mutex
	path    string
	limited bool
	exact   map[string]bool
	suffix  []string // ".github.com"
	nets    []netip.Prefix
	learned map[netip.Addr]learnedAddr
	blocks  map[string]*egressBlock
	seq     uint64
	wake    chan struct{} // closed and replaced when a new refusal is recorded
	now     func() time.Time
	// macAddrs lists the Mac's own addresses (LAN, VPN), read at each limited-mode check so a
	// newly joined network counts at once. A guest reaching one of them reaches the Mac's
	// services like loopback does, so it needs the same exact allow entry.
	macAddrs func() ([]netip.Addr, error)
}

func newEgressPolicy(path string) *egressPolicy {
	p := &egressPolicy{
		path:    path,
		exact:   map[string]bool{},
		learned: map[netip.Addr]learnedAddr{},
		blocks:  map[string]*egressBlock{},
		wake:    make(chan struct{}),
		now:     time.Now,
	}
	p.macAddrs = interfaceAddrs
	return p
}

// interfaceAddrs returns the Mac's interface addresses.
func interfaceAddrs() ([]netip.Addr, error) {
	addrs, err := net.InterfaceAddrs()
	if err != nil {
		return nil, err
	}
	var out []netip.Addr
	for _, a := range addrs {
		if ipn, ok := a.(*net.IPNet); ok {
			if ip, ok := netip.AddrFromSlice(ipn.IP); ok {
				out = append(out, ip.Unmap())
			}
		}
	}
	return out, nil
}

// macAllowedLocked: the Mac is reached only through an exact host.deskvm.internal entry; no
// wildcard ("*.internal") covers it.
func (p *egressPolicy) macAllowedLocked() bool {
	return !p.limited || p.exact[egressHostName]
}

// isMac answers whether addr is the Mac.
func isMac(addr netip.Addr, macs []netip.Addr) bool {
	if addr.IsLoopback() {
		return true
	}
	for _, a := range macs {
		if a == addr {
			return true
		}
	}
	return false
}

// load reads the policy file. A missing file means open. A malformed file leaves the
// previous policy in force and returns the error.
func (p *egressPolicy) load() error {
	if p.path == "" {
		return nil
	}
	f, err := os.Open(p.path)
	if os.IsNotExist(err) {
		p.apply(false, nil, nil, nil)
		return nil
	}
	if err != nil {
		return err
	}
	defer f.Close()
	limited, exact, suffix, nets, err := parseEgress(f)
	if err != nil {
		return err
	}
	p.apply(limited, exact, suffix, nets)
	return nil
}

func parseEgress(r io.Reader) (limited bool, exact map[string]bool, suffix []string, nets []netip.Prefix, err error) {
	exact = map[string]bool{}
	sc := bufio.NewScanner(r)
	line := 0
	for sc.Scan() {
		line++
		text := strings.TrimSpace(sc.Text())
		if text == "" || strings.HasPrefix(text, "#") {
			continue
		}
		key, value, _ := strings.Cut(text, " ")
		value = strings.TrimSpace(value)
		switch key {
		case "mode":
			switch value {
			case "open":
				limited = false
			case "limited":
				limited = true
			default:
				return false, nil, nil, nil, fmt.Errorf("line %d: mode is open or limited, not %q", line, value)
			}
		case "allow":
			if pfx, err := netip.ParsePrefix(value); err == nil {
				// Connections are matched unmapped, so an IPv4-mapped network is its IPv4 one.
				if a := pfx.Addr(); a.Is4In6() && pfx.Bits() >= 96 {
					pfx = netip.PrefixFrom(a.Unmap(), pfx.Bits()-96)
				}
				nets = append(nets, pfx.Masked())
				continue
			}
			if addr, err := netip.ParseAddr(value); err == nil {
				nets = append(nets, netip.PrefixFrom(addr.Unmap(), addr.Unmap().BitLen()))
				continue
			}
			name := normName(value)
			if rest, ok := strings.CutPrefix(name, "*."); ok {
				if !validEgressName(rest) {
					return false, nil, nil, nil, fmt.Errorf("line %d: %q is not a name", line, value)
				}
				suffix = append(suffix, "."+rest)
				continue
			}
			if !validEgressName(name) {
				return false, nil, nil, nil, fmt.Errorf("line %d: %q is not a name, address or network", line, value)
			}
			exact[name] = true
		default:
			return false, nil, nil, nil, fmt.Errorf("line %d: unknown directive %q", line, key)
		}
	}
	return limited, exact, suffix, nets, sc.Err()
}

func validEgressName(name string) bool {
	if name == "" || len(name) > 253 || strings.HasPrefix(name, ".") || strings.HasSuffix(name, ".") {
		return false
	}
	for _, label := range strings.Split(name, ".") {
		if label == "" || len(label) > 63 {
			return false
		}
		for _, c := range label {
			if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-' || c == '_') {
				return false
			}
		}
	}
	return true
}

func (p *egressPolicy) apply(limited bool, exact map[string]bool, suffix []string, nets []netip.Prefix) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.limited = limited
	p.exact = exact
	if p.exact == nil {
		p.exact = map[string]bool{}
	}
	p.suffix = suffix
	p.nets = nets
	// Forget refusals that the new policy allows, so the list shows only what is still refused.
	for key, b := range p.blocks {
		if !limited || b.Kind == "name" && p.nameAllowedLocked(b.Target) || b.Kind == "address" && p.netAllowedLocked(b.Target) {
			delete(p.blocks, key)
		}
	}
}

func (p *egressPolicy) Limited() bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.limited
}

func (p *egressPolicy) nameAllowedLocked(name string) bool {
	if !p.limited {
		return true
	}
	if p.exact[name] {
		return true
	}
	if name == egressHostName {
		return false
	}
	for _, s := range p.suffix {
		if strings.HasSuffix(name, s) {
			return true
		}
	}
	return false
}

func (p *egressPolicy) netAllowedLocked(addr string) bool {
	a, err := netip.ParseAddr(addr)
	if err != nil {
		return false
	}
	for _, n := range p.nets {
		if n.Contains(a.Unmap()) {
			return true
		}
	}
	return false
}

// quiet names are refused without being recorded: reverse lookups and local-only names a
// desktop asks for all the time, which nobody would allow.
func quietName(name string) bool {
	return strings.HasSuffix(name, ".arpa") || strings.HasSuffix(name, ".local") || name == "localhost" || !strings.Contains(name, ".")
}

// Name answers whether a DNS name may be resolved, and records a refusal.
func (p *egressPolicy) Name(name string) bool {
	name = normName(name)
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.nameAllowedLocked(name) {
		return true
	}
	if !quietName(name) {
		p.recordLocked("name", name, 0, "dns", "")
	}
	return false
}

// Learn remembers the addresses an allowed name resolved to.
func (p *egressPolicy) Learn(name string, addrs []netip.Addr, ttl uint32) {
	name = normName(name)
	p.mu.Lock()
	defer p.mu.Unlock()
	if !p.limited || !p.nameAllowedLocked(name) {
		return
	}
	until := p.now().Add(time.Duration(max(ttl, 60))*time.Second + egressGrace)
	now := p.now()
	for _, a := range addrs {
		a = a.Unmap()
		l, ok := p.learned[a]
		if !ok {
			l = learnedAddr{names: map[string]time.Time{}}
		}
		l.names[name] = until
		l.last = name
		if len(l.names) > learnedNames {
			for n, u := range l.names {
				if now.After(u) {
					delete(l.names, n)
				}
			}
		}
		for n := range l.names {
			if len(l.names) <= learnedNames {
				break
			}
			if n != name {
				delete(l.names, n)
			}
		}
		p.learned[a] = l
	}
	if len(p.learned) > 65536 {
		for a, l := range p.learned {
			for n, u := range l.names {
				if now.After(u) {
					delete(l.names, n)
				}
			}
			if len(l.names) == 0 {
				delete(p.learned, a)
			}
		}
	}
}

// Addr answers whether the guest may open a connection to addr, and records a refusal.
// addr is after NAT: the Mac appears as a loopback address.
func (p *egressPolicy) Addr(addr netip.Addr, port int, proto string) bool {
	addr = addr.Unmap()
	p.mu.Lock()
	limited := p.limited
	p.mu.Unlock()
	if !limited {
		return true
	}
	var macs []netip.Addr
	var macErr error
	if p.macAddrs != nil {
		macs, macErr = p.macAddrs()
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if !p.limited {
		return true
	}
	// The Mac's addresses could not be read: no address can be told apart from the Mac's, so
	// only the Mac's loopback entry (if allowed) works until they can.
	if macErr != nil && !addr.IsLoopback() {
		p.recordLocked("address", addr.String(), port, proto, "")
		return false
	}
	if isMac(addr, macs) {
		if p.macAllowedLocked() {
			return true
		}
		p.recordLocked("name", egressHostName, port, proto, "")
		return false
	}
	for _, n := range p.nets {
		if n.Contains(addr) {
			return true
		}
	}
	l := p.learned[addr]
	now := p.now()
	for n, until := range l.names {
		if !now.After(until) && p.nameAllowedLocked(n) {
			return true
		}
	}
	p.recordLocked("address", addr.String(), port, proto, l.last)
	return false
}

func (p *egressPolicy) recordLocked(kind, target string, port int, proto, name string) {
	key := kind + " " + target
	if kind == "address" {
		key = fmt.Sprintf("%s %s %d %s", kind, target, port, proto)
	}
	now := p.now()
	if b, ok := p.blocks[key]; ok {
		b.Count++
		b.Last = now
		if name != "" {
			b.Name = name
		}
		// A repeat reaches the app again with its new count: at once at most once a second,
		// otherwise with the reader's next poll.
		p.seq++
		b.Seq = p.seq
		if now.Sub(b.woke) >= time.Second {
			b.woke = now
			close(p.wake)
			p.wake = make(chan struct{})
		}
		return
	}
	if len(p.blocks) >= egressMaxBlocks {
		var oldest string
		for k, b := range p.blocks {
			if oldest == "" || b.Last.Before(p.blocks[oldest].Last) {
				oldest = k
			}
		}
		delete(p.blocks, oldest)
	}
	p.seq++
	p.blocks[key] = &egressBlock{Seq: p.seq, Kind: kind, Target: target, Port: port, Proto: proto, Name: name, Count: 1, First: now, Last: now, woke: now}
	close(p.wake)
	p.wake = make(chan struct{})
}

// Since returns the refusals first recorded after seq, oldest first, and the latest seq. With
// wait > 0 it waits that long for one when there is none yet.
func (p *egressPolicy) Since(seq uint64, wait time.Duration) ([]egressBlock, uint64, bool) {
	deadline := time.After(wait)
	for {
		p.mu.Lock()
		var out []egressBlock
		for _, b := range p.blocks {
			if b.Seq > seq {
				out = append(out, *b)
			}
		}
		latest, limited, wake := p.seq, p.limited, p.wake
		p.mu.Unlock()
		if len(out) > 0 || wait <= 0 {
			sort.Slice(out, func(i, j int) bool { return out[i].Seq < out[j].Seq })
			return out, latest, limited
		}
		select {
		case <-wake:
		case <-deadline:
			wait = 0 // one last look, then return
		}
	}
}

// All returns every refusal still recorded, oldest first.
func (p *egressPolicy) All() []egressBlock {
	out, _, _ := p.Since(0, 0)
	return out
}

func oneLine(s string) string {
	return strings.NewReplacer("\t", " ", "\n", " ", "\r", " ").Replace(s)
}

// writeEgressText writes the state as lines DeskVM parses without JSON:
//
//	mode=limited
//	seq=12
//	block<TAB>seq<TAB>kind<TAB>target<TAB>port<TAB>proto<TAB>name<TAB>count<TAB>first<TAB>last
func writeEgressText(w io.Writer, limited bool, latest uint64, blocks []egressBlock) {
	mode := "open"
	if limited {
		mode = "limited"
	}
	fmt.Fprintf(w, "mode=%s\nseq=%d\n", mode, latest)
	for _, b := range blocks {
		fmt.Fprintf(w, "block\t%d\t%s\t%s\t%d\t%s\t%s\t%d\t%d\t%d\n", b.Seq, b.Kind, oneLine(b.Target), b.Port, b.Proto, oneLine(b.Name), b.Count, b.First.Unix(), b.Last.Unix())
	}
}
