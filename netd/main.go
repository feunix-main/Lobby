// Command lobby-netd: network daemon stub for PR1 (shell stage).
// Descriptor isolation is the invariant that matters now: stdout is
// the NDJSON JSON-RPC protocol channel, so the real stdout is saved
// first and os.Stdout is redirected to stderr before anything can
// print. Routing lands in PR4. Clean-room, MIT.
package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"os"
)

type request struct {
	JSONRPC string          `json:"jsonrpc"`
	ID      json.RawMessage `json:"id"`
	Method  string          `json:"method"`
}

func serve(in io.Reader, out io.Writer) error {
	scanner := bufio.NewScanner(in)
	scanner.Buffer(make([]byte, 0, 64*1024), 1024*1024) // 1 MiB cap
	enc := json.NewEncoder(out)
	for scanner.Scan() {
		var req request
		if err := json.Unmarshal(scanner.Bytes(), &req); err != nil {
			continue
		}
		if req.Method == "ping" {
			_ = enc.Encode(map[string]any{
				"jsonrpc": "2.0",
				"id":      req.ID,
				"result":  "pong",
			})
		}
	}
	return scanner.Err()
}

func main() {
	protocol := os.Stdout
	os.Stdout = os.Stderr
	fmt.Fprintln(os.Stderr, "lobby-netd: stub ready (PR1)")
	if err := serve(os.Stdin, protocol); err != nil {
		fmt.Fprintln(os.Stderr, "lobby-netd:", err)
		os.Exit(1)
	}
}
