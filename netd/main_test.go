package main

import (
	"bytes"
	"strings"
	"testing"
)

func TestPingPong(t *testing.T) {
	var out bytes.Buffer
	in := strings.NewReader("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n")
	if err := serve(in, &out); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(out.String(), `"result":"pong"`) {
		t.Fatalf("unexpected output: %s", out.String())
	}
}
