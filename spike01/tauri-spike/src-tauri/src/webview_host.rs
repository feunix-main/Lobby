//! Single adapter confining all Tauri `unstable` multi-webview types and
//! WebView2 COM hooks (ADR-0001). Nothing outside this module may name a
//! Tauri webview type. Clean-room, MIT.

use tauri::{AppHandle, LogicalPosition, LogicalSize, WebviewBuilder, WebviewUrl, Window};

pub struct AccountSpec {
    pub id: String,
    pub data_directory: std::path::PathBuf,
    pub proxy_port: u16,
    pub token: String,
}

/// Create one child account webview. Must be called from an async command
/// so the Windows STA UI thread is never blocked during environment
/// creation (deadlock risk documented in ADR-0001 debate).
pub fn create_account_webview(
    window: &Window,
    spec: &AccountSpec,
    position: LogicalPosition<f64>,
    size: LogicalSize<f64>,
) -> tauri::Result<()> {
    let builder = WebviewBuilder::new(
        &spec.id,
        WebviewUrl::External("about:blank".parse().unwrap()),
    )
    .data_directory(spec.data_directory.clone())
    .proxy_url(
        format!("http://127.0.0.1:{}", spec.proxy_port)
            .parse()
            .unwrap(),
    )
    .additional_browser_args(Box::leak(format!(
        "--disable-quic --force-webrtc-ip-handling-policy=disable_non_proxied_udp --proxy-server=http://127.0.0.1:{}",
        spec.proxy_port
    ).into_boxed_str()));
    let webview = window.add_child(builder, position, size)?;
    install_com_hooks(&webview, spec);
    Ok(())
}

/// Airspace: full-area chrome views hide the account webview; the page
/// underneath is never resized (zero reflow).
pub fn set_account_visible(app: &AppHandle, id: &str, visible: bool) -> tauri::Result<()> {
    if let Some(wv) = tauri::Manager::get_webview(app, id) {
        if visible {
            wv.show()?;
        } else {
            wv.hide()?;
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn install_com_hooks(_webview: &tauri::Webview, _spec: &AccountSpec) {}

#[cfg(windows)]
fn install_com_hooks(webview: &tauri::Webview, spec: &AccountSpec) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;

    let endpoint = format!("http://127.0.0.1:{}/", spec.proxy_port);
    let token = spec.token.clone();
    let _ = webview.with_webview(move |platform| unsafe {
        let controller = platform.controller();
        let core = match controller.CoreWebView2() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("spike01: CoreWebView2() failed: {e}");
                return;
            }
        };
        // Runtime cast evidence (compile success is not evidence).
        match core.cast::<ICoreWebView2_3>() {
            Ok(v3) => eprintln!(
                "spike01: cast ICoreWebView2_3 ok; TrySuspend available: {}",
                {
                    let _ = &v3;
                    true
                }
            ),
            Err(e) => eprintln!("spike01: cast ICoreWebView2_3 FAILED: {e}"),
        }
        match core.cast::<ICoreWebView2_19>() {
            Ok(v19) => {
                let r =
                    v19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
                eprintln!(
                    "spike01: cast ICoreWebView2_19 ok; SetMemoryUsageTargetLevel(Normal) -> {r:?}"
                );
            }
            Err(e) => eprintln!("spike01: cast ICoreWebView2_19 FAILED: {e}"),
        }
        // BasicAuthenticationRequested: answer the proxy token ONLY when
        // the request URI is this account's loopback endpoint, so a
        // website 401 can never receive it.
        let handler = webview2_com::BasicAuthenticationRequestedEventHandler::create(Box::new(
            move |_sender, args| {
                let args = args.expect("args");
                let mut uri = windows::core::PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = uri.to_string().unwrap_or_default();
                if uri == endpoint || uri.trim_end_matches('/') == endpoint.trim_end_matches('/') {
                    let response = args.Response()?;
                    response.SetUserName(&windows::core::HSTRING::from("lobby"))?;
                    response.SetPassword(&windows::core::HSTRING::from(token.as_str()))?;
                } else {
                    args.SetCancel(true)?;
                }
                Ok(())
            },
        ));
        // NewWindowRequested: always handled in-account, never system browser.
        let nw_handler =
            webview2_com::NewWindowRequestedEventHandler::create(Box::new(|_sender, args| {
                let args = args.expect("args");
                let mut uri = windows::core::PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = uri.to_string().unwrap_or_default();
                eprintln!("spike01: NewWindowRequested handled in-account: {uri}");
                crate::harness::log_new_window(uri);
                args.SetHandled(true)?;
                Ok(())
            }));
        let mut nw_cookie = 0i64;
        let r = core.add_NewWindowRequested(&nw_handler, &mut nw_cookie);
        eprintln!("spike01: add_NewWindowRequested -> {r:?}");
        let mut token_cookie = 0i64;
        match core.cast::<ICoreWebView2_10>() {
            Ok(v10) => {
                let r = v10.add_BasicAuthenticationRequested(&handler, &mut token_cookie);
                eprintln!("spike01: add_BasicAuthenticationRequested -> {r:?}");
            }
            Err(e) => eprintln!("spike01: cast ICoreWebView2_10 FAILED: {e}"),
        }
    });
}
