// Lobby Spike 01 host: 14 child account webviews + RAM/leak harness.
// Clean-room, MIT. Console subsystem kept so CI captures evidence.

mod auth;
mod harness;
mod webview_host;

use tauri::{LogicalPosition, LogicalSize, Manager};

const ACCOUNTS: usize = 14;
const SIDEBAR_W: f64 = 272.0;
const INFOBAR_H: f64 = 32.0;
const PORT_BASE: u16 = 23100; // outside Windows ephemeral range

pub fn token_for(i: usize) -> String {
    format!("spike-token-{i}-0123456789abcdef0123456789abcdef")
}

pub fn show(app: &tauri::AppHandle, id: &str, visible: bool) -> Result<(), String> {
    webview_host::set_account_visible(app, id, visible).map_err(|e| e.to_string())
}

pub async fn spawn_accounts_now(app: &tauri::AppHandle) {
    let window = app.get_window("main").expect("main window");
    let base = app.path().app_data_dir().expect("app data dir");
    for i in 0..ACCOUNTS {
        let data_directory = base.join(format!("accounts/{i}"));
        // Pre-written Preferences: WebRTC non-proxied UDP policy (ADR leak gate).
        let pref_dir = data_directory.join("EBWebView/Default");
        let _ = std::fs::create_dir_all(&pref_dir);
        let pref = pref_dir.join("Preferences");
        if !pref.exists() {
            let _ = std::fs::write(
                &pref,
                r#"{"webrtc":{"ip_handling_policy":"disable_non_proxied_udp"}}"#,
            );
        }
        let spec = webview_host::AccountSpec {
            id: format!("account-{i}"),
            data_directory,
            proxy_port: PORT_BASE + i as u16,
            token: token_for(i),
        };
        webview_host::create_account_webview(
            &window,
            &spec,
            LogicalPosition::new(SIDEBAR_W, INFOBAR_H),
            LogicalSize::new(1008.0, 768.0),
        )
        .expect("create account webview");
        if i > 0 {
            let _ = show(app, &spec.id, false);
        }
    }
    eprintln!("spike01: spawned {ACCOUNTS} account webviews");
}

#[tauri::command]
async fn spawn_accounts(app: tauri::AppHandle) -> Result<String, String> {
    spawn_accounts_now(&app).await;
    Ok(format!("spawned {ACCOUNTS} account webviews"))
}

#[tauri::command]
async fn set_account_visible(
    app: tauri::AppHandle,
    id: String,
    visible: bool,
) -> Result<(), String> {
    show(&app, &id, visible)
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let ports: Vec<u16> = (0..ACCOUNTS).map(|i| PORT_BASE + i as u16).collect();
            let tokens: Vec<String> = (0..ACCOUNTS).map(token_for).collect();
            harness::start_servers(&ports, &tokens);
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let ids: Vec<String> = (0..ACCOUNTS).map(|i| format!("account-{i}")).collect();
                let code = harness::run(handle, ids).await;
                eprintln!("spike01: harness exit code {code}");
                std::process::exit(code);
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            spawn_accounts,
            set_account_visible
        ])
        .run(tauri::generate_context!())
        .expect("error while running spike app");
}
