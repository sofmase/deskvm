package main

import (
	"context"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"
)

func TestSleepWatch(t *testing.T) {
	wall, up := time.Unix(1_000_000, 0), time.Duration(0)
	w := sleepWatch{clock: func() (time.Time, time.Duration) { return wall, up }}
	pass := func(w, u time.Duration) { wall, up = wall.Add(w), up+u }
	if got := w.slept(); got != 0 {
		t.Fatalf("the first look saw a sleep of %s", got)
	}
	pass(time.Hour, time.Hour) // a busy helper is not a sleeping Mac
	if got := w.slept(); got != 0 {
		t.Fatalf("awake for an hour, saw %s asleep", got)
	}
	pass(15*time.Hour, 3*time.Second)
	if got := w.slept(); got != 15*time.Hour-3*time.Second {
		t.Fatalf("saw %s asleep", got)
	}
	pass(3*time.Second, 3*time.Second)
	if got := w.slept(); got != 0 {
		t.Fatalf("the same sleep was seen twice: %s", got)
	}
	pass(-time.Hour, 3*time.Second) // the Mac's clock set back
	if got := w.slept(); got != 0 {
		t.Fatalf("a clock set back looked like %s asleep", got)
	}
	var real sleepWatch
	real.slept()
	time.Sleep(20 * time.Millisecond)
	if got := real.slept(); got != 0 {
		t.Fatalf("the Mac's own clocks saw %s asleep", got)
	}
}

// The path under a tunnel dies while the Mac sleeps. On waking, both the WARP loop and a plain
// WireGuard tunnel must come back on a new local port by themselves, and only then. The first
// flow after waking dies too, as when the Mac's VPN connects a few seconds later.
func TestTunnelsRecoverAfterTheMacSleeps(t *testing.T) {
	t.Parallel()
	for _, warp := range []bool{true, false} {
		name := "wireguard"
		if warp {
			name = "warp"
		}
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			relay, wg, _ := flowRig(t, -1)
			var asleep atomic.Int64
			wg.clock = func() (time.Time, time.Duration) {
				wall, up := macClocks()
				return wall.Add(time.Duration(asleep.Load())), up
			}
			wg.rotates = warp
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			if warp {
				c := &cloudflareOverlay{o: options{stateDir: filepath.Join(t.TempDir())}}
				go c.rotateEndpoints(ctx, &cfRegistration{}, wg)
			}
			done := make(chan struct{})
			go func() { _ = wg.Start(ctx); close(done) }()
			defer func() { cancel(); <-done; _ = wg.Close() }()

			if !within(10*time.Second, func() bool { return wg.Status().State == "connected" }) {
				t.Fatal("never connected")
			}
			relay.kill(1)
			if within(7*time.Second, relay.moved) {
				t.Fatal("moved to a new local port without a sleep")
			}
			asleep.Store(int64(15 * time.Hour))
			if !within(20*time.Second, func() bool { return relay.moved() && wg.Status().State == "connected" }) {
				t.Fatalf("still down 20 seconds after waking: %+v", wg.Status())
			}
		})
	}
}
