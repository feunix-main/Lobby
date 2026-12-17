//! lobby-netd client: spawn, NDJSON JSON-RPC over stdio, restart.
//!
//! The daemon is a sidecar binary bundled beside the app
//! (tauri externalBin). On Windows it is assigned to a Job Object
//! with JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE so it can never outlive
//! the host process, even on a host crash. If the daemon dies, the
//! telemetry loop respawns it and re-opens every account on the same
//! pinned port with the same token, then re-applies stored routes;
//! until that succeeds every routed account reads fail-closed and
//! the webviews keep pointing at the (dead) pinned endpoint, so
//! traffic is blocked rather than direct. Clean-room, MIT.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// WireGuard peer config as netd expects it. Key material lives only
/// in host memory (vault persistence is a later PR); it is never
/// written to roster.json or logs.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WgConfig {
    pub private_key: String,
    pub peer_public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preshared_key: Option<String>,
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_ips: Vec<String>,
    pub addresses: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keepalive_seconds: Option<u32>,
}

/// One account's upstream route. `closed` is the default and the
/// fail-closed state; `direct` is only ever an explicit user choice.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RouteConfig {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proton: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wg: Option<WgConfig>,
}

impl RouteConfig {
    pub fn closed() -> Self {
        RouteConfig {
            kind: "closed".to_string(),
            addr: None,
            username: None,
            password: None,
            proton: false,
            wg: None,
        }
    }
}

/// Route to apply during a netd respawn sync, decided at the
/// moment of the set_route call, never from the respawn snapshot
/// alone: intent recorded after the snapshot (newer sequence)
/// wins, a Character that no longer exists or whose current
/// sequence somehow predates the snapshot gets a closed route,
/// and the snapshot route itself is applied only when it is
/// still the current intent. A stale snapshot route (possibly
/// Direct) must never go live on the new daemon, not even
/// briefly while other Characters sync.
pub fn respawn_route(
    snapshot: (RouteConfig, u64),
    current: Option<(RouteConfig, u64)>,
) -> (RouteConfig, u64) {
    match current {
        Some((route, seq)) if seq >= snapshot.1 => (route, seq),
        _ => (RouteConfig::closed(), snapshot.1),
    }
}

/// Characters present now that a respawn sync has not covered
/// yet (added while the respawn was running). The respawn sweep
/// repeats until this is empty, so every Character existing at
/// respawn completion is opened on the new daemon.
pub fn respawn_missing<'a>(
    current_ids: impl Iterator<Item = &'a str>,
    synced: &std::collections::HashSet<String>,
) -> Vec<String> {
    current_ids
        .filter(|id| !synced.contains(*id))
        .map(str::to_string)
        .collect()
}

#[derive(Deserialize, Clone, Debug)]
pub struct AccountStatus {
    pub id: String,
    pub state: String,
    #[serde(default)]
    pub latency_ms: Option<u32>,
    // Surfaced in host logs via Debug; the UI copy never shows raw
    // upstream errors (DESIGN: no crypto/credential detail in UI).
    #[serde(default)]
    #[allow(dead_code)]
    pub last_error: Option<String>,
}

type PendingMap = Arc<Mutex<HashMap<u64, mpsc::Sender<Result<serde_json::Value, String>>>>>;

#[derive(Deserialize, Debug)]
struct StatusResult {
    accounts: Vec<AccountStatus>,
}

pub struct NetdClient {
    child: Mutex<Child>,
    stdin: Mutex<std::process::ChildStdin>,
    pending: PendingMap,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    #[cfg(windows)]
    job: usize, // HANDLE as usize; closed on drop
}

#[cfg(windows)]
impl Drop for NetdClient {
    fn drop(&mut self) {
        // Closing the job handle kills the daemon
        // (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE).
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(
                self.job as *mut core::ffi::c_void,
            ));
        }
    }
}

/// Locate the sidecar: explicit override for development, otherwise
/// beside the app executable (the externalBin install location).
fn netd_path() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("LOBBY_NETD_PATH") {
        let p = std::path::PathBuf::from(p);
        if p.exists() {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = if cfg!(windows) {
        "lobby-netd.exe"
    } else {
        "lobby-netd"
    };
    let candidate = dir.join(name);
    if candidate.exists() {
        return Some(candidate);
    }
    None
}

#[cfg(windows)]
fn assign_job_object(child: &Child) -> Result<usize, String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::JobObjects::*;
    unsafe {
        let job = CreateJobObjectW(None, None).map_err(|e| format!("CreateJobObjectW: {e}"))?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .map_err(|e| format!("SetInformationJobObject: {e}"))?;
        let process = windows::Win32::Foundation::HANDLE(child.as_raw_handle());
        AssignProcessToJobObject(job, process)
            .map_err(|e| format!("AssignProcessToJobObject: {e}"))?;
        Ok(job.0 as usize)
    }
}

impl NetdClient {
    pub fn spawn() -> Result<Arc<Self>, String> {
        let path = netd_path().ok_or_else(|| "lobby-netd sidecar not found".to_string())?;
        let mut command = Command::new(&path);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Never inherit: the host is a Windows-subsystem app,
            // so an inherited console would pop a terminal window
            // over Lobby (Feunix finding 2026-12-16).
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: the daemon must never show a
            // console, whatever subsystem it was built with.
            command.creation_flags(0x0800_0000);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("spawn lobby-netd: {e}"))?;
        if let Some(stderr) = child.stderr.take() {
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines() {
                    match line {
                        Ok(line) => {
                            // Daemon stderr, redacted by the audit
                            // pipeline like every other line.
                            crate::audit!(info, "netd.stderr", message = line);
                        }
                        Err(_) => break,
                    }
                }
            });
        }
        #[cfg(windows)]
        let job = match assign_job_object(&child) {
            Ok(job) => job,
            Err(e) => {
                let _ = child.kill();
                return Err(e);
            }
        };
        let stdin = child.stdin.take().ok_or("netd stdin missing")?;
        let stdout = child.stdout.take().ok_or("netd stdout missing")?;
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        {
            let pending = Arc::clone(&pending);
            let alive = Arc::clone(&alive);
            std::thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    let Ok(line) = line else { break };
                    let Ok(msg) = serde_json::from_str::<serde_json::Value>(&line) else {
                        continue;
                    };
                    let Some(id) = msg.get("id").and_then(|v| v.as_u64()) else {
                        continue;
                    };
                    let result = if let Some(err) = msg.get("error") {
                        Err(err
                            .get("message")
                            .and_then(|m| m.as_str())
                            .unwrap_or("netd error")
                            .to_string())
                    } else {
                        Ok(msg
                            .get("result")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null))
                    };
                    if let Ok(mut map) = pending.lock() {
                        if let Some(tx) = map.remove(&id) {
                            let _ = tx.send(result);
                        }
                    }
                }
                // Daemon stdout closed: it died. Fail every waiter.
                crate::audit!(error, "netd.exit");
                alive.store(false, Ordering::SeqCst);
                if let Ok(mut map) = pending.lock() {
                    for (_, tx) in map.drain() {
                        let _ = tx.send(Err("lobby-netd exited".to_string()));
                    }
                }
            });
        }
        Ok(Arc::new(NetdClient {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicU64::new(1),
            alive,
            #[cfg(windows)]
            job,
        }))
    }

    pub fn is_alive(&self) -> bool {
        if !self.alive.load(Ordering::SeqCst) {
            return false;
        }
        match self.child.lock() {
            Ok(mut child) => matches!(child.try_wait(), Ok(None)),
            Err(_) => false,
        }
    }

    pub fn call(
        &self,
        method: &str,
        params: serde_json::Value,
        timeout: Duration,
    ) -> Result<serde_json::Value, String> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err("lobby-netd exited".to_string());
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .map_err(|_| "netd pending poisoned".to_string())?
            .insert(id, tx);
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        {
            let mut stdin = self.stdin.lock().map_err(|_| "netd stdin poisoned")?;
            if writeln!(stdin, "{req}")
                .and_then(|()| stdin.flush())
                .is_err()
            {
                self.alive.store(false, Ordering::SeqCst);
                return Err("lobby-netd stdin closed".to_string());
            }
        }
        match rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(_) => {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&id);
                }
                Err(format!("lobby-netd {method} timed out"))
            }
        }
    }

    pub fn open_account(
        &self,
        id: &str,
        port: u16,
        token: &str,
        retry_ms: u32,
    ) -> Result<(), String> {
        self.call(
            "open_account",
            serde_json::json!({"id": id, "port": port, "token": token, "retry_ms": retry_ms}),
            Duration::from_millis(u64::from(retry_ms) + 10_000),
        )?;
        Ok(())
    }

    pub fn close_account(&self, id: &str) {
        let _ = self.call(
            "close_account",
            serde_json::json!({"id": id}),
            Duration::from_secs(5),
        );
    }

    /// `seq` is the host's monotonic route-intent sequence: netd
    /// drops a set_route whose sequence is older than the newest
    /// it applied, so racing route changes can never install in
    /// the wrong order (Gate C item 10).
    pub fn set_route(&self, id: &str, route: &RouteConfig, seq: u64) -> Result<String, String> {
        let result = self.call(
            "set_route",
            serde_json::json!({"id": id, "route": route, "seq": seq}),
            Duration::from_secs(10),
        )?;
        Ok(result
            .get("state")
            .and_then(|s| s.as_str())
            .unwrap_or("standby")
            .to_string())
    }

    pub fn status(&self) -> Result<Vec<AccountStatus>, String> {
        let result = self.call("status", serde_json::json!({}), Duration::from_secs(5))?;
        let parsed: StatusResult =
            serde_json::from_value(result).map_err(|e| format!("netd status parse: {e}"))?;
        Ok(parsed.accounts)
    }
}

/// 256-bit account token, hex encoded. Generated per app launch and
/// held only in host memory; a netd restart within the session
/// re-opens accounts with the same token so live webviews keep
/// working. The token never reaches disk or logs.
pub fn generate_token() -> String {
    let mut buf = [0u8; 32];
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Security::Cryptography::*;
        let status = BCryptGenRandom(None, &mut buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
        assert!(status.is_ok(), "BCryptGenRandom failed");
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut buf))
            .expect("read /dev/urandom");
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct() -> RouteConfig {
        RouteConfig {
            kind: "direct".to_string(),
            addr: None,
            username: None,
            password: None,
            proton: false,
            wg: None,
        }
    }

    #[test]
    fn respawn_never_applies_stale_snapshot_route() {
        // Snapshot says Direct at seq 5; intent recorded during
        // the respawn closed the route at seq 6. The closed
        // intent is applied, Direct never reaches the new daemon.
        let (route, seq) = respawn_route((direct(), 5), Some((RouteConfig::closed(), 6)));
        assert_eq!(route.kind, "closed");
        assert_eq!(seq, 6);
        // Snapshot still current: applied as-is.
        let (route, seq) = respawn_route((direct(), 5), Some((direct(), 5)));
        assert_eq!(route.kind, "direct");
        assert_eq!(seq, 5);
        // Character gone during respawn: closed, never snapshot.
        let (route, seq) = respawn_route((direct(), 5), None);
        assert_eq!(route.kind, "closed");
        assert_eq!(seq, 5);
        // Current sequence predating the snapshot is not trusted.
        let (route, seq) = respawn_route((direct(), 5), Some((direct(), 4)));
        assert_eq!(route.kind, "closed");
        assert_eq!(seq, 5);
    }

    #[test]
    fn respawn_sweep_covers_characters_added_during_respawn() {
        let synced: std::collections::HashSet<String> =
            ["c-1".to_string(), "c-2".to_string()].into_iter().collect();
        // c-3 was added while the respawn sync ran.
        assert_eq!(
            respawn_missing(["c-1", "c-2", "c-3"].into_iter(), &synced),
            vec!["c-3".to_string()]
        );
        assert!(respawn_missing(["c-1", "c-2"].into_iter(), &synced).is_empty());
    }
}
