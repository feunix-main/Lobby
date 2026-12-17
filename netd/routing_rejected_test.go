package main

// P1 lobby-routing-rejected-route-keeps-previous-live: a route
// intent netd rejects must fail-close the endpoint. The previous
// route (Direct, HTTP, or a Proton tunnel holding the slot) must
// never keep carrying traffic under the newer intent.

import (
	"strings"
	"testing"
)

const testWGKey = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="

func validProtonRoute() routeConfig {
	return routeConfig{
		Kind:   "wireguard",
		Proton: true,
		WG: &wgConfig{
			PrivateKey: testWGKey,
			PeerPublic: testWGKey,
			Endpoint:   "203.0.113.7:51820",
			Addresses:  []string{"10.2.0.2/32"},
		},
	}
}

func invalidWGRoute() routeConfig {
	r := validProtonRoute()
	r.WG.PrivateKey = "not-a-key"
	return r
}

// Working HTTP route, then a rejected WireGuard intent: CONNECT
// must get 502 (previous route cut), state latches fail_closed,
// a stale sequence cannot resurrect the old route, and an
// explicit newer intent recovers.
func TestRejectedRouteFailClosesPrevious(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)
	httpUp := startFakeHTTPProxy(t, target.addr)

	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}, 1); err != nil {
		t.Fatal(err)
	}
	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("working route: status %d, want 200", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")

	state, err := m.setRouteSeq("c-1", invalidWGRoute(), 2)
	if err == nil {
		t.Fatal("invalid wireguard route accepted")
	}
	if state != stateFailClosed {
		t.Fatalf("rejected route state %s, want %s", state, stateFailClosed)
	}
	if st := accountState(t, m, "c-1"); st.State != stateFailClosed {
		t.Fatalf("status %+v, want fail_closed after rejection", st)
	}
	if code, _ := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080"); code != 502 {
		t.Fatalf("after rejection: status %d, want 502 (previous route must not carry traffic)", code)
	}
	// Stale intent cannot resurrect the previous route.
	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}, 1); err != nil {
		t.Fatal(err)
	}
	if code, _ := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080"); code != 502 {
		t.Fatalf("after stale intent: status %d, want 502", code)
	}
	// Explicit newer intent recovers.
	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}, 3); err != nil {
		t.Fatal(err)
	}
	code, conn = proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("recovered route: status %d, want 200", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")
}

// Direct route, then a rejected intent: same fail-close, and the
// error names the rejected field without echoing key material.
func TestRejectedRouteAfterDirect(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")

	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "direct"}, 1); err != nil {
		t.Fatal(err)
	}
	_, err := m.setRouteSeq("c-1", invalidWGRoute(), 2)
	if err == nil {
		t.Fatal("invalid wireguard route accepted")
	}
	if strings.Contains(err.Error(), "not-a-key") {
		t.Fatalf("error echoes key material: %v", err)
	}
	if st := accountState(t, m, "c-1"); st.State != stateFailClosed {
		t.Fatalf("status %+v, want fail_closed after rejection", st)
	}
	if code, _ := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080"); code != 502 {
		t.Fatalf("after rejection: status %d, want 502 (Direct must not carry traffic)", code)
	}
}

// A rejected intent releases the Proton slot hold of the previous
// route, so another config can acquire it.
func TestRejectedRouteReleasesSlot(t *testing.T) {
	m := newManager()
	openTestAccount(t, m, "c-1")

	if _, err := m.setRouteSeq("c-1", validProtonRoute(), 1); err != nil {
		t.Fatal(err)
	}
	if got := m.slot.status().Refcount; got != 1 {
		t.Fatalf("slot refcount %d, want 1", got)
	}
	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "http", Addr: "no-port"}, 2); err == nil {
		t.Fatal("invalid http route accepted")
	}
	if got := m.slot.status().Refcount; got != 0 {
		t.Fatalf("slot refcount %d after rejection, want 0", got)
	}
	if st := accountState(t, m, "c-1"); st.State != stateFailClosed {
		t.Fatalf("status %+v, want fail_closed after rejection", st)
	}
}
