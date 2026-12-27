// Command baseline is the Go side of perf/baseline.py. Each mode does the same
// work as the Rust program of that name, written as Go programs usually are.
package main

import (
	"fmt"
	"os"
)

func usage() {
	fmt.Fprintln(os.Stderr, "usage: counts|probe|bench|server ARGUMENTS")
	os.Exit(2)
}

func main() {
	if len(os.Args) < 2 {
		usage()
	}
	switch args := os.Args[2:]; os.Args[1] {
	case "counts":
		counts()
	case "probe":
		probe(args)
	case "bench":
		bench(args)
	case "server":
		server(args)
	default:
		usage()
	}
}
