// Spike 01 netd prototype: stdio NDJSON control + HTTP CONNECT proxy.
// Clean-room, MIT.
package main

import (
	"bufio"
	"context"
	"crypto/subtle"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"strings"
	"sync"
	"time"
)

type request struct {
	ID     int             `json:"id"`
	Method string          `json:"method"`
	Params json.RawMessage `json:"params,omitempty"`
}

type response struct {
	ID     int         `json:"id"`
	Result interface{} `json:"result,omitempty"`
	Error  string      `json:"error,omitempty"`
}

// proxyServer is a loopback HTTP CONNECT endpoint guarded by a token.
// dial is the upstream dialer (direct in the spike daemon; WireGuard
// netstack dialer in tests / production).
type proxyServer struct {
	ln    net.Listener
	token string
	dial  func(ctx context.Context, network, addr string) (net.Conn, error)
}

func startProxy(addr, token string, dial func(ctx context.Context, network, addr string) (net.Conn, error)) (*proxyServer, error) {
	ln, err := net.Listen("tcp", addr)
	if err != nil {
		return nil, err
	}
	p := &proxyServer{ln: ln, token: token, dial: dial}
	go p.serve()
	return p, nil
}

func (p *proxyServer) serve() {
	for {
		c, err := p.ln.Accept()
		if err != nil {
			return
		}
		go p.handle(c)
	}
}

func (p *proxyServer) handle(c net.Conn) {
	defer c.Close()
	br := bufio.NewReader(c)
	req, err := http.ReadRequest(br)
	if err != nil {
		return
	}
	if req.Method != http.MethodConnect {
		fmt.Fprintf(c, "HTTP/1.1 405 Method Not Allowed\r\n\r\n")
		return
	}
	if !p.authorized(req) {
		fmt.Fprintf(c, "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"lobby\"\r\nContent-Length: 0\r\n\r\n")
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	up, err := p.dial(ctx, "tcp", req.Host)
	if err != nil {
		fmt.Fprintf(c, "HTTP/1.1 502 Bad Gateway\r\n\r\n")
		return
	}
	defer up.Close()
	fmt.Fprintf(c, "HTTP/1.1 200 Connection Established\r\n\r\n")
	done := make(chan struct{}, 2)
	go func() { io.Copy(up, br); done <- struct{}{} }()
	go func() { io.Copy(c, up); done <- struct{}{} }()
	<-done
}

func (p *proxyServer) authorized(req *http.Request) bool {
	h := req.Header.Get("Proxy-Authorization")
	if !strings.HasPrefix(h, "Basic ") {
		return false
	}
	raw, err := base64.StdEncoding.DecodeString(strings.TrimPrefix(h, "Basic "))
	if err != nil {
		return false
	}
	_, pass, ok := strings.Cut(string(raw), ":")
	return ok && subtle.ConstantTimeCompare([]byte(pass), []byte(p.token)) == 1
}

func main() {
	// Descriptor isolation: keep the real stdout as the protocol writer,
	// then point os.Stdout at stderr so stray fmt.Println from any library
	// lands in the log, never in the NDJSON stream.
	protoOut := os.Stdout
	os.Stdout = os.Stderr

	var mu sync.Mutex
	enc := json.NewEncoder(protoOut)
	send := func(r response) {
		mu.Lock()
		defer mu.Unlock()
		_ = enc.Encode(r)
	}

	var proxy *proxyServer
	sc := bufio.NewScanner(os.Stdin)
	sc.Buffer(make([]byte, 64*1024), 1024*1024)
	for sc.Scan() {
		var req request
		if err := json.Unmarshal(sc.Bytes(), &req); err != nil {
			send(response{ID: 0, Error: "bad json"})
			continue
		}
		switch req.Method {
		case "ping":
			send(response{ID: req.ID, Result: "pong"})
		case "stray":
			fmt.Println("STRAY LIBRARY NOISE") // must go to stderr, not protocol
			send(response{ID: req.ID, Result: "strayed"})
		case "listen":
			var params struct {
				Port  int    `json:"port"`
				Token string `json:"token"`
			}
			if err := json.Unmarshal(req.Params, &params); err != nil {
				send(response{ID: req.ID, Error: err.Error()})
				continue
			}
			d := &net.Dialer{Timeout: 10 * time.Second}
			p, err := startProxy(fmt.Sprintf("127.0.0.1:%d", params.Port), params.Token, d.DialContext)
			if err != nil {
				// Port theft / bind failure: clean error, never silently move.
				send(response{ID: req.ID, Error: "bind: " + err.Error()})
				continue
			}
			proxy = p
			send(response{ID: req.ID, Result: map[string]interface{}{"port": params.Port}})
		case "shutdown":
			if proxy != nil {
				proxy.ln.Close()
			}
			send(response{ID: req.ID, Result: "bye"})
			return
		default:
			send(response{ID: req.ID, Error: "unknown method"})
		}
	}
}
