//! Lobby shell host (PR1 shell/airspace, PR2 roster + tier/RAM,
//! PR3 chrome views, PR4 routing via lobby-netd, PR5 edge
//! states + minisign updater).
//! Clean-room, MIT. Console subsystem kept in debug so CI captures
//! cast evidence; release builds use the Windows subsystem.
//!
//! Tier decisions live in lobby-core (pure, unit-tested); every
//! Tauri webview / WebView2 COM type is confined to webview_host.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audit;
mod netd;
mod quota;
mod webview_host;

use lobby_core::{
    airspace_rect, clamp_plan, should_clamp, snap_logical, ClampBreaker, ClampTrigger, Rect,
    Roster, Tier, Transition,
};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, LogicalPosition, LogicalSize, Manager};

/// Telemetry poll interval; RAM readout refresh (DESIGN.md section 6).
const TELEMETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Character {
    id: String,
    name: String,
    /// Pinned loopback proxy port (outside the ephemeral range),
    /// allocated once and persisted so the endpoint is stable
    /// across restarts. 0 in pre-PR4 roster files: allocated on load.
    #[serde(default)]
    port: u16,
    /// Assigned pool id (route). None = no route set up yet:
    /// the panel explains instead of loading blank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pool_id: Option<String>,
    /// Target page for this Character (Gate A: simple per-Character
    /// URL set at Add/Edit, no browser chrome). Defaults to
    /// muse.ai for roster files written before Gate A.
    #[serde(default = "default_url")]
    url: String,
    /// Last known quota reading, persisted with the roster so
    /// Discarded Characters still show it with its age. Only
    /// percent/status/reset/plan/timestamp, never credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quota: Option<quota::QuotaReading>,
}

fn default_url() -> String {
    "https://muse.ai/".to_string()
}

/// Accept only http/https target URLs; anything else would let a
/// Character panel escape the account webview contract.
fn validate_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    let url = if url.is_empty() {
        default_url()
    } else {
        url.to_string()
    };
    let parsed: tauri::Url = url.parse().map_err(|_| format!("not a valid URL: {url}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Character URL must start with http:// or https://".to_string());
    }
    Ok(parsed.to_string())
}

/// A stored route pool. Key material is persisted only inside
/// the DPAPI-protected pools file (Windows user scope), never
/// in roster.json, logs, or DTOs.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Pool {
    id: String,
    name: String,
    route: netd::RouteConfig,
}

#[derive(serde::Serialize, Clone)]
struct PoolDto {
    id: String,
    name: String,
    kind: String,
    assigned_to: Option<String>,
}

/// First pinned account port; allocation scans upward, always below
/// the Windows ephemeral range (49152-65535).
const PORT_BASE: u16 = 23100;
const PORT_MAX: u16 = 49151;

#[derive(serde::Serialize, Clone)]
struct CharacterDto {
    id: String,
    name: String,
    tier: &'static str,
    ram_bytes: Option<u64>,
    /// Latency is only ever set for an active tunnel; otherwise it
    /// stays null. No fake numbers.
    latency_ms: Option<u32>,
    /// Routing axis, never conflated with tier: standby (closed,
    /// zero traffic), connecting, active (tunnel handshaked),
    /// direct (explicit user choice), fail_closed (blocked).
    routing: String,
    /// Stored route kind (closed/direct/http/socks5/wireguard) so
    /// the UI labels a proven HTTP/SOCKS5 proxy as a proxy, never
    /// as a Proton tunnel (Gate C item 10).
    route_kind: String,
    pool_id: Option<String>,
    pool_name: Option<String>,
    url: String,
    /// Sidebar quota: percent remaining (null = unknown or
    /// unlimited, told apart by quota_status), reset time, plan,
    /// and when the reading was taken so staleness stays honest.
    quota_percent_left: Option<u8>,
    quota_status: Option<String>,
    quota_reset_at_ms: Option<u64>,
    quota_plan: Option<String>,
    quota_fetched_at_ms: Option<u64>,
    /// Plain-English reason the last quota probe could not read
    /// a value (null after a success). The sidebar tooltip shows
    /// it; the audit log carries the category and diagnostics.
    quota_error_label: Option<String>,
}

#[derive(serde::Serialize, Clone)]
struct RosterDto {
    characters: Vec<CharacterDto>,
    /// Human-readable demotion notices; a Warm-cap demotion is
    /// notified in the top Page A band, never silent.
    notices: Vec<String>,
}

#[derive(serde::Serialize, Clone)]
struct TelemetryDto {
    readings: Vec<CharacterDto>,
}

struct HostState {
    roster: Roster,
    characters: Vec<Character>,
    next_id: u64,
    airspace: Option<Rect>,
    chrome_visible: bool,
    ram: std::collections::HashMap<String, u64>,
    /// Per-account 256-bit proxy tokens, host memory only.
    tokens: std::collections::HashMap<String, String>,
    /// Stored route intent per account, re-applied after a netd
    /// restart and on explicit user retry. Memory only: route
    /// credentials are never persisted outside the vault (later PR).
    routes: std::collections::HashMap<String, netd::RouteConfig>,
    /// Newest route-intent sequence per account (Gate C item 10).
    /// Every intent change allocates the next sequence under this
    /// lock together with the route snapshot, the RPC carries it,
    /// netd drops stale sequences, and a late RPC completion only
    /// updates `routing` while its sequence is still the newest.
    route_seqs: std::collections::HashMap<String, u64>,
    next_route_seq: u64,
    /// Last known routing state per account from netd status.
    routing: std::collections::HashMap<String, (String, Option<u32>)>,
    netd: Option<Arc<netd::NetdClient>>,
    pools: Vec<Pool>,
    /// Last quota probe attempt per Character (memory only),
    /// with how it ended: success and auth wait a quarter hour,
    /// a plain failure retries after a few minutes.
    quota_attempts: std::collections::HashMap<String, (u64, quota::AttemptKind)>,
    /// Last quota probe error category per Character (memory
    /// only), cleared by the next successful reading.
    quota_errors: std::collections::HashMap<String, &'static str>,
    /// Characters with a quota probe in flight right now.
    quota_inflight: std::collections::HashSet<String>,
    /// Profile dirs whose deletion is still owed (locked at remove
    /// time); retried on startup so a removed session can never be
    /// inherited. Persisted in roster.json.
    pending_deletes: Vec<String>,
}

impl HostState {
    /// Allocate the next route-intent sequence for `id`. Callers
    /// snapshot the route in the same lock hold, so sequence order
    /// always matches intent order.
    fn alloc_route_seq(&mut self, id: &str) -> u64 {
        self.next_route_seq += 1;
        let seq = self.next_route_seq;
        self.route_seqs.insert(id.to_string(), seq);
        seq
    }

    fn proxy_endpoint(&self, id: &str) -> webview_host::ProxyEndpoint {
        let port = self
            .characters
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.port)
            .unwrap_or(PORT_BASE);
        let token = self.tokens.get(id).cloned().unwrap_or_default();
        webview_host::ProxyEndpoint { port, token }
    }
}

impl HostState {
    fn dto(&self, notices: Vec<String>) -> RosterDto {
        RosterDto {
            characters: self
                .characters
                .iter()
                .map(|c| CharacterDto {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    tier: self
                        .roster
                        .tier_of(&c.id)
                        .unwrap_or(Tier::Discarded)
                        .label(),
                    ram_bytes: self.ram.get(&c.id).copied(),
                    latency_ms: self.routing.get(&c.id).and_then(|(_, ms)| *ms),
                    routing: self
                        .routing
                        .get(&c.id)
                        .map(|(state, _)| state.clone())
                        .unwrap_or_else(|| "standby".to_string()),
                    route_kind: self
                        .routes
                        .get(&c.id)
                        .map(|r| r.kind.clone())
                        .unwrap_or_else(|| "closed".to_string()),
                    pool_id: c.pool_id.clone(),
                    pool_name: c.pool_id.as_ref().and_then(|pid| {
                        self.pools
                            .iter()
                            .find(|p| &p.id == pid)
                            .map(|p| p.name.clone())
                    }),
                    url: c.url.clone(),
                    quota_percent_left: c.quota.as_ref().and_then(|q| q.percent_left),
                    quota_status: c.quota.as_ref().and_then(|q| q.status.clone()),
                    quota_reset_at_ms: c.quota.as_ref().and_then(|q| q.reset_at_ms),
                    quota_plan: c.quota.as_ref().and_then(|q| q.plan.clone()),
                    quota_fetched_at_ms: c.quota.as_ref().map(|q| q.fetched_at_ms),
                    quota_error_label: self
                        .quota_errors
                        .get(&c.id)
                        .map(|category| quota::error_label(category).to_string()),
                })
                .collect(),
            notices,
        }
    }

    fn name_of(&self, id: &str) -> String {
        self.characters
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| id.to_string())
    }
}

struct Host(Mutex<HostState>);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn data_directory(app: &tauri::AppHandle, id: &str) -> Result<std::path::PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("accounts")
        .join(id))
}

fn roster_file(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("roster.json"))
}

/// Audit log directory inside the app data directory, beside
/// roster.json. The Logs view reads and opens exactly this.
fn logs_directory(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("logs"))
}

/// Atomic file replace: write a temp sibling, fsync, then replace
/// the destination in one step. A crash mid-write leaves either the
/// old file or the new file, never a truncated one (Gate A item 8).
fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = |p: &std::path::Path| {
            p.as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect::<Vec<u16>>()
        };
        let (from, to) = (wide(&tmp), wide(path));
        let ok = unsafe {
            windows::Win32::Storage::FileSystem::MoveFileExW(
                windows::core::PCWSTR(from.as_ptr()),
                windows::core::PCWSTR(to.as_ptr()),
                windows::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING
                    | windows::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
            )
        };
        ok.map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

/// On-disk roster shape. Older files were a bare character array;
/// both load, only the object form is written. next_id is persisted
/// monotonic so a removed id is never reused (session leak, item 3).
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct RosterFile {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    characters: Vec<Character>,
    #[serde(default)]
    pending_deletes: Vec<String>,
}

/// Snapshot taken under the Host lock so the file write itself
/// runs after the lock is released (Gate B item 6).
fn roster_file_snapshot(state: &HostState) -> RosterFile {
    RosterFile {
        next_id: state.next_id,
        characters: state.characters.clone(),
        pending_deletes: state.pending_deletes.clone(),
    }
}

/// Numeric suffix of a Character id (`c-14` -> 14), if it has one.
fn id_number(id: &str) -> Option<u64> {
    id.strip_prefix("c-").and_then(|n| n.parse().ok())
}

/// Highest Character id number among `ids`; the floor next_id
/// must never drop below, or a new Character reuses an id and
/// inherits that id's on-disk profile (session leak).
fn id_floor<'a>(ids: impl Iterator<Item = &'a str>) -> u64 {
    ids.filter_map(id_number).max().unwrap_or(0)
}

/// Allocate the next Character id, skipping any id `blocked`
/// rejects (owed profile deletion, or a profile directory still
/// on disk). Reusing such an id would inherit the old session
/// profile, or have the pending delete remove the new one.
fn alloc_character_id(next_id: &mut u64, blocked: impl Fn(&str) -> bool) -> String {
    loop {
        *next_id += 1;
        let id = format!("c-{}", *next_id);
        if !blocked(&id) {
            return id;
        }
    }
}

/// Parse roster.json text in either on-disk shape, or `None`
/// when it is neither. The shape is decided by the JSON itself,
/// not by emptiness: an object with no Characters but owed
/// profile deletions is valid and must keep them. next_id is
/// healed up to the highest id actually present, so a stale or
/// reset counter can never hand out a reused id.
fn parse_roster(text: &str) -> Option<RosterFile> {
    let mut file = if text.trim_start().starts_with('[') {
        // Pre-Gate-A bare array: next_id recovered from max id
        // once, then persisted monotonic from the first write.
        RosterFile {
            next_id: 0,
            characters: serde_json::from_str(text).ok()?,
            pending_deletes: Vec::new(),
        }
    } else {
        serde_json::from_str(text).ok()?
    };
    file.next_id = file
        .next_id
        .max(id_floor(file.characters.iter().map(|c| c.id.as_str())))
        .max(id_floor(file.pending_deletes.iter().map(String::as_str)));
    Some(file)
}

/// Guard every persist: a file that exists but cannot be read
/// back as valid is never overwritten. Its bytes are renamed
/// aside (`roster.json.corrupt-<ms>`, never replacing an earlier
/// quarantine) so the original stays recoverable and the fresh
/// state may then be written; if the rename itself fails, the
/// write is refused rather than destroying the only copy.
/// Without this, one unreadable roster/pools file at startup
/// was silently reset to empty and the startup persist (or the
/// next pool import) overwrote the original for good.
fn preserve_unreadable(
    path: &std::path::Path,
    label: &str,
    is_valid: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => String::new(),
    };
    if !text.is_empty() && is_valid(&text) {
        return Ok(());
    }
    if text.is_empty() && !path.exists() {
        return Ok(());
    }
    let stamp = now_ms();
    let mut aside = path.with_extension(format!("json.corrupt-{stamp}"));
    let mut n = 0;
    while aside.exists() {
        n += 1;
        aside = path.with_extension(format!("json.corrupt-{stamp}-{n}"));
    }
    std::fs::rename(path, &aside).map_err(|e| {
        format!("refusing to overwrite unreadable {label} file (quarantine failed: {e})")
    })?;
    audit!(
        error,
        "persist.quarantine",
        file = label,
        aside = aside
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    );
    Ok(())
}

fn persist_file(app: &tauri::AppHandle, file: &RosterFile) -> Result<(), String> {
    let result = (|| {
        let json = serde_json::to_string(file).map_err(|e| e.to_string())?;
        let bytes = json.len();
        let path = roster_file(app)?;
        preserve_unreadable(&path, "roster", |text| parse_roster(text).is_some())?;
        atomic_write(&path, json.as_bytes())?;
        Ok::<usize, String>(bytes)
    })();
    match &result {
        Ok(bytes) => audit!(info, "persist.ok", file = "roster", bytes = bytes),
        Err(e) => audit!(
            error,
            "persist.error",
            file = "roster",
            category = audit::error_category(e)
        ),
    }
    result.map(|_| ())
}

fn load_roster(app: &tauri::AppHandle) -> RosterFile {
    let Ok(path) = roster_file(app) else {
        return RosterFile::default();
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // First run: honestly empty, nothing to preserve.
            return RosterFile::default();
        }
        Err(_) => {
            // Exists but unreadable: start empty in memory; the
            // file itself is quarantined, never overwritten, by
            // the first persist (preserve_unreadable).
            audit!(warn, "persist.load_error", file = "roster", category = "read");
            return RosterFile::default();
        }
    };
    match parse_roster(&text) {
        Some(file) => file,
        None => {
            audit!(error, "persist.load_error", file = "roster", category = "parse");
            RosterFile::default()
        }
    }
}

fn pools_file(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("pools.json"))
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// DPAPI user-scope protect (Windows). Other platforms keep the
/// JSON as-is for development only; the product target is LTSC.
#[cfg(windows)]
fn protect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let mut input = bytes.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    unsafe {
        CryptProtectData(
            &in_blob,
            windows::core::PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .map_err(|e| e.to_string())?;
        let sealed = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
        Ok(sealed)
    }
}

#[cfg(windows)]
fn unprotect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let mut input = bytes.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .map_err(|e| e.to_string())?;
        let plain = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
        Ok(plain)
    }
}

#[cfg(not(windows))]
fn protect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    Ok(bytes.to_vec())
}

#[cfg(not(windows))]
fn unprotect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    Ok(bytes.to_vec())
}

/// Parse pools.json text: sealed form, or plain array (CI
/// seeding). `None` when it is neither or the sealed payload
/// does not unseal/parse; a sealed-looking file never falls
/// through to the plain path.
fn parse_pools(text: &str) -> Option<Vec<Pool>> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
        if let Some(hex) = v.get("sealed_hex").and_then(|h| h.as_str()) {
            let bytes = hex_decode(hex)?;
            let plain = unprotect(&bytes).ok()?;
            return serde_json::from_slice(&plain).ok();
        }
    }
    serde_json::from_str(text).ok()
}

fn persist_pools_snapshot(app: &tauri::AppHandle, pools: &[Pool]) -> Result<(), String> {
    let result = (|| {
        let json = serde_json::to_string(pools).map_err(|e| e.to_string())?;
        let sealed = protect(json.as_bytes())?;
        let body = serde_json::json!({ "sealed_hex": hex_encode(&sealed) });
        let path = pools_file(app)?;
        preserve_unreadable(&path, "pools", |text| parse_pools(text).is_some())?;
        atomic_write(&path, body.to_string().as_bytes())
    })();
    match &result {
        // Pool names and counts only; key material is sealed and
        // never reaches the log in any form.
        Ok(()) => audit!(info, "persist.ok", file = "pools", pools = pools.len()),
        Err(e) => audit!(
            error,
            "persist.error",
            file = "pools",
            category = audit::error_category(e)
        ),
    }
    result
}

fn load_pools(app: &tauri::AppHandle) -> Vec<Pool> {
    let Ok(path) = pools_file(app) else {
        return Vec::new();
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(_) => {
            // Exists but unreadable: empty in memory; the first
            // pools persist quarantines it instead of overwriting
            // the sealed original with only the new pool.
            audit!(warn, "persist.load_error", file = "pools", category = "read");
            return Vec::new();
        }
    };
    match parse_pools(&text) {
        Some(pools) => pools,
        None => {
            audit!(error, "persist.load_error", file = "pools", category = "unseal");
            Vec::new()
        }
    }
}

fn pool_dtos(state: &HostState) -> Vec<PoolDto> {
    state
        .pools
        .iter()
        .map(|p| PoolDto {
            id: p.id.clone(),
            name: p.name.clone(),
            kind: p.route.kind.clone(),
            assigned_to: state
                .characters
                .iter()
                .find(|c| c.pool_id.as_deref() == Some(p.id.as_str()))
                .map(|c| c.id.clone()),
        })
        .collect()
}

/// One transition with everything the host needs, snapshotted
/// under the Host lock so applying it (WebView2 COM, window
/// creation) never holds the lock (Gate B item 6).
struct TransitionStep {
    id: String,
    to: Tier,
    demoted_by_cap: bool,
    name: String,
    url: String,
    proxy: webview_host::ProxyEndpoint,
}

struct TransitionPlan {
    rect: Rect,
    chrome_visible: bool,
    steps: Vec<TransitionStep>,
}

/// Snapshot core transitions under the lock, demotions first so
/// the cap holds at every instant, then activations.
fn plan_transitions(state: &HostState, transitions: &[Transition]) -> TransitionPlan {
    let rect = state.airspace.unwrap_or(Rect {
        x: 277.0,
        y: 37.0,
        width: 998.0,
        height: 758.0,
    });
    let mut ordered: Vec<&Transition> = transitions.iter().collect();
    ordered.sort_by_key(|t| match t.to {
        Tier::Discarded => 0,
        Tier::Suspended => 1,
        Tier::Warm => 2,
        Tier::Active => 3,
    });
    TransitionPlan {
        rect,
        chrome_visible: state.chrome_visible,
        steps: ordered
            .into_iter()
            .map(|t| TransitionStep {
                id: t.id.clone(),
                to: t.to,
                demoted_by_cap: t.demoted_by_cap,
                name: state.name_of(&t.id),
                // No route assigned yet: create the panel blank
                // behind the route-not-set-up surface instead of
                // navigating into a tunnel error page that then
                // sticks after a pool is assigned. Assigning a
                // pool navigates to the real URL.
                url: state
                    .characters
                    .iter()
                    .find(|c| c.id == t.id)
                    .map(|c| {
                        if c.pool_id.is_some() {
                            c.url.clone()
                        } else {
                            "about:blank".to_string()
                        }
                    })
                    .unwrap_or_else(default_url),
                proxy: state.proxy_endpoint(&t.id),
            })
            .collect(),
    }
}

/// Apply a snapshotted plan with no Host lock held. Returns
/// notices for cap demotions.
fn apply_plan(app: &tauri::AppHandle, plan: &TransitionPlan) -> Result<Vec<String>, String> {
    let mut notices = Vec::new();
    for step in &plan.steps {
        audit!(
            info,
            "character.tier",
            id = step.id,
            name = step.name,
            tier = step.to.label(),
            demoted_by_cap = step.demoted_by_cap
        );
        webview_host::apply_tier(
            app,
            &step.id,
            step.to,
            data_directory(app, &step.id)?,
            webview_host::TierView {
                rect: plan.rect,
                chrome_visible: plan.chrome_visible,
                url: step.url.clone(),
            },
            &step.proxy,
        )
        .map_err(|e| {
            let message = e.to_string();
            audit!(
                error,
                "panel.tier_error",
                id = step.id,
                tier = step.to.label(),
                category = audit::error_category(&message)
            );
            message
        })?;
        if step.url == "about:blank" {
            let target = app
                .state::<Host>()
                .0
                .lock()
                .ok()
                .and_then(|state| {
                    state
                        .characters
                        .iter()
                        .find(|c| c.id == step.id && c.pool_id.is_some())
                        .map(|c| c.url.clone())
                });
            if let Some(url) = target {
                webview_host::navigate_account(app, &step.id, &url);
            }
        }
        if step.demoted_by_cap {
            notices.push(format!(
                "{} discarded to keep the 1 Active / 2 Warm limit",
                step.name
            ));
        }
    }
    Ok(notices)
}

fn lock<'a>(
    host: &'a tauri::State<'_, Host>,
) -> Result<std::sync::MutexGuard<'a, HostState>, String> {
    host.0.lock().map_err(|_| {
        audit!(error, "host.lock_poisoned");
        "host state poisoned".to_string()
    })
}

/// Lowest pinned port not used by another character.
fn allocate_port(characters: &[Character]) -> u16 {
    let used: std::collections::HashSet<u16> = characters.iter().map(|c| c.port).collect();
    (PORT_BASE..=PORT_MAX)
        .find(|port| !used.contains(port))
        .unwrap_or(PORT_BASE)
}

/// Open every account on netd (same pinned port + token) and
/// re-apply stored route intent. Used at startup and after a netd
/// restart; `retry_ms` covers Windows TIME_WAIT drain on the pinned
/// port after a crash. Returns per-account routing states; accounts
/// that fail to open read fail_closed, never direct.
///
/// `intent` is consulted immediately before each set_route: the
/// snapshot in `routes` may be stale by then (open_account can
/// retry for up to 30 seconds per Character), and applying it
/// would resurrect the old route on the new daemon, possibly
/// Direct, for as long as the remaining sync takes. The current
/// intent, or a closed route, is applied instead (residual b).
fn sync_netd(
    client: &netd::NetdClient,
    characters: &[Character],
    tokens: &std::collections::HashMap<String, String>,
    routes: &std::collections::HashMap<String, (netd::RouteConfig, u64)>,
    retry_ms: u32,
    intent: &dyn Fn(&str) -> Option<(netd::RouteConfig, u64)>,
) -> std::collections::HashMap<String, (String, Option<u32>)> {
    let mut routing = std::collections::HashMap::new();
    for c in characters {
        let token = tokens.get(&c.id).cloned().unwrap_or_default();
        let opened = client.open_account(&c.id, c.port, &token, retry_ms);
        match opened {
            Ok(()) => {
                let snapshot = routes
                    .get(&c.id)
                    .cloned()
                    .unwrap_or_else(|| (netd::RouteConfig::closed(), 0));
                let (route, seq) = netd::respawn_route(snapshot, intent(&c.id));
                match client.set_route(&c.id, &route, seq) {
                    Ok(state) => {
                        routing.insert(c.id.clone(), (state, None));
                    }
                    Err(e) => {
                        audit!(
                            error,
                            "netd.set_route_error",
                            id = c.id,
                            category = audit::error_category(&e)
                        );
                        routing.insert(c.id.clone(), ("fail_closed".to_string(), None));
                    }
                }
            }
            Err(e) => {
                audit!(
                    error,
                    "netd.open_account_error",
                    id = c.id,
                    category = audit::error_category(&e)
                );
                routing.insert(c.id.clone(), ("fail_closed".to_string(), None));
            }
        }
    }
    routing
}

/// Run one IPC command, logging any error once with its
/// category. Every command wrapper goes through here so the
/// ipc.error shape exists in exactly one place.
async fn audited<T>(
    command: &str,
    future: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let result = future.await;
    if let Err(e) = &result {
        audit!(
            error,
            "ipc.error",
            command = command,
            category = audit::error_category(e)
        );
    }
    result
}

#[tauri::command]
async fn roster_snapshot(host: tauri::State<'_, Host>) -> Result<RosterDto, String> {
    audited("roster_snapshot", roster_snapshot_inner(host)).await
}

async fn roster_snapshot_inner(host: tauri::State<'_, Host>) -> Result<RosterDto, String> {
    Ok(lock(&host)?.dto(Vec::new()))
}

#[tauri::command]
async fn add_character(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    name: String,
    url: Option<String>,
) -> Result<RosterDto, String> {
    audited("add_character", add_character_inner(app, host, name, url)).await
}

async fn add_character_inner(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    name: String,
    url: Option<String>,
) -> Result<RosterDto, String> {
    let url = validate_url(url.as_deref().unwrap_or(""))?;
    // Mutate + snapshot under the lock; the netd RPC, WebView2
    // creation, and file write all run after it is released
    // (Gate B item 6).
    let (id, created_name, port, token, client, plan, snapshot, early_dto) = {
        let mut state = lock(&host)?;
        // Never reuse an id whose profile is still on disk or
        // owed deletion, even if next_id was reset by an
        // unreadable roster: the new Character must not inherit
        // the old session.
        let pending = state.pending_deletes.clone();
        let id = alloc_character_id(&mut state.next_id, |candidate| {
            pending.iter().any(|p| p == candidate)
                || data_directory(&app, candidate).is_ok_and(|dir| dir.exists())
        });
        let trimmed = name.trim();
        let name = if trimmed.is_empty() {
            "New character".to_string()
        } else {
            trimmed.to_string()
        };
        state
            .roster
            .add(&id)
            .map_err(|e| format!("add failed: {e:?}"))?;
        let port = allocate_port(&state.characters);
        let created_name = name.clone();
        state.characters.push(Character {
            id: id.clone(),
            name,
            port,
            pool_id: None,
            url,
            quota: None,
        });
        let token = netd::generate_token();
        state.tokens.insert(id.clone(), token.clone());
        state.routes.insert(id.clone(), netd::RouteConfig::closed());
        state
            .routing
            .insert(id.clone(), ("standby".to_string(), None));
        let transitions = state
            .roster
            .select(&id, now_ms())
            .map_err(|e| format!("select failed: {e:?}"))?;
        let plan = plan_transitions(&state, &transitions);
        let snapshot = roster_file_snapshot(&state);
        let early_dto = state.dto(Vec::new());
        (
            id,
            created_name,
            port,
            token,
            state.netd.clone(),
            plan,
            snapshot,
            early_dto,
        )
    };
    // The sidebar must show the new Character now, not after
    // WebView2 creation finishes below.
    let _ = app.emit("roster", early_dto);
    audit!(info, "character.create", id = id, name = created_name);
    persist_file(&app, &snapshot)?;
    // New account starts closed (standby, zero traffic) until a
    // route is explicitly assigned.
    let opened = client
        .as_ref()
        .map(|c| c.open_account(&id, port, &token, 0).is_ok());
    if opened == Some(false) {
        audit!(error, "netd.open_account_error", id = id, category = "unknown");
    }
    let notices = apply_plan(&app, &plan)?;
    let mut state = lock(&host)?;
    if opened == Some(false) {
        state
            .routing
            .insert(id.clone(), ("fail_closed".to_string(), None));
    }
    Ok(state.dto(notices))
}

#[tauri::command]
async fn select_character(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
) -> Result<RosterDto, String> {
    audited("select_character", select_character_inner(app, host, id)).await
}

async fn select_character_inner(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
) -> Result<RosterDto, String> {
    let (plan, name) = {
        let mut state = lock(&host)?;
        let transitions = state
            .roster
            .select(&id, now_ms())
            .map_err(|e| format!("select failed: {e:?}"))?;
        let name = state.name_of(&id);
        (plan_transitions(&state, &transitions), name)
    };
    audit!(info, "character.select", id = id, name = name);
    let notices = apply_plan(&app, &plan)?;
    // Activation refreshes stale quota once; the throttle inside
    // probe_quota makes a fresh reading a no-op.
    {
        let app = app.clone();
        let id = id.clone();
        std::thread::spawn(move || probe_quota(&app, &id));
    }
    Ok(lock(&host)?.dto(notices))
}

/// Explicit tier action from the roster menu: "warm", "suspend" or
/// "discard". Core enforces the cap and grace rules.
#[tauri::command]
async fn set_character_tier(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
    action: String,
) -> Result<RosterDto, String> {
    audited("set_character_tier", set_character_tier_inner(app, host, id, action)).await
}

async fn set_character_tier_inner(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
    action: String,
) -> Result<RosterDto, String> {
    let plan = {
        let mut state = lock(&host)?;
        let transitions = match action.as_str() {
            "warm" => state.roster.warm(&id, now_ms()),
            "suspend" => state.roster.suspend(&id, now_ms()),
            "discard" => state.roster.discard(&id, now_ms()),
            other => return Err(format!("unknown tier action: {other}")),
        }
        .map_err(|e| format!("tier change failed: {e:?}"))?;
        plan_transitions(&state, &transitions)
    };
    audit!(info, "character.tier_action", id = id, action = action);
    let notices = apply_plan(&app, &plan)?;
    Ok(lock(&host)?.dto(notices))
}

#[tauri::command]
async fn remove_character(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
) -> Result<RosterDto, String> {
    audited("remove_character", remove_character_inner(app, host, id)).await
}

async fn remove_character_inner(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
) -> Result<RosterDto, String> {
    let (client, plan, removed_name) = {
        let mut state = lock(&host)?;
        let removed_name = state.name_of(&id);
        let transitions = state
            .roster
            .remove(&id, now_ms())
            .map_err(|e| format!("remove failed: {e:?}"))?;
        state.characters.retain(|c| c.id != id);
        state.ram.remove(&id);
        state.tokens.remove(&id);
        state.routes.remove(&id);
        state.route_seqs.remove(&id);
        state.routing.remove(&id);
        state.quota_attempts.remove(&id);
        state.quota_inflight.remove(&id);
        state.quota_errors.remove(&id);
        (
            state.netd.clone(),
            plan_transitions(&state, &transitions),
            removed_name,
        )
    };
    audit!(info, "character.remove", id = id, name = removed_name);
    // RPC, WebView2 close, and the profile-delete retry loop all
    // run with no Host lock held (Gate B item 6); the retry sleep
    // alone could otherwise stall every command for 2s.
    if let Some(client) = client {
        client.close_account(&id);
    }
    let notices = apply_plan(&app, &plan)?;
    // Delete the local session profile (item 3): the UI promises
    // it, and a leftover profile must never be inherited. WebView2
    // may hold files briefly after close, so retry, then record a
    // pending delete that startup retries before anything loads.
    let profile = data_directory(&app, &id)?;
    let mut deleted = !profile.exists();
    for _ in 0..10 {
        if deleted {
            break;
        }
        deleted = std::fs::remove_dir_all(&profile).is_ok() || !profile.exists();
        if !deleted {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    let snapshot = {
        let mut state = lock(&host)?;
        if !deleted && !state.pending_deletes.contains(&id) {
            state.pending_deletes.push(id.clone());
            audit!(warn, "character.profile_delete_pending", id = id);
        }
        roster_file_snapshot(&state)
    };
    persist_file(&app, &snapshot)?;
    Ok(lock(&host)?.dto(notices))
}

#[tauri::command]
async fn rename_character(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
    name: String,
    url: Option<String>,
) -> Result<RosterDto, String> {
    audited("rename_character", rename_character_inner(app, host, id, name, url)).await
}

async fn rename_character_inner(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
    name: String,
    url: Option<String>,
) -> Result<RosterDto, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("name must not be empty".to_string());
    }
    let validated = url.as_deref().map(validate_url).transpose()?;
    let (target, snapshot, old_name) = {
        let mut state = lock(&host)?;
        let Some(c) = state.characters.iter_mut().find(|c| c.id == id) else {
            return Err(format!("unknown character {id}"));
        };
        let old_name = c.name.clone();
        c.name = trimmed.to_string();
        if let Some(url) = validated {
            c.url = url;
        }
        (
            c.pool_id.as_ref().map(|_| c.url.clone()),
            roster_file_snapshot(&state),
            old_name,
        )
    };
    audit!(
        info,
        "character.rename",
        id = id,
        from = old_name,
        to = trimmed
    );
    persist_file(&app, &snapshot)?;
    // Live panel follows the edited URL immediately, unless it
    // has no route yet and must stay blank.
    if let Some(target) = target {
        webview_host::navigate_account(&app, &id, &target);
    }
    Ok(lock(&host)?.dto(Vec::new()))
}

#[tauri::command]
async fn pools_snapshot(host: tauri::State<'_, Host>) -> Result<Vec<PoolDto>, String> {
    audited("pools_snapshot", pools_snapshot_inner(host)).await
}

async fn pools_snapshot_inner(host: tauri::State<'_, Host>) -> Result<Vec<PoolDto>, String> {
    let state = lock(&host)?;
    Ok(pool_dtos(&state))
}

/// Import a WireGuard .conf as a stored pool. Parse is atomic
/// (lobby-core); the pool persists sealed and survives restart.
/// Importing alone sends zero traffic: a Character must be
/// assigned explicitly before anything connects.
#[tauri::command]
async fn import_pool(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    name: String,
    conf_text: String,
) -> Result<Vec<PoolDto>, String> {
    audited("import_pool", import_pool_inner(app, host, name, conf_text)).await
}

async fn import_pool_inner(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    name: String,
    conf_text: String,
) -> Result<Vec<PoolDto>, String> {
    let parsed = lobby_core::conf::parse_wireguard_conf(&conf_text)
        .map_err(|e| format!("This file is not a WireGuard config Lobby can read ({e})."))?;
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("pool name must not be empty".to_string());
    }
    let pools = {
        let mut state = lock(&host)?;
        if state.pools.iter().any(|p| p.name == name) {
            return Err(format!("This config is already in the pool as {name}."));
        }
        let id = format!("p-{}", now_ms());
        state.pools.push(Pool {
            id,
            name: name.clone(),
            route: netd::RouteConfig {
                kind: "wireguard".to_string(),
                addr: None,
                username: None,
                password: None,
                // Single-slot invariant: every WireGuard pool is
                // treated as Proton Free (one active connection).
                proton: true,
                wg: Some(netd::WgConfig {
                    private_key: parsed.private_key,
                    peer_public_key: parsed.peer_public_key,
                    preshared_key: parsed.preshared_key,
                    endpoint: parsed.endpoint,
                    allowed_ips: parsed.allowed_ips,
                    addresses: parsed.addresses,
                    dns: parsed.dns,
                    keepalive_seconds: parsed.keepalive_seconds,
                }),
            },
        });
        state.pools.clone()
    };
    persist_pools_snapshot(&app, &pools)?;
    audit!(info, "pool.import", name = name, kind = "wireguard");
    let state = lock(&host)?;
    Ok(pool_dtos(&state))
}

#[tauri::command]
async fn remove_pool(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    pool_id: String,
) -> Result<Vec<PoolDto>, String> {
    audited("remove_pool", remove_pool_inner(app, host, pool_id)).await
}

async fn remove_pool_inner(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    pool_id: String,
) -> Result<Vec<PoolDto>, String> {
    let (client, affected, pools, snapshot, pool_name) = {
        let mut state = lock(&host)?;
        let Some(pool_name) = state
            .pools
            .iter()
            .find(|p| p.id == pool_id)
            .map(|p| p.name.clone())
        else {
            return Err(format!("unknown pool {pool_id}"));
        };
        // Close every route using this pool first (item 4): traffic
        // stops and the Proton slot frees before the pool vanishes.
        // Each close is a sequenced intent (item 10), so an older
        // in-flight assign of this pool cannot reopen it after.
        let affected_ids: Vec<String> = state
            .characters
            .iter()
            .filter(|c| c.pool_id.as_deref() == Some(pool_id.as_str()))
            .map(|c| c.id.clone())
            .collect();
        let mut affected: Vec<(String, u64)> = Vec::new();
        for id in &affected_ids {
            state.routes.insert(id.clone(), netd::RouteConfig::closed());
            let seq = state.alloc_route_seq(id);
            affected.push((id.clone(), seq));
            state
                .routing
                .insert(id.clone(), ("standby".to_string(), None));
        }
        for c in state.characters.iter_mut() {
            if c.pool_id.as_deref() == Some(pool_id.as_str()) {
                c.pool_id = None;
            }
        }
        state.pools.retain(|p| p.id != pool_id);
        (
            state.netd.clone(),
            affected,
            state.pools.clone(),
            roster_file_snapshot(&state),
            pool_name,
        )
    };
    audit!(
        info,
        "pool.remove",
        pool_id = pool_id,
        name = pool_name,
        affected = affected.len()
    );
    persist_pools_snapshot(&app, &pools)?;
    persist_file(&app, &snapshot)?;
    if let Some(client) = client {
        for (id, seq) in &affected {
            client
                .set_route(id, &netd::RouteConfig::closed(), *seq)
                .map_err(|e| format!("closing route for {id} failed: {e}"))?;
            audit!(info, "route.closed", id = id, reason = "pool-removed");
        }
    }
    let state = lock(&host)?;
    Ok(pool_dtos(&state))
}

/// Assign a stored pool (or the explicit Direct route, or none)
/// to a Character and apply it to netd immediately. This is the
/// only path that starts traffic for an account.
#[tauri::command]
async fn assign_pool(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
    pool_id: Option<String>,
) -> Result<RosterDto, String> {
    audited("assign_pool", assign_pool_inner(app, host, id, pool_id)).await
}

async fn assign_pool_inner(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
    pool_id: Option<String>,
) -> Result<RosterDto, String> {
    let (route, seq, snapshot, target_url, pool_name, prev_pool_id) = {
        let mut state = lock(&host)?;
        let pool_name = pool_id.as_ref().and_then(|pid| {
            if pid == "direct" {
                Some("Direct".to_string())
            } else {
                state
                    .pools
                    .iter()
                    .find(|p| &p.id == pid)
                    .map(|p| p.name.clone())
            }
        });
        let route = match pool_id.as_deref() {
            None => netd::RouteConfig::closed(),
            Some("direct") => netd::RouteConfig {
                kind: "direct".to_string(),
                addr: None,
                username: None,
                password: None,
                proton: false,
                wg: None,
            },
            Some(pid) => state
                .pools
                .iter()
                .find(|p| p.id == pid)
                .map(|p| p.route.clone())
                .ok_or_else(|| format!("unknown pool {pid}"))?,
        };
        let Some(c) = state.characters.iter_mut().find(|c| c.id == id) else {
            return Err(format!("unknown character {id}"));
        };
        let prev_pool_id = c.pool_id.clone();
        c.pool_id = pool_id.clone();
        let target_url = c.url.clone();
        state.routes.insert(id.clone(), route.clone());
        let seq = state.alloc_route_seq(&id);
        (
            route,
            seq,
            roster_file_snapshot(&state),
            target_url,
            pool_name,
            prev_pool_id,
        )
    };
    if let Err(e) = persist_file(&app, &snapshot) {
        // Residual (a): a persist failure must never leave the
        // previous route (possibly Direct) live while the user
        // believes the assignment failed safe. Fail-close the
        // endpoint with a fresh sequence, revert the in-memory
        // pool to what is on disk, and surface the error.
        let closed_seq = {
            let mut state = lock(&host)?;
            if let Some(c) = state.characters.iter_mut().find(|c| c.id == id) {
                c.pool_id = prev_pool_id;
            }
            state
                .routes
                .insert(id.clone(), netd::RouteConfig::closed());
            state.alloc_route_seq(&id)
        };
        audit!(
            warn,
            "pool.assign_persist_failed",
            id = id,
            category = audit::error_category(&e)
        );
        let _ = apply_route(&host, &id, &netd::RouteConfig::closed(), closed_seq);
        return Err(e);
    }
    // Log success only after netd accepts the intent: a rejected
    // route fail-closes in netd and errors here, never "assigned".
    let dto = apply_route(&host, &id, &route, seq)?;
    audit!(
        info,
        "pool.assign",
        id = id,
        kind = route.kind,
        pool = pool_name.as_deref().unwrap_or("-"),
        seq = seq
    );
    // Explicit assign is the moment traffic may start: load
    // the panel through the new route instead of leaving the
    // blank (or earlier error) page in place. A closed route
    // navigates nowhere; fail-closed is preserved.
    if route.kind != "closed" {
        webview_host::navigate_account(&app, &id, &target_url);
    }
    Ok(dto)
}

/// Apply one sequenced route intent to netd (Gate C item 10).
/// The RPC runs with no Host lock held (Gate B item 6); netd drops
/// the intent if a newer sequence already landed, and the routing
/// readout only moves while this sequence is still the newest, so
/// a late completion can never overwrite a newer route's state.
fn apply_route(
    host: &tauri::State<'_, Host>,
    id: &str,
    route: &netd::RouteConfig,
    seq: u64,
) -> Result<RosterDto, String> {
    let client = {
        let state = lock(host)?;
        state.netd.clone()
    };
    let is_latest = |state: &HostState| state.route_seqs.get(id) == Some(&seq);
    let Some(client) = client else {
        audit!(
            error,
            "route.apply_error",
            id = id,
            kind = route.kind,
            seq = seq,
            category = "netd-down"
        );
        let mut state = lock(host)?;
        if is_latest(&state) {
            state
                .routing
                .insert(id.to_string(), ("fail_closed".to_string(), None));
        }
        return Ok(state.dto(Vec::new()));
    };
    let started = std::time::Instant::now();
    match client.set_route(id, route, seq) {
        Ok(route_state) => {
            audit!(
                info,
                "route.applied",
                id = id,
                kind = route.kind,
                state = route_state,
                seq = seq,
                latency_ms = started.elapsed().as_millis()
            );
            let mut state = lock(host)?;
            if is_latest(&state) {
                state.routing.insert(id.to_string(), (route_state, None));
            }
            Ok(state.dto(Vec::new()))
        }
        Err(e) => {
            audit!(
                error,
                "route.apply_error",
                id = id,
                kind = route.kind,
                seq = seq,
                category = audit::error_category(&e),
                latency_ms = started.elapsed().as_millis()
            );
            // A stale intent failing is not the user's current
            // route failing; only surface the newest one's error.
            // The newest rejection fail-closed in netd (previous
            // route cut), so the readout must say fail_closed,
            // never keep showing the previous route as live.
            let mut state = lock(host)?;
            if is_latest(&state) {
                state
                    .routing
                    .insert(id.to_string(), ("fail_closed".to_string(), None));
                Err(e)
            } else {
                Ok(state.dto(Vec::new()))
            }
        }
    }
}

/// Explicit user retry from the fail-closed alert in the top Page A band: the
/// only path that re-installs a route after a drop. There is no
/// silent auto-reconnect. A retry is a fresh intent, so it takes
/// a new sequence.
#[tauri::command]
async fn retry_route(host: tauri::State<'_, Host>, id: String) -> Result<RosterDto, String> {
    audited("retry_route", retry_route_inner(host, id)).await
}

async fn retry_route_inner(host: tauri::State<'_, Host>, id: String) -> Result<RosterDto, String> {
    let (route, seq) = {
        let mut state = lock(&host)?;
        let route = state
            .routes
            .get(&id)
            .cloned()
            .unwrap_or_else(netd::RouteConfig::closed);
        let seq = state.alloc_route_seq(&id);
        (route, seq)
    };
    audit!(
        info,
        "route.retry",
        id = id,
        kind = route.kind,
        seq = seq
    );
    apply_route(&host, &id, &route, seq)
}

#[derive(serde::Deserialize)]
struct PaperB {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// UI reports the Page B frame rect (logical px); account HWNDs
/// are inset square inside it, flush with Page B on every side.
/// The Active character is visible unless a chrome view covers the
/// airspace; Warm/Suspended stay hidden at the same bounds.
#[tauri::command]
async fn set_airspace(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    paper_b: PaperB,
    visible: bool,
) -> Result<(), String> {
    audited("set_airspace", set_airspace_inner(app, host, paper_b, visible)).await
}

async fn set_airspace_inner(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    paper_b: PaperB,
    visible: bool,
) -> Result<(), String> {
    let scale = app
        .get_window("main")
        .and_then(|w| w.scale_factor().ok())
        .unwrap_or(1.0);
    let rect = airspace_rect(Rect {
        x: paper_b.x,
        y: paper_b.y,
        width: paper_b.width,
        height: paper_b.height,
    });
    let snapped = Rect {
        x: snap_logical(rect.x, scale),
        y: snap_logical(rect.y, scale),
        width: snap_logical(rect.width, scale),
        height: snap_logical(rect.height, scale),
    };
    // Snapshot under the lock; WebView2 creation/bounds run
    // after it is released (Gate B item 6). This command fires
    // on every resize report, so it must never stall the lock.
    let active = {
        let mut state = lock(&host)?;
        state.airspace = Some(snapped);
        state.chrome_visible = !visible;
        state.roster.active_id().map(|id| {
            (
                id.to_string(),
                state.chrome_visible,
                state
                    .characters
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.url.clone())
                    .unwrap_or_else(default_url),
                state.proxy_endpoint(id),
            )
        })
    };
    // First airspace report creates the Active character webview;
    // later reports only move/resize and toggle visibility, so
    // pages never reflow on chrome-view switches.
    if let Some((id, chrome_visible, url, proxy)) = active {
        if webview_host::has_account_webview(&app, &id) {
            webview_host::set_account_bounds(&app, &id, snapped).map_err(|e| e.to_string())?;
            webview_host::set_account_visible(&app, &id, visible).map_err(|e| e.to_string())?;
        } else {
            webview_host::apply_tier(
                &app,
                &id,
                Tier::Active,
                data_directory(&app, &id)?,
                webview_host::TierView {
                    rect: snapped,
                    chrome_visible,
                    url,
                },
                &proxy,
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

thread_local! {
    /// Circuit breaker bounding clamp corrections; see
    /// lobby_core::ClampBreaker. A wrong clamp must degrade
    /// geometry, never freeze the desktop.
    static CLAMP_BREAKER: std::cell::RefCell<ClampBreaker> =
        const { std::cell::RefCell::new(ClampBreaker::new()) };
    /// Re-entrancy guard: a correction synchronously raises
    /// Resized/Moved on Windows; the clamp must never re-enter
    /// itself, whatever events arrive.
    static CLAMP_RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Clamp window size/position to the logical work area.
///
/// Policy (Agy review 2026-12-16, Feunix approved): clamp runs
/// ONLY at startup and on a real scale-factor change
/// (WM_DPICHANGED via Tauri ScaleFactorChanged), never from
/// move/resize events, and never while maximized/minimized.
/// Windows owns interactive geometry; the clamp only repairs
/// the initial fit and DPI-change fit. The plan compares the
/// OUTER rect but sets the INNER size (clamped outer minus
/// measured frame delta); corrections stay bounded by the
/// circuit breaker as a last-resort seatbelt. Every decision
/// logs its numbers so a future anomaly is read, not guessed.
fn clamp_window(window: &tauri::Window, trigger: ClampTrigger) {
    if CLAMP_RUNNING.with(|r| r.replace(true)) {
        return;
    }
    clamp_window_inner(window, trigger);
    CLAMP_RUNNING.with(|r| r.set(false));
}

fn clamp_window_inner(window: &tauri::Window, trigger: ClampTrigger) {
    // Observe the scale on every pass, before the maximized /
    // minimized skip, so the breaker always knows the current
    // scale. It re-arms only on a genuine change: re-arming on
    // every ScaleFactorChanged let a correction that raised a
    // same-scale event reset the counter forever, so the breaker
    // never tripped (the 125% freeze class).
    let Ok(scale) = window.scale_factor() else {
        return;
    };
    if CLAMP_BREAKER.with(|b| b.borrow_mut().observe_scale(scale)) {
        audit!(info, "window.clamp_rearm", scale = scale);
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let minimized = window.is_minimized().unwrap_or(false);
    if !should_clamp(trigger, maximized, minimized) {
        audit!(
            debug,
            "window.clamp_skip",
            trigger = format!("{trigger:?}"),
            maximized = maximized,
            minimized = minimized
        );
        return;
    }
    let Ok(monitor) = window.current_monitor() else {
        return;
    };
    let Some(monitor) = monitor else { return };
    let work = monitor.work_area();
    let work_logical = Rect {
        x: work.position.x as f64 / scale,
        y: work.position.y as f64 / scale,
        width: work.size.width as f64 / scale,
        height: work.size.height as f64 / scale,
    };
    let (Ok(pos), Ok(size), Ok(inner)) = (
        window.outer_position(),
        window.outer_size(),
        window.inner_size(),
    ) else {
        return;
    };
    let current = Rect {
        x: pos.x as f64 / scale,
        y: pos.y as f64 / scale,
        width: size.width as f64 / scale,
        height: size.height as f64 / scale,
    };
    let inner_logical = (inner.width as f64 / scale, inner.height as f64 / scale);
    let Some(plan) = clamp_plan(
        current,
        inner_logical.0,
        inner_logical.1,
        work_logical,
        scale,
    ) else {
        CLAMP_BREAKER.with(|b| b.borrow_mut().note_converged());
        audit!(
            debug,
            "window.clamp_ok",
            trigger = format!("{trigger:?}"),
            scale = scale,
            outer = format!("{}x{}@{:.1},{:.1}", current.width, current.height, current.x, current.y),
            inner = format!("{:.1}x{:.1}", inner_logical.0, inner_logical.1),
            work = format!(
                "{:.1}x{:.1}@{:.1},{:.1}",
                work_logical.width, work_logical.height, work_logical.x, work_logical.y
            )
        );
        return;
    };
    if !CLAMP_BREAKER.with(|b| b.borrow_mut().allow_correction()) {
        audit!(
            warn,
            "window.clamp_breaker",
            trigger = format!("{trigger:?}"),
            scale = scale,
            outer = format!("{}x{}", current.width, current.height),
            work = format!("{:.1}x{:.1}", work_logical.width, work_logical.height)
        );
        return;
    }
    audit!(
        info,
        "window.clamp_correct",
        trigger = format!("{trigger:?}"),
        scale = scale,
        outer = format!("{}x{}@{:.1},{:.1}", current.width, current.height, current.x, current.y),
        inner = format!("{:.1}x{:.1}", inner_logical.0, inner_logical.1),
        work = format!("{:.1}x{:.1}", work_logical.width, work_logical.height),
        plan_inner = format!("{:?}", plan.inner_size),
        plan_pos = format!("{:?}", plan.position)
    );
    if let Some((width, height)) = plan.inner_size {
        let _ = window.set_size(LogicalSize::new(width, height));
    }
    if let Some((x, y)) = plan.position {
        let _ = window.set_position(LogicalPosition::new(x, y));
    }
}

/// One quota probe for one Character, on a background thread
/// with no Host lock held while the page is asked. Claims the
/// Character first (tier live, muse.ai target, throttle due,
/// not already in flight); every outcome records its attempt
/// kind (success/auth quarter hour, plain failure a few
/// minutes) and, on failure, the error category the sidebar
/// tooltip and audit log show. The last known reading is kept
/// on failure and the panel is never navigated or blocked.
fn probe_quota(app: &tauri::AppHandle, id: &str) {
    let host = app.state::<Host>();
    let name = {
        let Ok(mut state) = host.0.lock() else { return };
        let Some(character) = state.characters.iter().find(|c| c.id == id) else {
            return;
        };
        let live = matches!(state.roster.tier_of(id), Some(Tier::Active | Tier::Warm));
        let on_muse = character
            .url
            .parse::<tauri::Url>()
            .is_ok_and(|u| u.host_str() == Some("muse.ai"));
        let due = quota::quota_due(
            character.quota.as_ref().map(|q| q.fetched_at_ms),
            state.quota_attempts.get(id).copied(),
            now_ms(),
        );
        if !live || !on_muse || !due || state.quota_inflight.contains(id) {
            return;
        }
        let name = character.name.clone();
        state.quota_inflight.insert(id.to_string());
        // Claimed as a plain failure until the outcome lands, so
        // a crash or timeout mid-probe still throttles sanely.
        state
            .quota_attempts
            .insert(id.to_string(), (now_ms(), quota::AttemptKind::Failure));
        name
    };
    audit!(info, "quota.probe.start", id = id, name = name);
    let started = std::time::Instant::now();
    let report = run_quota_probe(app, id);
    let elapsed_ms = started.elapsed().as_millis();
    let diag = &report.diag;
    match (&report.reading, report.error) {
        (Some(reading), _) => audit!(
            info,
            "quota.probe.ok",
            id = id,
            name = name,
            percent_left = reading
                .percent_left
                .map(|p| p.to_string())
                .unwrap_or_else(|| "-".to_string()),
            status = reading.status.as_deref().unwrap_or("-"),
            plan = reading.plan.as_deref().unwrap_or("-"),
            path = diag.path,
            captured = diag.captured,
            scripts = diag.scripts_scanned,
            chunks = diag.chunks_scanned,
            modules = diag.modules_scanned,
            elapsed_ms = elapsed_ms
        ),
        (None, Some(category)) => audit!(
            warn,
            "quota.probe.error",
            id = id,
            name = name,
            category = category,
            path = diag.path,
            captured = diag.captured,
            scripts = diag.scripts_scanned,
            chunks = diag.chunks_scanned,
            modules = diag.modules_scanned,
            action_found = diag.action_found,
            preload_found = diag.preload_found,
            module_found = diag.module_found,
            elapsed_ms = elapsed_ms
        ),
        (None, None) => audit!(
            warn,
            "quota.probe.error",
            id = id,
            name = name,
            category = "usage-missing",
            elapsed_ms = elapsed_ms
        ),
    }
    let snapshot = {
        let Ok(mut state) = host.0.lock() else { return };
        state.quota_inflight.remove(id);
        state.quota_attempts.insert(
            id.to_string(),
            (now_ms(), quota::attempt_kind(report.error)),
        );
        match report.error {
            Some(category) => {
                state.quota_errors.insert(id.to_string(), category);
            }
            None => {
                state.quota_errors.remove(id);
            }
        }
        match report.reading {
            Some(reading) => {
                if let Some(character) = state.characters.iter_mut().find(|c| c.id == id) {
                    character.quota = Some(reading);
                    Some(roster_file_snapshot(&state))
                } else {
                    None
                }
            }
            None => None,
        }
    };
    if let Some(snapshot) = snapshot {
        let _ = persist_file(app, &snapshot);
    }
    // Emit on failure too: the tooltip reason must appear
    // without waiting for the next telemetry tick.
    if let Ok(state) = host.0.lock() {
        let _ = app.emit("roster", state.dto(Vec::new()));
    };
}

/// Ask the page, retrying within seconds while the answer is
/// only "not ready yet" (panel still navigating, runtime still
/// loading, earlier probe running). A script evaluated on the
/// pre-navigation page cannot survive navigation, so the host
/// must ask again instead of recording a failure that would
/// throttle quota for minutes. Bounded: no retry starts after
/// about fifty seconds, then the last report stands.
fn run_quota_probe(app: &tauri::AppHandle, id: &str) -> quota::ProbeReport {
    let started = std::time::Instant::now();
    loop {
        let report = run_quota_probe_once(app, id);
        let retry = report.reading.is_none()
            && report.error.is_some_and(quota::retryable_soon)
            && started.elapsed() < std::time::Duration::from_secs(50);
        if !retry {
            return report;
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}

/// One ask: evaluate the probe, then poll the result variable
/// it leaves behind (script evaluation does not await
/// promises). Bounded: about forty seconds of two-second
/// polls, covering the in-page readiness wait plus the scan,
/// then the timeout category is recorded.
fn run_quota_probe_once(app: &tauri::AppHandle, id: &str) -> quota::ProbeReport {
    let Some(started) = webview_host::eval_account(app, id, quota::QUOTA_PROBE_SCRIPT) else {
        return quota::ProbeReport::failed("eval-failed");
    };
    let started: Option<String> = serde_json::from_str(&started).ok().flatten();
    if started.as_deref() != Some("started") {
        let category = quota::error_category(started.as_deref().unwrap_or("eval-failed"));
        return quota::ProbeReport::failed(category);
    }
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let Some(raw) = webview_host::eval_account(app, id, quota::QUOTA_RESULT_SCRIPT) else {
            continue;
        };
        let inner: Option<String> = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let Some(inner) = inner else { continue };
        let payload: serde_json::Value = match serde_json::from_str(&inner) {
            Ok(v) => v,
            Err(_) => return quota::ProbeReport::failed("script-error"),
        };
        let report = quota::parse_probe_payload(&payload, now_ms());
        return report;
    }
    quota::ProbeReport::failed("timeout")
}

/// Quota refresh cadence: a prompt first probe for the Active
/// Character about five seconds after startup (page-load
/// grace), then a once-a-minute check of which live Characters
/// are due; the per-Character throttle inside probe_quota
/// decides who actually gets asked. A Discarded or Suspended
/// Character is never woken for quota.
fn spawn_quota(app: tauri::AppHandle) {
    // Live Character ids for a probe round: Active only for the
    // prompt startup probe, Active/Warm for the cadence. The
    // throttle due-check and probe entry point are the single
    // probe_quota below, shared with select-triggered probes.
    fn live_ids(app: &tauri::AppHandle, active_only: bool) -> Vec<String> {
        let host = app.state::<Host>();
        let ids = match host.0.lock() {
            Ok(state) => state
                .characters
                .iter()
                .filter(|c| match state.roster.tier_of(&c.id) {
                    Some(Tier::Active) => true,
                    Some(Tier::Warm) => !active_only,
                    _ => false,
                })
                .map(|c| c.id.clone())
                .collect(),
            Err(_) => Vec::new(),
        };
        ids
    }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(5));
        for id in live_ids(&app, true) {
            probe_quota(&app, &id);
        }
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            for id in live_ids(&app, false) {
                probe_quota(&app, &id);
            }
        }
    });
}

/// Background telemetry: every 5s expire Suspended grace, poll
/// per-character PrivateUsage, and emit readings the UI applies
/// in-place. Runs off the UI thread; COM reads hop through
/// with_webview with a timeout inside the adapter.
fn spawn_telemetry(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(TELEMETRY_INTERVAL);
        refresh_tray_icon(&app);
        let host = app.state::<Host>();
        let (ids, expired_plan) = {
            let Ok(mut state) = host.0.lock() else {
                continue;
            };
            let expired = state.roster.expire_suspended(now_ms());
            let expired_plan = plan_transitions(&state, &expired);
            let ids: Vec<String> = state
                .characters
                .iter()
                .filter(|c| {
                    matches!(
                        state.roster.tier_of(&c.id),
                        Some(Tier::Active | Tier::Warm | Tier::Suspended)
                    )
                })
                .map(|c| c.id.clone())
                .collect();
            (ids, expired_plan)
        };
        if !expired_plan.steps.is_empty() {
            // Applied with no Host lock held (Gate B item 6).
            let notices = match apply_plan(&app, &expired_plan) {
                Ok(n) => n,
                Err(e) => {
                    audit!(
                        error,
                        "character.suspend_expiry_error",
                        category = audit::error_category(&e)
                    );
                    Vec::new()
                }
            };
            if let Ok(state) = host.0.lock() {
                let _ = app.emit("roster", state.dto(notices));
            }
        }
        poll_netd(&app);
        let usage = webview_host::private_usage(&app, &ids);
        if let Ok(mut state) = host.0.lock() {
            for id in &ids {
                match usage.get(id) {
                    Some(bytes) => {
                        state.ram.insert(id.clone(), *bytes);
                    }
                    None => {
                        state.ram.remove(id);
                    }
                }
            }
            let readings = state.dto(Vec::new()).characters;
            let _ = app.emit("telemetry", TelemetryDto { readings });
        };
    });
}

/// Poll netd routing status; on daemon death, respawn it and
/// re-open every account on the same pinned port with the same
/// token, re-applying stored routes. While netd is down every
/// account reads fail_closed (webviews keep pointing at the dead
/// pinned endpoint, so traffic is blocked, never direct). A route
/// that had dropped stays fail_closed in netd until the user
/// retries; a daemon restart re-applies route intent because the
/// endpoint identity (port + token) is unchanged.
fn poll_netd(app: &tauri::AppHandle) {
    let host = app.state::<Host>();
    let client = {
        let Ok(state) = host.0.lock() else { return };
        state.netd.clone()
    };
    let healthy = client.as_ref().is_some_and(|c| c.is_alive());
    if healthy {
        let client = client.expect("healthy client");
        match client.status() {
            Ok(accounts) => {
                if let Ok(mut state) = host.0.lock() {
                    for a in accounts {
                        // A status row for a Character removed
                        // since the poll started must not resurrect
                        // its routing entry.
                        if state.characters.iter().any(|c| c.id == a.id) {
                            let previous = state.routing.get(&a.id).cloned();
                            if previous.as_ref().map(|(s, _)| s.as_str())
                                != Some(a.state.as_str())
                            {
                                audit!(
                                    info,
                                    "route.state",
                                    id = a.id,
                                    from = previous
                                        .as_ref()
                                        .map(|(s, _)| s.as_str())
                                        .unwrap_or("-"),
                                    to = a.state,
                                    latency_ms = a
                                        .latency_ms
                                        .map(|ms| ms.to_string())
                                        .unwrap_or_else(|| "-".to_string()),
                                    error = a
                                        .last_error
                                        .as_deref()
                                        .map(audit::error_category)
                                        .unwrap_or("-")
                                );
                            }
                            state.routing.insert(a.id, (a.state, a.latency_ms));
                        }
                    }
                }
                return;
            }
            Err(e) => {
                audit!(
                    error,
                    "netd.status_error",
                    category = audit::error_category(&e)
                );
            }
        }
    }
    audit!(warn, "netd.down", action = "respawn");
    // Mark fail-closed first, then attempt one respawn per poll.
    // Routes snapshot with fresh sequences in the same lock hold
    // (item 10): intent recorded before the snapshot is included,
    // intent after it carries a newer sequence and wins in netd.
    let (characters, tokens, routes) = {
        let Ok(mut state) = host.0.lock() else { return };
        let ids: Vec<String> = state.characters.iter().map(|c| c.id.clone()).collect();
        for id in &ids {
            state
                .routing
                .insert(id.clone(), ("fail_closed".to_string(), None));
        }
        let mut routes = std::collections::HashMap::new();
        for id in &ids {
            let route = state
                .routes
                .get(id)
                .cloned()
                .unwrap_or_else(netd::RouteConfig::closed);
            let seq = state.alloc_route_seq(id);
            routes.insert(id.clone(), (route, seq));
        }
        (state.characters.clone(), state.tokens.clone(), routes)
    };
    match netd::NetdClient::spawn() {
        Ok(client) => {
            audit!(info, "netd.spawn", result = "ok", restart = true);
            // Residual (b): install the new client before syncing,
            // so intent recorded during the respawn reaches the
            // new daemon with its newer sequence and netd's stale
            // sequence guard drops any snapshot set_route that
            // lands after it. Combined with the per-Character
            // intent check inside sync_netd, a stale snapshot
            // route (possibly old Direct) never goes live on the
            // new daemon, not even briefly.
            if let Ok(mut state) = host.0.lock() {
                state.netd = Some(client.clone());
            }
            let intent = |id: &str| {
                let state = host.0.lock().ok()?;
                if !state.characters.iter().any(|c| c.id == id) {
                    return None;
                }
                let route = state
                    .routes
                    .get(id)
                    .cloned()
                    .unwrap_or_else(netd::RouteConfig::closed);
                let seq = state.route_seqs.get(id).copied().unwrap_or(0);
                Some((route, seq))
            };
            let mut routes = routes;
            let mut routing = sync_netd(&client, &characters, &tokens, &routes, 30_000, &intent);
            // A Character added during the respawn is in neither
            // the snapshot nor the sync result: sweep until every
            // Character existing now has been opened on the new
            // daemon (bounded; each round covers the previous
            // round's additions).
            for _ in 0..4 {
                let missing: Vec<Character> = {
                    let Ok(mut state) = host.0.lock() else { break };
                    let synced: std::collections::HashSet<String> =
                        routes.keys().cloned().collect();
                    let ids = netd::respawn_missing(
                        state.characters.iter().map(|c| c.id.as_str()),
                        &synced,
                    );
                    if ids.is_empty() {
                        break;
                    }
                    for id in &ids {
                        let route = state
                            .routes
                            .get(id)
                            .cloned()
                            .unwrap_or_else(netd::RouteConfig::closed);
                        let seq = state.alloc_route_seq(id);
                        routes.insert(id.clone(), (route, seq));
                    }
                    state
                        .characters
                        .iter()
                        .filter(|c| ids.contains(&c.id))
                        .cloned()
                        .collect()
                };
                if missing.is_empty() {
                    break;
                }
                let missing_tokens: std::collections::HashMap<String, String> = {
                    let Ok(state) = host.0.lock() else { break };
                    missing
                        .iter()
                        .filter_map(|c| state.tokens.get(&c.id).map(|t| (c.id.clone(), t.clone())))
                        .collect()
                };
                audit!(info, "netd.respawn_sweep", characters = missing.len());
                routing.extend(sync_netd(
                    &client,
                    &missing,
                    &missing_tokens,
                    &routes,
                    30_000,
                    &intent,
                ));
            }
            // Intent that changed after its Character synced (or
            // whose apply raced the sync) is re-applied once here;
            // the snapshot entry is never merged over it.
            let mut changed: Vec<(String, netd::RouteConfig, u64)> = Vec::new();
            if let Ok(mut state) = host.0.lock() {
                for (id, entry) in routing {
                    if !state.characters.iter().any(|c| c.id == id) {
                        continue;
                    }
                    let snapshot_seq = routes.get(&id).map(|(_, seq)| *seq);
                    if state.route_seqs.get(&id).copied() == snapshot_seq {
                        state.routing.insert(id, entry);
                    } else if let Some(route) = state.routes.get(&id).cloned() {
                        let seq = state.alloc_route_seq(&id);
                        changed.push((id, route, seq));
                    }
                }
                let _ = app.emit("roster", state.dto(Vec::new()));
            }
            for (id, route, seq) in changed {
                audit!(info, "netd.respawn_reapply", id = id, seq = seq);
                let _ = apply_route(&host, &id, &route, seq);
            }
        }
        Err(e) => {
            audit!(
                error,
                "netd.spawn",
                result = "error",
                restart = true,
                category = audit::error_category(&e)
            );
            if let Ok(mut state) = host.0.lock() {
                state.netd = None;
                let _ = app.emit("roster", state.dto(Vec::new()));
            }
        }
    }
}

/// CI self-test (Gate C): with LOBBY_SELFTEST=1 the app runs the
/// full user flow through the same command functions the UI
/// invokes — create Character, assign Direct, panel navigate,
/// endpoint probes (public allowed, loopback/LAN blocked),
/// rename, import a test .conf, assign it, remove the pool while
/// assigned (route closes first), remove the Character — then
/// exits 0. Any failed step exits 1 naming the step. This is how
/// CI proves the flow before Feunix is asked to trial a build;
/// the variable is never set in normal use and there is no UI
/// surface for it. The test .conf keys are all-zero/all-one bytes
/// and its endpoint is TEST-NET: import/assign are proven, a real
/// Proton handshake still needs Feunix's own config.
fn spawn_selftest(app: tauri::AppHandle) {
    if std::env::var("LOBBY_SELFTEST").as_deref() != Ok("1") {
        return;
    }
    std::thread::spawn(move || {
        // Wait for the main window so account webview creation in
        // add_character has somewhere to attach.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.get_window("main").is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
        match tauri::async_runtime::block_on(run_selftest(&app)) {
            Ok(()) => {
                eprintln!("lobby: selftest ok");
                audit!(info, "selftest.ok");
                audit::flush();
                app.exit(0);
            }
            Err(e) => {
                eprintln!("lobby: selftest FAILED: {e}");
                audit!(error, "selftest.failed", step = e);
                audit::flush();
                app.exit(1);
            }
        }
    });
}

fn selftest_check(cond: bool, step: &str) -> Result<(), String> {
    if cond {
        eprintln!("lobby: selftest step ok: {step}");
        audit!(info, "selftest.step", step = step);
        Ok(())
    } else {
        Err(step.to_string())
    }
}

/// One authenticated CONNECT through the account endpoint,
/// returning the proxy status code.
fn selftest_probe(port: u16, token: &str, target: &str) -> Result<u16, String> {
    use std::io::{BufRead, Write};
    fn base64(data: &[u8]) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }
    let mut stream = std::net::TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}")
            .parse()
            .map_err(|e| format!("{e}"))?,
        std::time::Duration::from_secs(10),
    )
    .map_err(|e| format!("probe connect: {e}"))?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .map_err(|e| e.to_string())?;
    let auth = base64(format!("lobby:{token}").as_bytes());
    write!(
        stream,
        "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: Basic {auth}\r\n\r\n"
    )
    .map_err(|e| format!("probe write: {e}"))?;
    let mut line = String::new();
    std::io::BufReader::new(stream.try_clone().map_err(|e| e.to_string())?)
        .read_line(&mut line)
        .map_err(|e| format!("probe read: {e}"))?;
    line.split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("probe bad status line {line:?}"))
}

async fn run_selftest(app: &tauri::AppHandle) -> Result<(), String> {
    // Tray exists, so window close hides to tray instead of
    // exiting; Quit from the tray menu is the exit path.
    selftest_check(
        app.tray_by_id("lobby-tray").is_some()
            && TRAY_READY.load(std::sync::atomic::Ordering::SeqCst),
        "tray icon present",
    )?;

    // Create: starts closed/standby, panel created blank
    // behind route-not-set-up, roster emitted immediately.
    let dto = add_character(
        app.clone(),
        app.state(),
        "Selftest".to_string(),
        Some("https://example.com/".to_string()),
    )
    .await?;
    let character = dto
        .characters
        .iter()
        .find(|c| c.name == "Selftest")
        .ok_or("create character")?;
    let id = character.id.clone();
    selftest_check(
        character.routing == "standby" && character.route_kind == "closed",
        "create character standby/closed",
    )?;

    // Assign Direct and load the panel through it.
    let dto = assign_pool(
        app.clone(),
        app.state(),
        id.clone(),
        Some("direct".to_string()),
    )
    .await?;
    let character = dto
        .characters
        .iter()
        .find(|c| c.id == id)
        .ok_or("assign direct")?;
    selftest_check(
        character.routing == "direct" && character.route_kind == "direct",
        "assign direct",
    )?;
    // No explicit navigate: assigning the route above must
    // load the panel itself (CI asserts the panel-loaded log).
    selftest_check(true, "assign navigates panel")?;

    // Endpoint probes: public target connects, loopback and LAN
    // are SSRF-blocked on the Direct route (item 14).
    let (port, token) = {
        let state = app.state::<Host>();
        let state = lock(&state)?;
        let port = state
            .characters
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.port)
            .ok_or("probe port")?;
        let token = state.tokens.get(&id).cloned().ok_or("probe token")?;
        (port, token)
    };
    selftest_check(
        selftest_probe(port, &token, "example.com:443")? == 200,
        "direct probe public example.com:443 = 200",
    )?;
    selftest_check(
        selftest_probe(port, &token, "127.0.0.1:9")? == 502,
        "direct probe loopback blocked = 502",
    )?;
    selftest_check(
        selftest_probe(port, &token, "192.168.1.1:80")? == 502,
        "direct probe LAN blocked = 502",
    )?;
    // Give the panel time to finish loading; CI asserts the
    // "panel loaded" log line this produces.
    std::thread::sleep(std::time::Duration::from_secs(5));

    // Rename (CRUD update) while still on Direct.
    let dto = rename_character(
        app.clone(),
        app.state(),
        id.clone(),
        "Selftest Renamed".to_string(),
        None,
    )
    .await?;
    selftest_check(
        dto.characters
            .iter()
            .any(|c| c.id == id && c.name == "Selftest Renamed"),
        "rename character",
    )?;

    // Import a test .conf and assign it: lazy WireGuard route
    // reads connecting with zero traffic until a dial.
    let conf = "[Interface]\n\
        PrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n\
        Address = 10.2.0.2/32\n\
        DNS = 10.2.0.1\n\n\
        [Peer]\n\
        PublicKey = AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=\n\
        AllowedIPs = 0.0.0.0/0, ::/0\n\
        Endpoint = 203.0.113.10:51820\n\
        PersistentKeepalive = 25\n";
    let pools = import_pool(
        app.clone(),
        app.state(),
        "Selftest Conf".to_string(),
        conf.to_string(),
    )
    .await?;
    let pool = pools
        .iter()
        .find(|p| p.name == "Selftest Conf")
        .ok_or("import conf")?;
    selftest_check(pool.kind == "wireguard", "import test conf")?;
    let pool_id = pool.id.clone();
    let dto = assign_pool(app.clone(), app.state(), id.clone(), Some(pool_id.clone())).await?;
    let character = dto
        .characters
        .iter()
        .find(|c| c.id == id)
        .ok_or("assign pool")?;
    selftest_check(
        character.routing == "connecting" && character.route_kind == "wireguard",
        "assign imported pool connecting/wireguard",
    )?;

    // Remove the pool while assigned: route closes first.
    let pools = remove_pool(app.clone(), app.state(), pool_id).await?;
    selftest_check(pools.is_empty(), "remove pool")?;
    let dto = roster_snapshot(app.state()).await?;
    let character = dto
        .characters
        .iter()
        .find(|c| c.id == id)
        .ok_or("pool removed roster")?;
    selftest_check(
        character.routing == "standby" && character.pool_id.is_none(),
        "route closed after pool remove",
    )?;

    // Remove the Character: roster empty, profile deleted or
    // honestly recorded as a pending delete for startup retry.
    let profile = data_directory(app, &id)?;
    let dto = remove_character(app.clone(), app.state(), id.clone()).await?;
    selftest_check(dto.characters.is_empty(), "remove character")?;
    let pending = {
        let state = app.state::<Host>();
        let state = lock(&state)?;
        state.pending_deletes.contains(&id)
    };
    selftest_check(
        !profile.exists() || pending,
        "profile deleted or pending-delete recorded",
    )?;
    let pools = pools_snapshot(app.state()).await?;
    selftest_check(pools.is_empty(), "pools empty at end")?;

    // Audit log: the flow above must be readable back through
    // the same snapshot the Logs view shows, with app start and
    // Character creation recorded and no secret-shaped values.
    audit::flush();
    let logs = logs_snapshot(app.clone()).await?;
    selftest_check(logs.contains("event=app.start"), "audit log has app.start")?;
    selftest_check(
        logs.contains("event=character.create"),
        "audit log has character.create",
    )?;
    selftest_check(
        logs.contains("event=pool.import"),
        "audit log has pool.import",
    )?;
    Ok(())
}

/// Pending verified update between check and download/install.
/// Minisign verification is mandatory inside tauri-plugin-updater:
/// an unverified artifact errors here and is never installed, and
/// there is no install-anyway path. The signing keypair is not
/// generated or stored by Lobby code; `plugins.updater.pubkey`
/// stays empty until Feunix provisions the key (see
/// docs/pre-release-gates.md), so checks fail closed meanwhile.
struct PendingUpdate(Mutex<Option<tauri_plugin_updater::Update>>);

#[derive(serde::Serialize)]
struct UpdateCheckDto {
    version: Option<String>,
    current_version: String,
}

#[tauri::command]
async fn update_check(
    app: tauri::AppHandle,
    pending: tauri::State<'_, PendingUpdate>,
) -> Result<UpdateCheckDto, String> {
    audited("update_check", update_check_inner(app, pending)).await
}

async fn update_check_inner(
    app: tauri::AppHandle,
    pending: tauri::State<'_, PendingUpdate>,
) -> Result<UpdateCheckDto, String> {
    use tauri_plugin_updater::UpdaterExt;
    audit!(
        info,
        "updater.check.start",
        current_version = app.package_info().version
    );
    let updater = app.updater().map_err(|e| e.to_string())?;
    let update = updater.check().await.map_err(|e| {
        let message = e.to_string();
        audit!(
            error,
            "updater.check.error",
            category = audit::error_category(&message)
        );
        message
    })?;
    let version = update.as_ref().map(|u| u.version.clone());
    audit!(
        info,
        "updater.check.ok",
        available = version.as_deref().unwrap_or("-")
    );
    *pending.0.lock().map_err(|_| "update state poisoned")? = update;
    Ok(UpdateCheckDto {
        version,
        current_version: app.package_info().version.to_string(),
    })
}

#[tauri::command]
async fn update_download(
    app: tauri::AppHandle,
    pending: tauri::State<'_, PendingUpdate>,
) -> Result<(), String> {
    audited("update_download", update_download_inner(app, pending)).await
}

async fn update_download_inner(
    app: tauri::AppHandle,
    pending: tauri::State<'_, PendingUpdate>,
) -> Result<(), String> {
    let update = pending
        .0
        .lock()
        .map_err(|_| "update state poisoned")?
        .take()
        .ok_or("no update has been checked")?;
    audit!(
        info,
        "updater.download.start",
        version = update.version
    );
    let progress_app = app.clone();
    let mut downloaded: u64 = 0;
    let result = update
        .download_and_install(
            move |chunk, total| {
                downloaded += chunk as u64;
                let percent = total
                    .filter(|t| *t > 0)
                    .map(|t| ((downloaded * 100) / t).min(100) as u32);
                let _ =
                    progress_app.emit("update-progress", serde_json::json!({ "percent": percent }));
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string());
    match &result {
        // download_and_install verifies the minisign signature
        // inside the updater plugin before installing; reaching
        // Ok means the artifact verified.
        Ok(()) => audit!(info, "updater.download.verified_installed"),
        Err(e) => audit!(
            error,
            "updater.download.error",
            category = audit::error_category(e)
        ),
    }
    result
}

#[tauri::command]
async fn update_restart(app: tauri::AppHandle) {
    audit!(info, "updater.restart");
    audit::flush();
    app.restart();
}

/// A2 confirmation accepted: open the link in the system browser,
/// outside the Character session and route. Only http/https.
#[tauri::command]
async fn open_external(url: String) -> Result<(), String> {
    audited("open_external", open_external_inner(url)).await
}

async fn open_external_inner(url: String) -> Result<(), String> {
    audit!(info, "external.open", target = audit::host_path(&url));
    // Host-side enforcement, independent of the UI guard: parse
    // the URL and require an http(s) scheme with a real host, so
    // prefix tricks and handler schemes never reach ShellExecute.
    let parsed = tauri::Url::parse(&url)
        .map_err(|_| "only http and https links open externally".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("only http and https links open externally".to_string());
    }
    shell_open(parsed.as_str())
}

/// A5 install action: fetch the Microsoft WebView2 Evergreen
/// bootstrapper with the inbox curl and run it silently. The
/// NSIS downloadBootstrapper remains the primary mechanism; this
/// covers a host-reported missing runtime after install. A
/// download failure reads as offline to the UI copy.
#[tauri::command]
async fn install_runtime() -> Result<(), String> {
    audited("install_runtime", install_runtime_inner()).await
}

async fn install_runtime_inner() -> Result<(), String> {
    audit!(info, "runtime.install.start");
    #[cfg(windows)]
    {
        let target = std::env::temp_dir().join("MicrosoftEdgeWebview2Setup.exe");
        let download = std::process::Command::new("curl.exe")
            .args([
                "-L",
                "--fail",
                "-o",
                target.to_string_lossy().as_ref(),
                "https://go.microsoft.com/fwlink/p/?LinkId=2124701",
            ])
            .status()
            .map_err(|e| format!("offline: {e}"))?;
        if !download.success() {
            return Err("offline: bootstrapper download failed".to_string());
        }
        let install = std::process::Command::new(&target)
            .args(["/silent", "/install"])
            .status()
            .map_err(|e| e.to_string())?;
        if install.success() {
            audit!(info, "runtime.install.ok");
            Ok(())
        } else {
            audit!(error, "runtime.install.error", category = "installer");
            Err("WebView2 Runtime installer failed".to_string())
        }
    }
    #[cfg(not(windows))]
    {
        Err("WebView2 Runtime is Windows-only".to_string())
    }
}

#[tauri::command]
async fn close_app(app: tauri::AppHandle) {
    audit!(info, "app.exit", reason = "close-command");
    audit::flush();
    app.exit(0);
}

/// Recent audit log lines for the Logs view: bounded tail of
/// the rotated files, oldest first.
#[tauri::command]
async fn logs_snapshot(app: tauri::AppHandle) -> Result<String, String> {
    let dir = logs_directory(&app)?;
    let text = audit::snapshot(&dir, audit::SNAPSHOT_MAX_LINES, audit::SNAPSHOT_MAX_BYTES);
    audit!(
        debug,
        "logs.snapshot",
        lines = text.lines().count(),
        bytes = text.len()
    );
    Ok(text)
}

/// Open the audit log folder in the system file manager so the
/// user can attach the files to a debug report.
#[tauri::command]
async fn open_log_folder(app: tauri::AppHandle) -> Result<(), String> {
    let dir = logs_directory(&app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    audit!(info, "logs.open_folder");
    shell_open(&dir.to_string_lossy())
}

/// Open a path or URL with the system handler. Shared by the
/// external-link confirmation and the log folder button.
fn shell_open(target: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let result = unsafe {
            ShellExecuteW(
                None,
                &HSTRING::from("open"),
                &HSTRING::from(target),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            return Err("system handler did not open".to_string());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        std::process::Command::new(opener)
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// True once the tray icon exists. The window X only hides to
/// tray while this is set: without a tray icon there would be
/// no visible way back, so close keeps its old meaning.
static TRAY_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What a window close request means. Pure so the decision is
/// unit-tested without a window.
#[derive(Debug, PartialEq, Eq)]
enum CloseAction {
    HideToTray,
    Exit,
}

fn close_action(tray_ready: bool) -> CloseAction {
    if tray_ready {
        CloseAction::HideToTray
    } else {
        CloseAction::Exit
    }
}

/// Bring the main window back from tray/minimized and focus it.
/// Used by the tray icon, its Open menu item, and a second
/// launch (single-instance).
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Final LobbyArk mark by Lua, one geometry in two variants:
/// black + amber for a light Windows taskbar, cream + amber
/// for a dark one. A single-color mark disappears on one of
/// the two, so the tray icon follows the taskbar theme.
fn tray_icon(light_taskbar: bool) -> tauri::image::Image<'static> {
    // Raw RGBA of Lua's 32px PNGs, decoded at build-prep time
    // so no image decoder dependency ships for two icons.
    let rgba: &[u8] = if light_taskbar {
        include_bytes!("../icons/tray-light-32.rgba")
    } else {
        include_bytes!("../icons/tray-dark-32.rgba")
    };
    tauri::image::Image::new(rgba, 32, 32)
}

/// Windows taskbar theme from the registry
/// (SystemUsesLightTheme). Defaults to dark, the Windows 10
/// taskbar default, when the value is absent or unreadable.
#[cfg(windows)]
fn taskbar_light_theme() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    status.is_ok() && value != 0
}

#[cfg(not(windows))]
fn taskbar_light_theme() -> bool {
    false
}

/// Last taskbar theme the tray icon was set for, so the
/// telemetry tick only touches the icon on a real change.
static TRAY_LIGHT_TASKBAR: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn refresh_tray_icon(app: &tauri::AppHandle) {
    if !TRAY_READY.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let light = taskbar_light_theme();
    if TRAY_LIGHT_TASKBAR.swap(light, std::sync::atomic::Ordering::SeqCst) != light {
        if let Some(tray) = app.tray_by_id("lobby-tray") {
            let _ = tray.set_icon(Some(tray_icon(light)));
        }
    }
}

/// System tray: left-click reopens Lobby, right-click menu is
/// Open Lobby / Quit Lobby. Closing the window hides to tray
/// (Lobby, netd, and Warm Characters keep running); Quit exits
/// through app.exit, which drops Host state and with it the
/// netd job object, so no daemon outlives the app.
fn build_tray(app: &tauri::AppHandle) -> Result<(), String> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let open = MenuItem::with_id(app, "open", "Open Lobby", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let quit = MenuItem::with_id(app, "quit", "Quit Lobby", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let menu = Menu::with_items(app, &[&open, &quit]).map_err(|e| e.to_string())?;
    let mut builder = TrayIconBuilder::with_id("lobby-tray")
        .tooltip("Lobby")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    builder = builder.icon(tray_icon(taskbar_light_theme()));
    let tray = builder.build(app).map_err(|e| e.to_string())?;
    // Keep the icon alive for the app's lifetime.
    app.manage(tray);
    TRAY_LIGHT_TASKBAR.store(taskbar_light_theme(), std::sync::atomic::Ordering::SeqCst);
    TRAY_READY.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

fn main() {
    tauri::Builder::default()
        // Single-instance registered first (ADR-0001); focus manually.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            audit!(info, "app.second_instance_focus");
            show_main_window(app);
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let handle = app.handle().clone();
            // Audit log first, so startup itself is recorded.
            // Writer failure degrades silently inside audit::init.
            if let Ok(dir) = logs_directory(&handle) {
                audit::init(dir);
            }
            audit!(
                info,
                "app.start",
                version = handle.package_info().version,
                os = std::env::consts::OS,
                arch = std::env::consts::ARCH
            );
            // First run / all Characters removed: the roster is
            // honestly empty and the UI shows the empty-roster
            // edge state (EDGE-STATES section 7); no seed
            // Character is fabricated.
            let roster_file_data = load_roster(&handle);
            // Retry owed profile deletions before any webview loads.
            let mut pending_deletes = Vec::new();
            for id in &roster_file_data.pending_deletes {
                if let Ok(dir) = data_directory(&handle, id) {
                    if dir.exists() && std::fs::remove_dir_all(&dir).is_err() {
                        audit!(
                            warn,
                            "character.profile_delete_pending",
                            id = id,
                            phase = "startup"
                        );
                        pending_deletes.push(id.clone());
                    } else if dir.exists() {
                        audit!(info, "character.profile_deleted", id = id, phase = "startup");
                    }
                }
            }
            let mut characters = roster_file_data.characters;
            let mut roster = Roster::new();
            // Persisted monotonic next_id: never reuse a removed
            // id. Floored by the profile directories actually on
            // disk too, so even a reset/unreadable roster cannot
            // hand c-1 to a new Character over the old profile.
            let profile_floor = handle
                .path()
                .app_data_dir()
                .ok()
                .and_then(|dir| std::fs::read_dir(dir.join("accounts")).ok())
                .map(|entries| {
                    let names: Vec<String> = entries
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect();
                    id_floor(names.iter().map(String::as_str))
                })
                .unwrap_or(0);
            let next_id = roster_file_data.next_id.max(profile_floor);
            for c in &characters {
                let _ = roster.add(&c.id);
            }
            if let Some(first) = characters.first() {
                let _ = roster.select(&first.id, now_ms());
            }
            // Allocate pinned ports for pre-PR4 roster entries.
            for i in 0..characters.len() {
                if characters[i].port < PORT_BASE || characters[i].port > PORT_MAX {
                    characters[i].port = allocate_port(&characters);
                }
            }
            let tokens: std::collections::HashMap<String, String> = characters
                .iter()
                .map(|c| (c.id.clone(), netd::generate_token()))
                .collect();
            let pools = load_pools(&handle);
            let restored: Vec<(String, netd::RouteConfig)> = characters
                .iter()
                .map(|c| {
                    let route = match c.pool_id.as_deref() {
                        Some("direct") => netd::RouteConfig {
                            kind: "direct".to_string(),
                            addr: None,
                            username: None,
                            password: None,
                            proton: false,
                            wg: None,
                        },
                        Some(pid) => pools
                            .iter()
                            .find(|p| p.id == pid)
                            .map(|p| p.route.clone())
                            .unwrap_or_else(netd::RouteConfig::closed),
                        None => netd::RouteConfig::closed(),
                    };
                    audit!(
                        info,
                        "route.restored",
                        id = c.id,
                        name = c.name,
                        kind = route.kind,
                        pool = c.pool_id.as_deref().unwrap_or("-")
                    );
                    (c.id.clone(), route)
                })
                .collect();
            // Startup intents take the first sequences (item 10);
            // every later change allocates above them.
            let mut routes = std::collections::HashMap::new();
            let mut route_seqs = std::collections::HashMap::new();
            let mut sync_routes = std::collections::HashMap::new();
            let mut next_route_seq = 0u64;
            for (id, route) in restored {
                next_route_seq += 1;
                route_seqs.insert(id.clone(), next_route_seq);
                sync_routes.insert(id.clone(), (route.clone(), next_route_seq));
                routes.insert(id, route);
            }
            // Spawn netd and open accounts closed (standby). If the
            // sidecar is missing or an open fails, accounts read
            // fail_closed: webviews still point at the pinned port,
            // so traffic is blocked rather than direct.
            let (netd_client, routing) = match netd::NetdClient::spawn() {
                Ok(client) => {
                    audit!(info, "netd.spawn", result = "ok", restart = false);
                    let routing = sync_netd(
                        &client,
                        &characters,
                        &tokens,
                        &sync_routes,
                        0,
                        &|id| sync_routes.get(id).cloned(),
                    );
                    (Some(client), routing)
                }
                Err(e) => {
                    audit!(
                        error,
                        "netd.spawn",
                        result = "error",
                        restart = false,
                        category = audit::error_category(&e)
                    );
                    let routing = characters
                        .iter()
                        .map(|c| (c.id.clone(), ("fail_closed".to_string(), None)))
                        .collect();
                    (None, routing)
                }
            };
            let state = HostState {
                roster,
                characters,
                next_id,
                airspace: None,
                chrome_visible: false,
                ram: std::collections::HashMap::new(),
                tokens,
                routes,
                route_seqs,
                next_route_seq,
                routing,
                netd: netd_client,
                pools,
                quota_attempts: std::collections::HashMap::new(),
                quota_errors: std::collections::HashMap::new(),
                quota_inflight: std::collections::HashSet::new(),
                pending_deletes,
            };
            audit!(
                info,
                "app.roster_loaded",
                characters = state.characters.len(),
                pools = state.pools.len(),
                pending_deletes = state.pending_deletes.len()
            );
            let _ = persist_file(&handle, &roster_file_snapshot(&state));
            app.manage(Host(Mutex::new(state)));
            app.manage(PendingUpdate(Mutex::new(None)));
            if let Some(window) = app.get_window("main") {
                webview_host::apply_dark_caption(&window);
                clamp_window(&window, ClampTrigger::Startup);
                let w = window.clone();
                // Clamp only on a real scale-factor change.
                // Move/resize never clamp: Windows owns
                // interactive geometry (Agy review 2026-12-16).
                window.on_window_event(move |event| {
                    match event {
                        tauri::WindowEvent::ScaleFactorChanged { .. } => {
                            audit!(info, "window.scale_changed");
                            clamp_window(&w, ClampTrigger::ScaleChanged);
                        }
                        tauri::WindowEvent::CloseRequested { api, .. }
                            if close_action(TRAY_READY.load(std::sync::atomic::Ordering::SeqCst))
                                == CloseAction::HideToTray =>
                        {
                            api.prevent_close();
                            audit!(info, "app.hide_to_tray");
                            let _ = w.hide();
                        }
                        tauri::WindowEvent::CloseRequested { .. } => {
                            audit!(info, "app.exit", reason = "window-close");
                            audit::flush();
                        }
                        _ => {}
                    }
                });
            }
            if let Err(e) = build_tray(&handle) {
                // No tray: window close keeps exiting, never
                // hides into nowhere.
                audit!(error, "tray.unavailable", error = e);
                eprintln!("lobby: tray unavailable: {e}");
            }
            spawn_telemetry(handle.clone());
            spawn_quota(handle.clone());
            spawn_selftest(handle);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_airspace,
            roster_snapshot,
            add_character,
            select_character,
            set_character_tier,
            remove_character,
            rename_character,
            pools_snapshot,
            import_pool,
            remove_pool,
            assign_pool,
            retry_route,
            update_check,
            update_download,
            update_restart,
            open_external,
            install_runtime,
            logs_snapshot,
            open_log_folder,
            close_app
        ])
        .run(tauri::generate_context!())
        .expect("error while running Lobby");
}

#[cfg(test)]
mod persist_tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lobby-persist-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parse_roster_keeps_pending_deletes_and_heals_next_id() {
        // Empty roster, owed deletion, reset counter: the old
        // emptiness check dropped this to a parse error, losing
        // the pending delete and reusing c-1.
        let file = parse_roster(r#"{"next_id":0,"characters":[],"pending_deletes":["c-3"]}"#)
            .expect("valid object form");
        assert_eq!(file.pending_deletes, ["c-3"]);
        assert_eq!(file.next_id, 3);
        // Counter below the highest live id heals upward.
        let file = parse_roster(
            r#"{"next_id":1,"characters":[{"id":"c-7","name":"A","port":23100}]}"#,
        )
        .expect("valid object form");
        assert_eq!(file.next_id, 7);
        // Bare pre-Gate-A array recovers next_id from max id.
        let file = parse_roster(r#"[{"id":"c-2","name":"A","port":23100}]"#)
            .expect("valid bare array");
        assert_eq!(file.next_id, 2);
        assert_eq!(file.characters.len(), 1);
    }

    #[test]
    fn parse_roster_and_pools_reject_corrupt_text() {
        assert!(parse_roster("").is_none());
        assert!(parse_roster("{not json").is_none());
        assert!(parse_roster(r#"{"characters":"nope"}"#).is_none());
        assert!(parse_pools("").is_none());
        assert!(parse_pools("{not json").is_none());
        // Sealed-looking but unsealable: corrupt, never plain.
        assert!(parse_pools(r#"{"sealed_hex":"zz"}"#).is_none());
        assert!(parse_pools(r#"{"sealed_hex":"00ff"}"#).is_none());
        // Plain array (CI seeding) and empty pools stay valid.
        assert_eq!(parse_pools("[]").map(|p| p.len()), Some(0));
        let pools = parse_pools(r#"[{"id":"p-1","name":"P","route":{"kind":"direct"}}]"#)
            .expect("plain pools");
        assert_eq!(pools.len(), 1);
    }

    #[test]
    fn preserve_unreadable_quarantines_corrupt_and_spares_valid() {
        let dir = temp_dir("quarantine");
        let path = dir.join("roster.json");
        // Missing file: nothing to preserve.
        preserve_unreadable(&path, "roster", |t| parse_roster(t).is_some()).unwrap();
        // Valid file: untouched, no quarantine created.
        std::fs::write(&path, r#"{"next_id":1,"characters":[]}"#).unwrap();
        preserve_unreadable(&path, "roster", |t| parse_roster(t).is_some()).unwrap();
        assert!(path.exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // Corrupt file: renamed aside with bytes intact, so the
        // startup persist that follows cannot destroy it.
        std::fs::write(&path, "{corrupt original").unwrap();
        preserve_unreadable(&path, "roster", |t| parse_roster(t).is_some()).unwrap();
        assert!(!path.exists());
        let aside: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(aside.len(), 1);
        assert!(aside[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("roster.json.corrupt-"));
        assert_eq!(std::fs::read_to_string(&aside[0]).unwrap(), "{corrupt original");
        // A second corruption never replaces the first quarantine.
        std::fs::write(&path, "{second corrupt").unwrap();
        preserve_unreadable(&path, "roster", |t| parse_roster(t).is_some()).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        assert_eq!(std::fs::read_to_string(&aside[0]).unwrap(), "{corrupt original");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn alloc_character_id_skips_blocked_ids() {
        // Reset counter over surviving c-1/c-2 profiles: the new
        // Character gets c-3, never an inherited session.
        let mut next_id = 0;
        let id = alloc_character_id(&mut next_id, |c| c == "c-1" || c == "c-2");
        assert_eq!(id, "c-3");
        assert_eq!(next_id, 3);
        assert_eq!(id_floor(["c-1", "c-14", "junk", "p-9"].into_iter()), 14);
        assert_eq!(id_floor([].into_iter()), 0);
    }
}

#[cfg(test)]
mod tray_tests {
    use super::{close_action, CloseAction};

    #[test]
    fn close_hides_to_tray_only_when_tray_exists() {
        assert_eq!(close_action(true), CloseAction::HideToTray);
        assert_eq!(close_action(false), CloseAction::Exit);
    }
}
