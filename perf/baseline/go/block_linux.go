package main

import (
	"syscall"
	"time"
)

// blockThread sleeps in the kernel, like a blocking C library. The Go runtime
// notices that and lets another thread go on, which is its normal behaviour.
func blockThread(span time.Duration) {
	left := syscall.NsecToTimespec(int64(span))
	for syscall.Nanosleep(&left, &left) == syscall.EINTR {
	}
}
