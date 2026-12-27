//go:build !linux

package main

import "time"

// blockThread only parks the goroutine here. Measurements run on Linux.
func blockThread(span time.Duration) { time.Sleep(span) }
