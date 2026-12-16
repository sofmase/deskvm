package forwarder

import (
	"context"
	"fmt"
	"net"
	"sync"
	"time"

	"github.com/inetaf/tcpproxy"
	log "github.com/sirupsen/logrus"
	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/adapters/gonet"
	"gvisor.dev/gvisor/pkg/tcpip/stack"
	"gvisor.dev/gvisor/pkg/tcpip/transport/tcp"
	"gvisor.dev/gvisor/pkg/waiter"
)

const (
	linkLocalSubnet = "169.254.0.0/16"

	defaultTCPMaxInFlight    = 128
	defaultTCPConnectTimeout = 30 * time.Second
)

// Dial, when set, replaces the host dial for outbound connections from the guest
// (deskvm routes private-network addresses through an embedded Tailscale, Cloudflare WARP or
// WireGuard client).
var Dial func(ctx context.Context, network, address string) (net.Conn, error)

// Intercept, when set, may take over a guest connection once its outbound connection is open
// (deskvm serves OAuth accounts on port 443 this way). It returns false to leave the connection
// to the plain relay below; when it returns true it owns and closes both connections.
var Intercept func(guest net.Conn, outbound net.Conn, port uint16) bool

func dialOut(network, address string, timeout time.Duration) (net.Conn, error) {
	if Dial != nil {
		ctx, cancel := context.WithTimeout(context.Background(), timeout)
		defer cancel()
		return Dial(ctx, network, address)
	}
	return net.DialTimeout(network, address, timeout)
}

func TCP(s *stack.Stack, nat map[tcpip.Address]tcpip.Address, natLock *sync.Mutex, ec2MetadataAccess bool, maxInFlight int, connectTimeout time.Duration) *tcp.Forwarder {
	if maxInFlight <= 0 {
		maxInFlight = defaultTCPMaxInFlight
	}
	if connectTimeout <= 0 {
		connectTimeout = defaultTCPConnectTimeout
	}
	return tcp.NewForwarder(s, 0, maxInFlight, func(r *tcp.ForwarderRequest) {
		localAddress := r.ID().LocalAddress
		localPort := r.ID().LocalPort // r is released by Complete

		if (!ec2MetadataAccess) && linkLocal().Contains(localAddress) {
			r.Complete(true)
			return
		}

		natLock.Lock()
		if replaced, ok := nat[localAddress]; ok {
			localAddress = replaced
		}
		natLock.Unlock()
		outbound, err := dialOut("tcp", net.JoinHostPort(localAddress.String(), fmt.Sprint(localPort)), connectTimeout)
		if err != nil {
			log.Tracef("net.DialTimeout() = %v", err)
			r.Complete(true)
			return
		}

		var wq waiter.Queue
		ep, tcpErr := r.CreateEndpoint(&wq)
		r.Complete(false)
		if tcpErr != nil {
			if _, ok := tcpErr.(*tcpip.ErrConnectionRefused); ok {
				// transient error
				log.Debugf("r.CreateEndpoint() = %v", tcpErr)
			} else {
				log.Errorf("r.CreateEndpoint() = %v", tcpErr)
			}
			return
		}

		guest := gonet.NewTCPConn(&wq, ep)
		if Intercept != nil && Intercept(guest, outbound, localPort) {
			return
		}
		remote := tcpproxy.DialProxy{
			DialContext: func(_ context.Context, _, _ string) (net.Conn, error) {
				return outbound, nil
			},
		}
		remote.HandleConn(guest)
	})
}

func linkLocal() *tcpip.Subnet {
	_, parsedSubnet, _ := net.ParseCIDR(linkLocalSubnet) // CoreOS VM tries to connect to Amazon EC2 metadata service
	subnet, _ := tcpip.NewSubnet(tcpip.AddrFromSlice(parsedSubnet.IP), tcpip.MaskFromBytes(parsedSubnet.Mask))
	return &subnet
}
