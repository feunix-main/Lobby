//go:build windows

package main

import (
	"syscall"

	"golang.org/x/sys/windows"
)

// soExclusiveAddrUse is SO_EXCLUSIVEADDRUSE, defined by Winsock as
// the bitwise complement of SO_REUSEADDR. It makes the bind fail if
// any other socket already holds the port, and prevents any later
// socket from rebinding it while we hold it (port pinning against
// theft while netd is down is handled by the host re-opening the
// same port and failing closed on a bind error).
const soExclusiveAddrUse = -5 // ^SO_REUSEADDR

func exclusiveControl(network, address string, c syscall.RawConn) error {
	var sockErr error
	err := c.Control(func(fd uintptr) {
		sockErr = windows.SetsockoptInt(
			windows.Handle(fd), windows.SOL_SOCKET, soExclusiveAddrUse, 1)
	})
	if err != nil {
		return err
	}
	return sockErr
}
