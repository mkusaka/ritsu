package main

import (
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

// calibrated repeats a run with more operations until it fills the window.
func calibrated(window time.Duration, run func(int)) float64 {
	count := 1000
	for {
		start := time.Now()
		run(count)
		used := time.Since(start)
		if used >= window {
			return float64(used.Nanoseconds()) / float64(count)
		}
		wanted := int(float64(count) * 1.2 * window.Seconds() / max(used.Seconds(), 1e-9))
		count = min(max(wanted, 2*count), 100*count)
	}
}

func each(count, tasks int) int { return (count + tasks - 1) / tasks }

// spawnOne returns each result over a channel.
func spawnOne(count int) {
	for id := range count {
		done := make(chan int, 1)
		go func() { done <- id }()
		if <-done != id {
			panic("wrong result")
		}
	}
}

// spawnMany waits for a group whose goroutines store their results.
func spawnMany(count, batch int) {
	results := make([]int, batch)
	for range each(count, batch) {
		var group sync.WaitGroup
		group.Add(batch)
		for id := range batch {
			go func() {
				defer group.Done()
				results[id] = id
			}()
		}
		group.Wait()
		for id, result := range results {
			if result != id {
				panic("wrong result")
			}
		}
	}
}

func together(tasks int, job func()) *sync.WaitGroup {
	var group sync.WaitGroup
	group.Add(tasks)
	for range tasks {
		go func() {
			defer group.Done()
			job()
		}()
	}
	return &group
}

func yields(count, tasks int) {
	together(tasks, func() {
		for range each(count, tasks) {
			runtime.Gosched()
		}
	}).Wait()
}

func pingPong(count int) {
	ping, pong := make(chan int, 1), make(chan int, 1)
	go func() {
		for value := range ping {
			pong <- value
		}
	}()
	together(1, func() {
		for value := range count {
			ping <- value
			if <-pong != value {
				panic("wrong value")
			}
		}
		close(ping)
	}).Wait()
}

func channel(count, senders, receivers int) {
	values := make(chan int, 128)
	sending := together(senders, func() {
		for value := range each(count, senders) {
			values <- value
		}
	})
	var received atomic.Int64
	receiving := together(receivers, func() {
		own := 0
		for range values {
			own++
		}
		received.Add(int64(own))
	})
	sending.Wait()
	close(values)
	receiving.Wait()
	if int(received.Load()) != senders*each(count, senders) {
		panic("lost a value")
	}
}

// atOnce shares the operations out to several goroutines.
func atOnce(tasks int, run func(int)) func(int) {
	return func(count int) {
		together(tasks, func() { run(each(count, tasks)) }).Wait()
	}
}

func bench(args []string) {
	if len(args) == 2 && args[0] == "memory" {
		memory(args[1] == "timer")
		return
	}
	if len(args) != 3 {
		usage()
	}
	runtime.GOMAXPROCS(must(strconv.Atoi(args[1])))
	window := time.Duration(must(strconv.Atoi(args[2]))) * time.Millisecond
	run := map[string]func(int){
		"spawn-1":     spawnOne,
		"spawn-1000":  func(n int) { spawnMany(n, 1000) },
		"yield-1":     func(n int) { yields(n, 1) },
		"yield-64":    func(n int) { yields(n, 64) },
		"ping-pong":   pingPong,
		"channel-1-1": func(n int) { channel(n, 1, 1) },
		"channel-8-1": func(n int) { channel(n, 8, 1) },
		"channel-8-8": func(n int) { channel(n, 8, 8) },
	}[args[0]]
	if tasks, found := strings.CutPrefix(args[0], "spawn-each-"); found {
		run = atOnce(must(strconv.Atoi(tasks)), spawnOne)
	} else if tasks, found := strings.CutPrefix(args[0], "ping-pong-each-"); found {
		run = atOnce(must(strconv.Atoi(tasks)), pingPong)
	}
	if run == nil {
		usage()
	}
	fmt.Printf("%.3f\n", calibrated(window, run))
}

// memory prints the growth of the resident set for each of a million
// goroutines. The garbage collector keeps its default settings.
func memory(timer bool) {
	runtime.GOMAXPROCS(2)
	var polled atomic.Int64
	start := func(count int) {
		for range count {
			go func() {
				polled.Add(1)
				if timer {
					time.Sleep(time.Hour)
				}
				select {}
			}()
		}
	}
	wait := func(count int64) {
		for polled.Load() < count {
			time.Sleep(5 * time.Millisecond)
		}
	}
	const first = 1000
	start(first)
	wait(first)
	before := resident()
	start(million - first)
	wait(million)
	fmt.Printf("%.3f\n", (resident()-before)/(million-first))
}

// resident is zero outside Linux.
func resident() float64 {
	status, _ := os.ReadFile("/proc/self/status")
	for line := range strings.Lines(string(status)) {
		if rest, found := strings.CutPrefix(line, "VmRSS:"); found {
			return 1024 * must(strconv.ParseFloat(strings.Fields(rest)[0], 64))
		}
	}
	return 0
}
