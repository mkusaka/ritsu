package main

import (
	"fmt"
	"io"
	"net"
	"os"
	"runtime"
	"strconv"
	"time"
)

func echo(socket net.Conn, size int) {
	defer socket.Close()
	frame := make([]byte, size)
	for {
		if _, err := io.ReadFull(socket, frame); err != nil {
			return
		}
		if _, err := socket.Write(frame); err != nil {
			return
		}
	}
}

func must[T any](value T, err error) T {
	if err != nil {
		panic(err)
	}
	return value
}

func probe(args []string) {
	if len(args) != 2 {
		usage()
	}
	runtime.GOMAXPROCS(2)
	count := must(strconv.Atoi(args[1]))
	switch args[0] {
	case "echo", "accept":
		listener := must(net.Listen("tcp4", "127.0.0.1:0"))
		fmt.Println(listener.Addr())
		go func() {
			for {
				go echo(must(listener.Accept()), 64)
			}
		}()
		must(io.Copy(io.Discard, os.Stdin))
	case "sleep":
		done := make(chan struct{})
		go func() {
			for range count {
				time.Sleep(time.Millisecond)
			}
			close(done)
		}()
		<-done
	default:
		usage()
	}
}
