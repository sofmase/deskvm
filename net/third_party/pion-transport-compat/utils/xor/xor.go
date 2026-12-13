// Package xor exposes the same standard-library operation as transport/v4
// for DeskVM's macOS arm64 target.
package xor

import "crypto/subtle"

func XorBytes(dst, a, b []byte) int { return subtle.XORBytes(dst, a, b) }
