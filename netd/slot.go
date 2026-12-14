package main

// Single-slot Proton invariant. Exactly one Proton WireGuard config
// may hold the slot; every other Proton config is standby, which
// means no dialer is even constructed for it: zero sockets, zero
// handshakes, zero keepalives, zero health checks.
//
// Rules enforced here:
//   - lazy connect: acquiring the slot constructs the dialer but the
//     device/socket only exists after the first dial (wgDialer).
//   - refcount: accounts sharing the same config share one tunnel;
//     the tunnel lives until the last account releases.
//   - disconnect-before-switch: a different config can only acquire
//     after the previous tunnel is fully closed (refcount zero and
//     idle grace expired, or an explicit release of every holder).
//   - generation counter: every ownership change bumps the
//     generation; endpoints capture it at route-set time and refuse
//     to dial (or keep a just-dialed connection) under a stale
//     generation, so a switch can never smuggle traffic through the
//     previous owner's tunnel.
//   - idle timeout: after the last release the tunnel is kept for a
//     short grace, then disconnected and the slot freed.

import (
	"errors"
	"fmt"
	"sync"
	"time"
)

const defaultSlotIdleTimeout = 60 * time.Second

var errSlotBusy = errors.New("proton slot busy")

type slotManager struct {
	mu          sync.Mutex
	owner       string // config fingerprint, "" when free
	dialer      *wgDialer
	holders     map[string]bool // account ids holding the slot
	generation  uint64
	idleTimeout time.Duration
	idleTimer   *time.Timer
	// onFreed fires after idle disconnect frees the slot.
	onFreed func()
}

func newSlotManager() *slotManager {
	return &slotManager{holders: map[string]bool{}, idleTimeout: defaultSlotIdleTimeout}
}

// acquire takes the slot for accountID under cfg. It returns the
// shared dialer and the generation the caller must present when
// dialing. When another config holds the slot it returns
// errSlotBusy and constructs nothing (standby stays at zero traffic).
func (s *slotManager) acquire(accountID string, cfg wgConfig, makeDialer func() *wgDialer) (*wgDialer, uint64, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	fp := cfg.fingerprint()
	if s.owner != "" && s.owner != fp {
		return nil, s.generation, fmt.Errorf("%w: held by another config", errSlotBusy)
	}
	if s.idleTimer != nil {
		s.idleTimer.Stop()
		s.idleTimer = nil
	}
	if s.owner == "" {
		s.owner = fp
		s.dialer = makeDialer()
		s.generation++
	}
	s.holders[accountID] = true
	return s.dialer, s.generation, nil
}

// release drops one account's hold. At refcount zero the idle timer
// starts; the tunnel disconnects when it fires unless re-acquired.
func (s *slotManager) release(accountID string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if !s.holders[accountID] {
		return
	}
	delete(s.holders, accountID)
	if len(s.holders) > 0 || s.owner == "" {
		return
	}
	timeout := s.idleTimeout
	if timeout <= 0 {
		s.disconnectLocked()
		return
	}
	s.idleTimer = time.AfterFunc(timeout, func() {
		s.mu.Lock()
		freed := false
		if len(s.holders) == 0 && s.owner != "" {
			s.disconnectLocked()
			freed = true
		}
		onFreed := s.onFreed
		s.mu.Unlock()
		if freed && onFreed != nil {
			onFreed()
		}
	})
}

// disconnectLocked closes the tunnel and frees the slot. The caller
// holds s.mu. Disconnect happens before any new owner can acquire,
// because acquire takes the same lock.
func (s *slotManager) disconnectLocked() {
	if s.dialer != nil {
		_ = s.dialer.Close()
	}
	s.dialer = nil
	s.owner = ""
	s.generation++
	if s.idleTimer != nil {
		s.idleTimer.Stop()
		s.idleTimer = nil
	}
}

// dropped is called when the tunnel dies on its own (kill-switch).
// The slot frees immediately; holders keep their route intent but
// their endpoints are closed by the drop callback chain.
func (s *slotManager) dropped(d *wgDialer) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.dialer != d {
		return
	}
	s.dialer = nil
	s.owner = ""
	s.holders = map[string]bool{}
	s.generation++
	if s.idleTimer != nil {
		s.idleTimer.Stop()
		s.idleTimer = nil
	}
}

// validGeneration reports whether a dial under generation gen for
// config fingerprint fp is still the slot owner's dial.
func (s *slotManager) validGeneration(fp string, gen uint64) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.owner == fp && s.generation == gen && s.dialer != nil
}

type slotStatus struct {
	Owner      string `json:"owner,omitempty"`
	Refcount   int    `json:"refcount"`
	Generation uint64 `json:"generation"`
	Connected  bool   `json:"connected"`
}

func (s *slotManager) status() slotStatus {
	s.mu.Lock()
	defer s.mu.Unlock()
	st := slotStatus{Owner: s.owner, Refcount: len(s.holders), Generation: s.generation}
	if s.dialer != nil {
		st.Connected = s.dialer.connected()
	}
	return st
}
