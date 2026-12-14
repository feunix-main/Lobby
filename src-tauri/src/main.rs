//! Lobby shell host (PR1 shell/airspace, PR2 roster + tier/RAM).
//! Clean-room, MIT. Console subsystem kept in debug so CI captures
//! cast evidence; release builds use the Windows subsystem.
//!
//! Tier decisions live in lobby-core (pure, unit-tested); every
//! Tauri webview / WebView2 COM type is confined to webview_host.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod webview_host;

use lobby_core::{airspace_rect, clamp_to_work_area, snap_logical, Rect, Roster, Tier, Transition};
use std::sync::Mutex;
use tauri::{Emitter, LogicalPosition, LogicalSize, Manager};

/// Telemetry poll interval; RAM readout refresh (DESIGN.md section 6).
const TELEMETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Character {
    id: String,
    name: String,
}

#[derive(serde::Serialize, Clone)]
struct CharacterDto {
    id: String,
    name: String,
    tier: &'static str,
    ram_bytes: Option<u64>,
    /// Latency is only ever set for an active tunnel (PR4 routing);
    /// until then it stays null and the UI shows Standby. No fake
    /// numbers.
    latency_ms: Option<u32>,
}

#[derive(serde::Serialize, Clone)]
struct RosterDto {
    characters: Vec<CharacterDto>,
    /// Human-readable demotion notices; a Warm-cap demotion is
    /// notified in the info-bar strip, never silent.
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
                    latency_ms: None,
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

/// Persist the roster list (id + name). Profiles live separately
/// under accounts/<id> and survive Discard and roster removal of
/// other characters.
fn persist(app: &tauri::AppHandle, state: &HostState) {
    if let Ok(path) = roster_file(app) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&state.characters) {
            let _ = std::fs::write(path, json);
        }
    }
}

fn load_characters(app: &tauri::AppHandle) -> Vec<Character> {
    roster_file(app)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|json| serde_json::from_str::<Vec<Character>>(&json).ok())
        .unwrap_or_default()
}

/// Apply core transitions to the host, demotions first so the cap
/// holds at every instant, then activations. Returns notices for
/// cap demotions.
fn apply_transitions(
    app: &tauri::AppHandle,
    state: &HostState,
    transitions: &[Transition],
) -> Result<Vec<String>, String> {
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
    let mut notices = Vec::new();
    for t in ordered {
        webview_host::apply_tier(
            app,
            &t.id,
            t.to,
            data_directory(app, &t.id)?,
            rect,
            state.chrome_visible,
        )
        .map_err(|e| e.to_string())?;
        if t.demoted_by_cap {
            notices.push(format!(
                "{} discarded to keep the 1 Active / 2 Warm limit",
                state.name_of(&t.id)
            ));
        }
    }
    Ok(notices)
}

fn lock<'a>(
    host: &'a tauri::State<'_, Host>,
) -> Result<std::sync::MutexGuard<'a, HostState>, String> {
    host.0.lock().map_err(|_| "host state poisoned".to_string())
}

#[tauri::command]
async fn roster_snapshot(host: tauri::State<'_, Host>) -> Result<RosterDto, String> {
    Ok(lock(&host)?.dto(Vec::new()))
}

#[tauri::command]
async fn add_character(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    name: String,
) -> Result<RosterDto, String> {
    let mut state = lock(&host)?;
    state.next_id += 1;
    let id = format!("c-{}", state.next_id);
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
    state.characters.push(Character {
        id: id.clone(),
        name,
    });
    let transitions = state
        .roster
        .select(&id, now_ms())
        .map_err(|e| format!("select failed: {e:?}"))?;
    let notices = apply_transitions(&app, &state, &transitions)?;
    persist(&app, &state);
    Ok(state.dto(notices))
}

#[tauri::command]
async fn select_character(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
) -> Result<RosterDto, String> {
    let mut state = lock(&host)?;
    let transitions = state
        .roster
        .select(&id, now_ms())
        .map_err(|e| format!("select failed: {e:?}"))?;
    let notices = apply_transitions(&app, &state, &transitions)?;
    Ok(state.dto(notices))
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
    let mut state = lock(&host)?;
    let transitions = match action.as_str() {
        "warm" => state.roster.warm(&id, now_ms()),
        "suspend" => state.roster.suspend(&id, now_ms()),
        "discard" => state.roster.discard(&id, now_ms()),
        other => return Err(format!("unknown tier action: {other}")),
    }
    .map_err(|e| format!("tier change failed: {e:?}"))?;
    let notices = apply_transitions(&app, &state, &transitions)?;
    Ok(state.dto(notices))
}

#[tauri::command]
async fn remove_character(
    app: tauri::AppHandle,
    host: tauri::State<'_, Host>,
    id: String,
) -> Result<RosterDto, String> {
    let mut state = lock(&host)?;
    let transitions = state
        .roster
        .remove(&id, now_ms())
        .map_err(|e| format!("remove failed: {e:?}"))?;
    state.characters.retain(|c| c.id != id);
    state.ram.remove(&id);
    let notices = apply_transitions(&app, &state, &transitions)?;
    persist(&app, &state);
    Ok(state.dto(notices))
}

#[derive(serde::Deserialize)]
struct PaperB {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// UI reports the Paper B frame rect (logical px); account HWNDs
/// are inset square inside it, below the info-bar reserve strip.
/// The Active character is visible unless a chrome view covers the
/// airspace; Warm/Suspended stay hidden at the same bounds.
#[tauri::command]
async fn set_airspace(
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
    let mut state = lock(&host)?;
    state.airspace = Some(snapped);
    state.chrome_visible = !visible;
    // First airspace report creates the Active character webview;
    // later reports only move/resize and toggle visibility, so
    // pages never reflow on chrome-view switches.
    let active = state.roster.active_id().map(str::to_string);
    if let Some(id) = active {
        if webview_host::has_account_webview(&app, &id) {
            webview_host::set_account_bounds(&app, &id, snapped).map_err(|e| e.to_string())?;
            webview_host::set_account_visible(&app, &id, visible).map_err(|e| e.to_string())?;
        } else {
            webview_host::apply_tier(
                &app,
                &id,
                Tier::Active,
                data_directory(&app, &id)?,
                snapped,
                state.chrome_visible,
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Clamp window size/position to the logical work area, including
/// after a scaling change (150% acceptance item).
fn clamp_window(window: &tauri::Window) {
    let (Ok(monitor), Ok(scale)) = (window.current_monitor(), window.scale_factor()) else {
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
    let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) else {
        return;
    };
    let current = Rect {
        x: pos.x as f64 / scale,
        y: pos.y as f64 / scale,
        width: size.width as f64 / scale,
        height: size.height as f64 / scale,
    };
    let clamped = clamp_to_work_area(current, work_logical);
    if clamped != current {
        let _ = window.set_size(LogicalSize::new(clamped.width, clamped.height));
        let _ = window.set_position(LogicalPosition::new(clamped.x, clamped.y));
    }
}

/// Background telemetry: every 5s expire Suspended grace, poll
/// per-character PrivateUsage, and emit readings the UI applies
/// in-place. Runs off the UI thread; COM reads hop through
/// with_webview with a timeout inside the adapter.
fn spawn_telemetry(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(TELEMETRY_INTERVAL);
        let host = app.state::<Host>();
        let (ids, expired) = {
            let Ok(mut state) = host.0.lock() else {
                continue;
            };
            let expired = state.roster.expire_suspended(now_ms());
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
            (ids, expired)
        };
        if !expired.is_empty() {
            let notices = {
                let Ok(state) = host.0.lock() else { continue };
                match apply_transitions(&app, &state, &expired) {
                    Ok(n) => n,
                    Err(e) => {
                        eprintln!("lobby: suspend expiry apply failed: {e}");
                        Vec::new()
                    }
                }
            };
            if let Ok(state) = host.0.lock() {
                let _ = app.emit("roster", state.dto(notices));
            }
        }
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

fn main() {
    tauri::Builder::default()
        // Single-instance registered first (ADR-0001); focus manually.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .setup(|app| {
            let handle = app.handle().clone();
            let mut characters = load_characters(&handle);
            if characters.is_empty() {
                // First run: one character so the shell opens on an
                // account, not a dead pane. Empty-state chrome is PR5.
                characters.push(Character {
                    id: "c-1".to_string(),
                    name: "New character".to_string(),
                });
            }
            let mut roster = Roster::new();
            let mut next_id = 0u64;
            for c in &characters {
                let _ = roster.add(&c.id);
                if let Some(n) = c.id.strip_prefix("c-").and_then(|s| s.parse::<u64>().ok()) {
                    next_id = next_id.max(n);
                }
            }
            if let Some(first) = characters.first() {
                let _ = roster.select(&first.id, now_ms());
            }
            let state = HostState {
                roster,
                characters,
                next_id,
                airspace: None,
                chrome_visible: false,
                ram: std::collections::HashMap::new(),
            };
            persist(&handle, &state);
            app.manage(Host(Mutex::new(state)));
            if let Some(window) = app.get_window("main") {
                clamp_window(&window);
                let w = window.clone();
                window.on_window_event(move |event| match event {
                    tauri::WindowEvent::ScaleFactorChanged { .. }
                    | tauri::WindowEvent::Moved(_)
                    | tauri::WindowEvent::Resized(_) => clamp_window(&w),
                    _ => {}
                });
            }
            spawn_telemetry(handle);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_airspace,
            roster_snapshot,
            add_character,
            select_character,
            set_character_tier,
            remove_character
        ])
        .run(tauri::generate_context!())
        .expect("error while running Lobby");
}
