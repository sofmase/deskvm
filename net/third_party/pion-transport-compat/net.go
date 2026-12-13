// Package transport connects STUN's DialConfig to NetBird's existing
// transport/v3 implementation. It deliberately exposes only the type
// needed by the pinned STUN client.
package transport

import v3 "github.com/pion/transport/v3"

type Net = v3.Net
