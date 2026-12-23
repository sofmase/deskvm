package main

import "time"

// sleepGap is how much longer than its own running time the helper was away before the Mac is
// taken to have slept. Shorter naps are left to the tunnel's own checks for a dead path.
const sleepGap = 5 * time.Second

// sleepWatch notices that the Mac slept. The monotonic clock stops while the Mac sleeps and the
// wall clock does not, so the difference between them is the time asleep. That needs no
// notification from macOS, and it covers the short wakes with the lid closed too.
type sleepWatch struct {
	clock func() (wall time.Time, up time.Duration) // nil: the Mac's clocks
	wall  time.Time
	up    time.Duration
	begun bool
}

var processStart = time.Now()

func macClocks() (time.Time, time.Duration) {
	now := time.Now()
	return now.Round(0), now.Sub(processStart)
}

// slept is how long the Mac slept since the last call, or 0.
func (s *sleepWatch) slept() time.Duration {
	clock := s.clock
	if clock == nil {
		clock = macClocks
	}
	wall, up := clock()
	asleep := wall.Sub(s.wall) - (up - s.up)
	first := !s.begun
	s.wall, s.up, s.begun = wall, up, true
	if first || asleep < sleepGap {
		return 0
	}
	return asleep
}
