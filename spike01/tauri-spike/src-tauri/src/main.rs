// Lobby Spike 01 host: 14 child account webviews + airspace hide.
// Clean-room, MIT.
// Spike build keeps the console subsystem so CI can capture cast evidence
// on stderr; the product build will use the windows subsystem.

mod webview_host;

use tauri::{LogicalPosition, LogicalSize, Manager};

const ACCOUNTS: usize = 14;
const SIDEBAR_W: f64 = 272.0;
const INFOBAR_H: f64 = 32.0;
const PORT_BASE: u16 = 23100; // outside Windows ephemeral range

#[tauri::command]
async fn spawn_accounts(app: tauri::AppHandle) -> Result<String, String> {
    let window = app.get_window("main").ok_or("no main window")?;
    let base = app.path().app_data_dir().map_err(|e| e.to_string())?;
    for i in 0..ACCOUNTS {
        let spec = webview_host::AccountSpec {
            id: format!("account-{i}"),
            data_directory: base.join(format!("accounts/{i}")),
            proxy_port: PORT_BASE + i as u16,
            token: format!("spike-token-{i}"),
        };
        // Square HWND inset inside the Paper B frame: sidebar + reserve
        // strip are chrome; the account area is never clipped to radius.
        webview_host::create_account_webview(
            &window,
            &spec,
            LogicalPosition::new(SIDEBAR_W, INFOBAR_H),
            LogicalSize::new(1008.0, 768.0),
        )
        .map_err(|e| e.to_string())?;
        if i > 0 {
            webview_host::set_account_visible(&app, &spec.id, false).map_err(|e| e.to_string())?;
        }
    }
    Ok(format!("spawned {ACCOUNTS} account webviews"))
}

#[tauri::command]
async fn set_account_visible(
    app: tauri::AppHandle,
    id: String,
    visible: bool,
) -> Result<(), String> {
    webview_host::set_account_visible(&app, &id, visible).map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                match spawn_accounts(handle).await {
                    Ok(msg) => eprintln!("spike01: {msg}"),
                    Err(e) => eprintln!("spike01: spawn_accounts FAILED: {e}"),
                }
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
