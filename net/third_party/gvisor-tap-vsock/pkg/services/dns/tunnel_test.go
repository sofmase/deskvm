package dns

import (
	"testing"

	"github.com/miekg/dns"
)

func TestTunnelExchangeOwnsTXTQueries(t *testing.T) {
	previous := TunnelExchange
	t.Cleanup(func() { TunnelExchange = previous })
	handler := &dnsHandler{}
	query := new(dns.Msg).SetQuestion("example.test.", dns.TypeTXT)

	TunnelExchange = func(q *dns.Msg) (*dns.Msg, bool) {
		if len(q.Question) != 1 || q.Question[0] != query.Question[0] {
			t.Fatalf("unexpected tunneled question: %v", q.Question)
		}
		return nil, true
	}
	reply := new(dns.Msg).SetReply(query)
	handler.addAnswers(reply)
	if reply.Rcode != dns.RcodeServerFailure {
		t.Fatalf("unavailable tunnel returned %d, want SERVFAIL", reply.Rcode)
	}

	TunnelExchange = func(q *dns.Msg) (*dns.Msg, bool) {
		reply := new(dns.Msg).SetReply(q)
		reply.Answer = []dns.RR{&dns.TXT{Hdr: dns.RR_Header{
			Name: q.Question[0].Name, Rrtype: dns.TypeTXT, Class: dns.ClassINET,
		}, Txt: []string{"through the tunnel"}}}
		return reply, true
	}
	reply = new(dns.Msg).SetReply(query)
	handler.addAnswers(reply)
	if len(reply.Answer) != 1 || reply.Answer[0].(*dns.TXT).Txt[0] != "through the tunnel" {
		t.Fatalf("unexpected tunneled answer: %v", reply.Answer)
	}
}
