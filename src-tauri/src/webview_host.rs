//! Single adapter confining all Tauri `unstable` multi-webview types
//! and WebView2 COM hooks (ADR-0001). Nothing outside this module may
//! name a Tauri webview type. Clean-room, MIT.

use lobby_core::Rect;
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, WebviewBuilder, WebviewUrl, Window};

pub const ACCOUNT_LABEL: &str = "account";

/// Create the account child webview inside the airspace rect.
/// Called from an async command so the Windows STA UI thread is never
/// blocked during environment creation.
pub fn create_account_webview(
    window: &Window,
    data_directory: std::path::PathBuf,
    rect: Rect,
) -> tauri::Result<()> {
    let builder = WebviewBuilder::new(
        ACCOUNT_LABEL,
        WebviewUrl::External("about:blank".parse().expect("static url")),
    )
    .data_directory(data_directory)
    .additional_browser_args(
        "--disable-quic --force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    );
    let webview = window.add_child(
        builder,
        LogicalPosition::new(rect.x, rect.y),
        LogicalSize::new(rect.width, rect.height),
    )?;
    install_com_hooks(&webview);
    Ok(())
}

/// Move/resize the square HWND to the airspace rect (logical px,
/// edge-snapped by the caller). Bounds never overlap chrome.
pub fn set_account_bounds(app: &AppHandle, rect: Rect) -> tauri::Result<()> {
    if let Some(wv) = app.get_webview(ACCOUNT_LABEL) {
        wv.set_position(LogicalPosition::new(rect.x, rect.y))?;
        wv.set_size(LogicalSize::new(rect.width, rect.height))?;
    }
    Ok(())
}

/// Full-area chrome views hide the account webview; the page
/// underneath is never resized (zero reflow, airspace rule).
pub fn set_account_visible(app: &AppHandle, visible: bool) -> tauri::Result<()> {
    if let Some(wv) = app.get_webview(ACCOUNT_LABEL) {
        if visible {
            wv.show()?;
        } else {
            wv.hide()?;
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn install_com_hooks(_webview: &tauri::Webview) {}

#[cfg(windows)]
fn install_com_hooks(webview: &tauri::Webview) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;

    let _ = webview.with_webview(move |platform| unsafe {
        let controller = platform.controller();
        let core = match controller.CoreWebView2() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("lobby: CoreWebView2() failed: {e}");
                return;
            }
        };
        // Runtime cast evidence (compile success is not evidence).
        match core.cast::<ICoreWebView2_3>() {
            Ok(_) => eprintln!("lobby: cast ICoreWebView2_3 ok"),
            Err(e) => eprintln!("lobby: cast ICoreWebView2_3 FAILED: {e}"),
        }
        match core.cast::<ICoreWebView2_19>() {
            Ok(v19) => {
                let r =
                    v19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
                eprintln!("lobby: cast ICoreWebView2_19 ok; SetMemoryUsageTargetLevel -> {r:?}");
            }
            Err(e) => eprintln!("lobby: cast ICoreWebView2_19 FAILED: {e}"),
        }
        // NewWindowRequested: always handled in-account, never the
        // system browser without an explicit user gesture (PR4).
        let nw_handler =
            webview2_com::NewWindowRequestedEventHandler::create(Box::new(|_sender, args| {
                let args = args.expect("args");
                args.SetHandled(true)?;
                Ok(())
            }));
        let mut cookie = 0i64;
        let r = core.add_NewWindowRequested(&nw_handler, &mut cookie);
        eprintln!("lobby: add_NewWindowRequested -> {r:?}");
    });
}
