package main

import (
	"bufio"
	"cmp"
	"fmt"
	"io"
	"net"
	"os"
	"runtime"
	"strconv"
	"time"
)

// server is the echo server. See src/bin/server.rs for modes and commands.
// The net package sets TCP_NODELAY itself.
func server(args []string) {
	if len(args) != 3 {
		usage()
	}
	runtime.GOMAXPROCS(must(strconv.Atoi(args[0])))
	payload := must(strconv.Atoi(args[1]))
	listener := must(net.Listen("tcp4", "127.0.0.1:0"))
	fmt.Println("listening", listener.Addr())
	go func() {
		for {
			go echoFrames(must(listener.Accept()), payload)
		}
	}()
	lines := bufio.NewScanner(os.Stdin)
	noisy := must(strconv.Atoi(cmp.Or(os.Getenv("BASELINE_NOISY"), "1")))
	for lines.Scan() && lines.Text() != "quit" {
		for range noisy {
			noise(args[2])
		}
	}
}

// noise starts one background task of the mode.
func noise(mode string) {
	switch mode {
	case "busy":
		go func() {
			for {
				for start := time.Now(); time.Since(start) < 100*time.Microsecond; {
				}
				runtime.Gosched()
			}
		}()
	case "block":
		go func() {
			for {
				blockThread(50 * time.Millisecond)
				time.Sleep(50 * time.Millisecond)
			}
		}()
	}
}

func echoFrames(socket net.Conn, payload int) {
	defer socket.Close()
	frame := make([]byte, payload)
	for {
		if _, err := io.ReadFull(socket, frame); err != nil {
			return
		}
		frame[0] = 0
		if _, err := socket.Write(frame); err != nil {
			return
		}
	}
}
