package main

import (
	"fmt"
	"runtime"
	"sync/atomic"
	"time"
)

const (
	ops      = 10_000
	inFlight = 1000
	million  = 1_000_000
)

func row(metric string, value float64) {
	fmt.Printf("%s,go,%.3f\n", metric, value)
}

// counted runs the work once to warm up and once to count. The counts are of
// the heap. A new goroutine also takes a stack, which the runtime keeps for
// later ones. See the sleeping goroutines for its size.
func counted(metric string, work func()) {
	work()
	var before, after runtime.MemStats
	runtime.ReadMemStats(&before)
	work()
	runtime.ReadMemStats(&after)
	row(metric+"/allocations", float64(after.Mallocs-before.Mallocs)/ops)
	row(metric+"/bytes", float64(after.TotalAlloc-before.TotalAlloc)/ops)
}

func counts() {
	runtime.GOMAXPROCS(2)
	// A result travels over a channel, which is how Go joins with a value.
	counted("spawn_join/worker/1", func() {
		for id := range ops {
			done := make(chan int, 1)
			go func() { done <- id }()
			if <-done != id {
				panic("wrong result")
			}
		}
	})
	tasks := make([]chan int, inFlight)
	counted("spawn_join/worker/1000", func() {
		for range ops / inFlight {
			for id := range tasks {
				done := make(chan int, 1)
				tasks[id] = done
				go func() { done <- id }()
			}
			for id, done := range tasks {
				if <-done != id {
					panic("wrong result")
				}
			}
		}
	})
	ready := make(chan int, 128)
	counted("message/ready", func() {
		for n := range ops {
			ready <- n
			<-ready
		}
	})
	there, back := make(chan int, 1), make(chan int, 1)
	go func() {
		for n := range there {
			back <- n
		}
	}()
	counted("message/waiting", func() {
		for n := range ops / 2 {
			there <- n
			<-back
		}
	})
	sleepers("sleeping_task/worker/trivial/bytes", func(polled *atomic.Int64) {
		polled.Add(1)
		select {}
	})
	sleepers("sleeping_task/worker/timer/bytes", func(polled *atomic.Int64) {
		polled.Add(1)
		time.Sleep(time.Hour)
	})
}

// sleepers counts stacks and the heap, which also has the descriptors of
// goroutines.
func sleepers(metric string, job func(*atomic.Int64)) {
	var before, after runtime.MemStats
	runtime.GC()
	runtime.ReadMemStats(&before)
	var polled atomic.Int64
	for range million {
		go job(&polled)
	}
	for polled.Load() < million {
		time.Sleep(5 * time.Millisecond)
	}
	runtime.GC()
	runtime.ReadMemStats(&after)
	used := func(m *runtime.MemStats) float64 { return float64(m.HeapInuse + m.StackInuse) }
	row(metric, (used(&after)-used(&before))/million)
}
