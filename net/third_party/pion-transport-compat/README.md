# NetBird STUN transport adapter

NetBird 0.85.1 passes a transport/v3 dialer to Pion STUN. STUN 3.1.7
expects transport/v4, whose dialer interface has a different method set.
The version-specific replacement in `net/go.mod` keeps the upstream
STUN module intact and connects its three transport imports to the same
v3 implementation NetBird already uses. The supplied dialer remains in
control. The default uses v3 stdnet, and the address helper delegates to
Go's `crypto/subtle.XORBytes` on macOS arm64.

The replacement affects the whole module graph. `build.sh` checks that
the only consumer in the helper is the reviewed STUN package and verifies
the linked module versions. Run `go test -mod=readonly ./...` from `net/`
for the dialer, loopback and address round trips.

On a NetBird or STUN upgrade, first try removing the transport replacement
and this directory. Run `go mod tidy`, adapt the dialer fixture to NetBird's
current interface, then rerun the Go tests and `./build.sh`. Retire the
adapter checks in `tools/check_net_build.py` once native compatibility is
verified. Keep the linked module checks.
