//! Lobby shell host (PR1: shell + tokens + airspace).
//! Clean-room, MIT. Console subsystem kept in debug so CI captures
//! cast evidence; release builds use the Windows subsystem.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod webview_host;

use lobby_core::{airspace_rect, clamp_to_work_area, snap_logical, Rect};
use tauri::{LogicalPosition, LogicalSize, Manager};

#[derive(serde::Deserialize)]
struct PaperB {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// UI reports the Paper B frame rect (logical px); the account HWND
/// is inset square inside it, below the info-bar reserve strip.
#[tauri::command]
async fn set_airspace(
    app: tauri::AppHandle,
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
    if app.get_webview(webview_host::ACCOUNT_LABEL).is_none() {
        let window = app.get_window("main").ok_or("main window missing")?;
        let data_directory = app
            .path()
            .app_data_dir()
            .map_err(|e| e.to_string())?
            .join("accounts/default");
        webview_host::create_account_webview(&window, data_directory, snapped)
            .map_err(|e| e.to_string())?;
    } else {
        webview_host::set_account_bounds(&app, snapped).map_err(|e| e.to_string())?;
    }
    webview_host::set_account_visible(&app, visible).map_err(|e| e.to_string())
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
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![set_airspace])
        .run(tauri::generate_context!())
        .expect("error while running Lobby");
}
