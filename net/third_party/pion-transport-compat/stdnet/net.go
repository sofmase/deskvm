// Package stdnet supplies the default dialer when a caller provides none.
package stdnet

import v3 "github.com/pion/transport/v3/stdnet"

func NewNet() (*v3.Net, error) { return v3.NewNet() }
