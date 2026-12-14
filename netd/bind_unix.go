//go:build !windows

package main

import "syscall"

// exclusiveControl clears SO_REUSEPORT so the account port is held
// exclusively: a second active bind of the same port fails instead
// of sharing it. SO_REUSEADDR stays set (Go default) so a restarted
// netd can rebind the same port while crash-era sockets sit in
// TIME_WAIT; it does not permit sharing an active listener. This is
// the non-Windows equivalent of SO_EXCLUSIVEADDRUSE port pinning.
func exclusiveControl(network, address string, c syscall.RawConn) error {
	err := c.Control(func(fd uintptr) {
		// SO_REUSEPORT does not exist everywhere; ignore ENOPROTOOPT.
		_ = syscall.SetsockoptInt(int(fd), syscall.SOL_SOCKET, soReusePort, 0)
	})
	if err != nil {
		return err
	}
	return nil
}
