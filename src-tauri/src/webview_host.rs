//! Single adapter confining all Tauri `unstable` multi-webview types
//! and WebView2 COM hooks (ADR-0001). Nothing outside this module may
//! name a Tauri webview type or a COM type. Clean-room, MIT.
//!
//! PR2 tier application, per character child webview:
//! - Active: visible, memory target Normal, resumed if suspended.
//! - Warm: hidden, memory target Low.
//! - Suspended: hidden, TrySuspend (short grace, core decides expiry).
//! - Discarded: controller closed, profile stays on disk under
//!   `accounts/<id>`, recreated on select.

use lobby_core::{BoundsGate, BoundsOffer, Rect, Tier};
#[cfg_attr(not(windows), allow(unused_imports))]
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, WebviewBuilder, WebviewUrl, Window,
};

/// Child webview label for a character id. Ids are host-generated
/// (`c-<n>`), so the label is always a safe identifier.
pub fn account_label(id: &str) -> String {
    format!("account-{id}")
}

/// Force the native caption dark so it merges with the Lobby
/// chassis (Feunix decision: DWM dark caption, not a custom
/// titlebar). Immersive dark mode attribute 20, falling back to
/// the pre-18985 attribute 19; caption/text/border colors are
/// Windows 11 attributes and fail as a graceful no-op on LTSC
/// 19044, where immersive dark alone darkens the caption.
/// Colors are COLORREF (0x00BBGGRR) of design tokens:
/// chassis #16130F, ink1 #D8C8B6, line #2A251F. tokens.css is
/// the source; these constants mirror it for the native frame.
#[cfg(windows)]
pub fn apply_dark_caption(window: &Window) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
    };
    let Ok(raw) = window.hwnd() else {
        crate::audit!(warn, "window.dark_caption_skipped", reason = "no-hwnd");
        return;
    };
    let hwnd = HWND(raw.0);
    let dark: i32 = 1;
    let set = |attr: DWMWINDOWATTRIBUTE, value: &u32| unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attr,
            value as *const u32 as *const std::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    let immersive = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const std::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        )
    };
    let immersive = if immersive.is_ok() {
        immersive
    } else {
        // Windows 10 builds before 18985 used attribute 19.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(19),
                &dark as *const i32 as *const std::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            )
        }
    };
    // Windows 11 only; LTSC 19044 rejects these and keeps the
    // immersive dark caption. Never an error path.
    let caption = set(DWMWA_CAPTION_COLOR, &0x000F_1316);
    let text = set(DWMWA_TEXT_COLOR, &0x00B6_C8D8);
    let border = set(DWMWA_BORDER_COLOR, &0x001F_252A);
    crate::audit!(
        debug,
        "window.dark_caption",
        immersive_ok = immersive.is_ok(),
        caption_ok = caption.is_ok(),
        text_ok = text.is_ok(),
        border_ok = border.is_ok()
    );
}

#[cfg(not(windows))]
pub fn apply_dark_caption(_window: &Window) {}

pub fn has_account_webview(app: &AppHandle, id: &str) -> bool {
    app.get_webview(&account_label(id)).is_some()
}

/// Create a character child webview inside the airspace rect.
/// Called from async commands so the Windows STA UI thread is never
/// blocked during environment creation.
/// Per-account loopback proxy endpoint (pinned port + 256-bit
/// token). Every account webview always points at its endpoint,
/// even while routing is closed or netd is down: connection
/// refused at the pinned port is fail-closed, never direct.
#[derive(Clone)]
pub struct ProxyEndpoint {
    pub port: u16,
    pub token: String,
}

pub fn create_account_webview(
    window: &Window,
    id: &str,
    data_directory: std::path::PathBuf,
    rect: Rect,
    proxy: &ProxyEndpoint,
    url: &str,
) -> tauri::Result<()> {
    // additional_browser_args takes &'static str; the per-account
    // proxy argument is leaked once per webview creation (bounded,
    // one small string per Discard/recreate cycle).
    let args: &'static str = Box::leak(
        format!(
            "--disable-quic --force-webrtc-ip-handling-policy=disable_non_proxied_udp \
             --proxy-server=http://127.0.0.1:{}",
            proxy.port
        )
        .into_boxed_str(),
    );
    let builder = WebviewBuilder::new(
        account_label(id),
        WebviewUrl::External(
            url.parse()
                .unwrap_or_else(|_| "https://muse.ai/".parse().expect("static url")),
        ),
    )
    .data_directory(data_directory)
    .proxy_url(
        format!("http://127.0.0.1:{}", proxy.port)
            .parse()
            .expect("static proxy url shape"),
    )
    .additional_browser_args(args)
    // Quota ids are captured while page chunks register, which
    // only an initialization script can see; it no-ops off
    // muse.ai and never touches cookies or page content.
    .initialization_script(crate::quota::QUOTA_EARLY_HOOK_SCRIPT)
    // Finished-load evidence: "panel load" alone only proves a
    // navigation was issued, this proves the page completed.
    .on_page_load({
        let id = id.to_string();
        move |_webview, payload| {
            // Host + path only in the audit log: a finished load
            // can carry a signed or tokened URL in its query.
            let target = crate::audit::host_path(payload.url().as_ref());
            match payload.event() {
                tauri::webview::PageLoadEvent::Started => {
                    crate::audit!(info, "panel.load_started", id = id, target = target);
                }
                tauri::webview::PageLoadEvent::Finished => {
                    crate::audit!(info, "panel.loaded", id = id, target = target);
                }
            }
        }
    });
    let webview = window.add_child(
        builder,
        LogicalPosition::new(rect.x, rect.y),
        LogicalSize::new(rect.width, rect.height),
    )?;
    crate::audit!(
        info,
        "panel.create",
        id = id,
        target = crate::audit::host_path(url)
    );
    install_com_hooks(&webview, proxy, id);
    Ok(())
}

/// Close a character controller (Discarded tier). The profile under
/// `accounts/<id>` stays on disk; selecting recreates the webview.
pub fn close_account_webview(app: &AppHandle, id: &str) -> tauri::Result<()> {
    // Gate B item 5: forget the bounds gate with the webview, so
    // gates never accumulate for discarded/removed Characters
    // and a recreated webview starts from a clean gate.
    if let Ok(mut gates) = bounds_gates().lock() {
        gates.remove(id);
    }
    if let Some(wv) = app.get_webview(&account_label(id)) {
        crate::audit!(info, "panel.close", id = id);
        wv.close()?;
    }
    Ok(())
}

/// Evaluate a script inside a live account webview and return
/// its JSON-encoded result. Blocking with a timeout: callers run
/// on a background thread and never hold the Host lock, so a
/// wedged page degrades to None instead of stalling the shell.
/// Used only by the quota probe, which polls a result variable
/// the probe script leaves on the page.
pub fn eval_account(app: &AppHandle, id: &str, script: &str) -> Option<String> {
    let wv = app.get_webview(&account_label(id))?;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    wv.eval_with_callback(script.to_string(), move |result| {
        let _ = tx.send(result);
    })
    .ok()?;
    rx.recv_timeout(std::time::Duration::from_secs(5)).ok()
}

/// Navigate a live account webview to its target URL. No-op when
/// the Character is Discarded (creation loads the URL then).
pub fn navigate_account(app: &AppHandle, id: &str, url: &str) {
    if let Some(wv) = app.get_webview(&account_label(id)) {
        if let Ok(parsed) = url.parse() {
            crate::audit!(
                info,
                "panel.navigate",
                id = id,
                target = crate::audit::host_path(url)
            );
            let _ = wv.navigate(parsed);
        }
    }
}

fn bounds_gates() -> &'static std::sync::Mutex<std::collections::HashMap<String, BoundsGate>> {
    static GATES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, BoundsGate>>,
    > = std::sync::OnceLock::new();
    GATES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn apply_bounds(app: &AppHandle, id: &str, rect: Rect) -> tauri::Result<()> {
    if let Some(wv) = app.get_webview(&account_label(id)) {
        wv.set_position(LogicalPosition::new(rect.x, rect.y))?;
        wv.set_size(LogicalSize::new(rect.width, rect.height))?;
    }
    Ok(())
}

/// Move/resize the square HWND to the airspace rect (logical px,
/// edge-snapped by the caller). Bounds never overlap chrome.
///
/// Commands are coalesced through lobby_core::BoundsGate: rapid
/// window resizes must not flood the WebView2 controller/GPU
/// with a bounds command per event (Agy review 2026-12-16).
/// Deferred rects apply once on the trailing edge, so the final
/// geometry is always exact.
pub fn set_account_bounds(app: &AppHandle, id: &str, rect: Rect) -> tauri::Result<()> {
    let offer = {
        let mut gates = bounds_gates().lock().unwrap_or_else(|e| e.into_inner());
        gates
            .entry(id.to_string())
            .or_default()
            .offer(rect, now_ms())
    };
    match offer {
        BoundsOffer::Apply(rect) => apply_bounds(app, id, rect),
        // Identical rect: no command, no thread (Gate B item 5).
        BoundsOffer::Dropped => Ok(()),
        BoundsOffer::Deferred { spawn_timer } => {
            if spawn_timer {
                // Exactly one trailing-edge timer per webview for
                // the whole burst, however many resize events the
                // drag produces. It loops while a deferred rect
                // remains, then disarms under the gate lock.
                let app = app.clone();
                let id = id.to_string();
                std::thread::spawn(move || loop {
                    std::thread::sleep(std::time::Duration::from_millis(
                        BoundsGate::MIN_INTERVAL_MS,
                    ));
                    let (trailing, cont) = {
                        let mut gates = bounds_gates().lock().unwrap_or_else(|e| e.into_inner());
                        match gates.get_mut(&id) {
                            Some(gate) => {
                                let trailing = gate.poll(now_ms());
                                (trailing, gate.timer_should_continue())
                            }
                            // Webview closed mid-burst: gate gone,
                            // nothing to apply, timer ends.
                            None => (None, false),
                        }
                    };
                    if let Some(rect) = trailing {
                        let _ = apply_bounds(&app, &id, rect);
                    }
                    if !cont {
                        break;
                    }
                });
            }
            Ok(())
        }
    }
}

/// Full-area chrome views hide the account webview; the page
/// underneath is never resized (zero reflow, airspace rule).
pub fn set_account_visible(app: &AppHandle, id: &str, visible: bool) -> tauri::Result<()> {
    if let Some(wv) = app.get_webview(&account_label(id)) {
        if visible {
            wv.show()?;
        } else {
            wv.hide()?;
        }
    }
    Ok(())
}

/// Apply one core-decided tier transition to the host. `chrome_visible`
/// is true while a full-area chrome view covers the airspace, so an
/// Active character stays hidden underneath it without resizing.
/// Geometry + visibility + target page for one tier application.
pub struct TierView {
    pub rect: Rect,
    pub chrome_visible: bool,
    pub url: String,
}

pub fn apply_tier(
    app: &AppHandle,
    id: &str,
    tier: Tier,
    data_directory: std::path::PathBuf,
    view: TierView,
    proxy: &ProxyEndpoint,
) -> tauri::Result<()> {
    let TierView {
        rect,
        chrome_visible,
        url,
    } = view;
    match tier {
        Tier::Discarded => close_account_webview(app, id),
        Tier::Active | Tier::Warm | Tier::Suspended => {
            if !has_account_webview(app, id) {
                let window = app.get_window("main").ok_or(tauri::Error::WindowNotFound)?;
                create_account_webview(&window, id, data_directory, rect, proxy, &url)?;
            }
            set_account_bounds(app, id, rect)?;
            match tier {
                Tier::Active => {
                    resume(app, id);
                    set_memory_target(app, id, false);
                    set_account_visible(app, id, !chrome_visible)
                }
                Tier::Warm => {
                    resume(app, id);
                    set_memory_target(app, id, true);
                    set_account_visible(app, id, false)
                }
                Tier::Suspended => {
                    set_account_visible(app, id, false)?;
                    try_suspend(app, id);
                    Ok(())
                }
                Tier::Discarded => unreachable!(),
            }
        }
    }
}

/// Per-character summed PrivateUsage in bytes, keyed by character
/// id. Windows: BrowserProcessId per webview, one Toolhelp process
/// snapshot for the whole poll, GetProcessMemoryInfo per process,
/// summed over each browser process tree by lobby-core. Other
/// platforms return no readings (the UI shows an em dash, never a
/// fabricated number).
pub fn private_usage(app: &AppHandle, ids: &[String]) -> std::collections::HashMap<String, u64> {
    #[cfg(windows)]
    {
        windows_telemetry::private_usage(app, ids)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, ids);
        std::collections::HashMap::new()
    }
}

#[cfg(not(windows))]
fn set_memory_target(_app: &AppHandle, _id: &str, _low: bool) {}

#[cfg(not(windows))]
fn try_suspend(_app: &AppHandle, _id: &str) {}

#[cfg(not(windows))]
fn resume(_app: &AppHandle, _id: &str) {}

#[cfg(not(windows))]
fn install_com_hooks(_webview: &tauri::Webview, _proxy: &ProxyEndpoint, _id: &str) {}

#[cfg(windows)]
fn with_core<F>(app: &AppHandle, id: &str, f: F)
where
    F: FnOnce(&webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2) + Send + 'static,
{
    if let Some(wv) = app.get_webview(&account_label(id)) {
        let _ = wv.with_webview(move |platform| unsafe {
            if let Ok(core) = platform.controller().CoreWebView2() {
                f(&core);
            }
        });
    }
}

/// SetMemoryUsageTargetLevel: Low for Warm, Normal for Active
/// (ICoreWebView2_19, cast evidenced in the runtime smoke step).
#[cfg(windows)]
fn set_memory_target(app: &AppHandle, id: &str, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;
    with_core(app, id, move |core| unsafe {
        if let Ok(v19) = core.cast::<ICoreWebView2_19>() {
            let level = if low {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            };
            let _ = v19.SetMemoryUsageTargetLevel(level);
        }
    });
}

/// TrySuspend for the Suspended grace tier. Failure leaves the
/// webview hidden at Low target instead of erroring the switch;
/// core still discards it when the grace expires.
#[cfg(windows)]
fn try_suspend(app: &AppHandle, id: &str) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;
    set_memory_target(app, id, true);
    with_core(app, id, move |core| unsafe {
        if let Ok(v3) = core.cast::<ICoreWebView2_3>() {
            let handler =
                webview2_com::TrySuspendCompletedHandler::create(Box::new(|result, _ok| {
                    if let Err(e) = result {
                        crate::audit!(
                            warn,
                            "panel.suspend_error",
                            category = crate::audit::error_category(&e.to_string())
                        );
                    }
                    Ok(())
                }));
            let _ = v3.TrySuspend(&handler);
        }
    });
}

/// Resume a suspended webview before it becomes Active or Warm.
#[cfg(windows)]
fn resume(app: &AppHandle, id: &str) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;
    with_core(app, id, move |core| unsafe {
        if let Ok(v3) = core.cast::<ICoreWebView2_3>() {
            let _ = v3.Resume();
        }
    });
}

#[cfg(windows)]
fn install_com_hooks(webview: &tauri::Webview, proxy: &ProxyEndpoint, id: &str) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;

    // The token is answered only for this account's exact loopback
    // endpoint URI (strict whitelist of the two canonical forms, no
    // prefix, suffix, or host matching),
    // so a website 401 can never receive it. Background WebView2
    // service CONNECTs never raise this event (Spike 01): they reach
    // netd unauthenticated and fail closed at 407.
    let endpoint = format!("http://127.0.0.1:{}", proxy.port);
    let token = proxy.token.clone();
    let app_handle = webview.app_handle().clone();
    let account_id = id.to_string();

    let _ = webview.with_webview(move |platform| unsafe {
        let controller = platform.controller();
        let core = match controller.CoreWebView2() {
            Ok(c) => c,
            Err(e) => {
                crate::audit!(
                    error,
                    "panel.core_failed",
                    category = crate::audit::error_category(&e.to_string())
                );
                return;
            }
        };
        // Runtime cast evidence (compile success is not evidence).
        match core.cast::<ICoreWebView2_3>() {
            Ok(_) => {
                crate::audit!(debug, "panel.cast", interface = "ICoreWebView2_3", ok = true);
            }
            Err(_) => {
                crate::audit!(warn, "panel.cast", interface = "ICoreWebView2_3", ok = false);
            }
        }
        match core.cast::<ICoreWebView2_19>() {
            Ok(v19) => {
                let r =
                    v19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
                crate::audit!(
                    debug,
                    "panel.cast",
                    interface = "ICoreWebView2_19",
                    ok = true,
                    memory_target_ok = r.is_ok()
                );
            }
            Err(_) => {
                crate::audit!(warn, "panel.cast", interface = "ICoreWebView2_19", ok = false);
            }
        }
        let auth_handler = webview2_com::BasicAuthenticationRequestedEventHandler::create(
            Box::new(move |_sender, args| {
                let args = args.expect("args");
                let mut uri = windows::core::PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = uri.to_string().unwrap_or_default();
                if uri == endpoint || uri == format!("{endpoint}/") {
                    let response = args.Response()?;
                    response.SetUserName(&windows::core::HSTRING::from("lobby"))?;
                    response.SetPassword(&windows::core::HSTRING::from(token.as_str()))?;
                } else {
                    args.SetCancel(true)?;
                }
                Ok(())
            }),
        );
        let mut auth_cookie = 0i64;
        match core.cast::<ICoreWebView2_10>() {
            Ok(v10) => {
                let r = v10.add_BasicAuthenticationRequested(&auth_handler, &mut auth_cookie);
                crate::audit!(
                    debug,
                    "panel.auth_hook",
                    ok = r.is_ok()
                );
            }
            Err(_) => {
                crate::audit!(warn, "panel.cast", interface = "ICoreWebView2_10", ok = false);
            }
        }
        // NewWindowRequested (addendum A2): always handled, never
        // opened in the system browser automatically. The URI is
        // emitted to the chrome UI, which shows the full-area
        // external-link confirmation; only an explicit click
        // there opens the system browser.
        let nw_handler =
            webview2_com::NewWindowRequestedEventHandler::create(Box::new(move |_sender, args| {
                let args = args.expect("args");
                args.SetHandled(true)?;
                let mut uri = windows::core::PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = uri.to_string().unwrap_or_default();
                crate::audit!(
                    info,
                    "panel.external_link_request",
                    id = account_id,
                    target = crate::audit::host_path(&uri)
                );
                let _ = app_handle.emit(
                    "external-link",
                    serde_json::json!({ "url": uri, "id": account_id }),
                );
                Ok(())
            }));
        let mut cookie = 0i64;
        let r = core.add_NewWindowRequested(&nw_handler, &mut cookie);
        crate::audit!(debug, "panel.new_window_hook", ok = r.is_ok());
    });
}

#[cfg(windows)]
mod windows_telemetry {
    use super::account_label;
    use std::collections::HashMap;
    use tauri::Manager;

    /// Browser process id for one character webview. The COM call
    /// runs on the UI thread via `with_webview`; this telemetry
    /// thread waits on a channel with a timeout so a wedged UI
    /// thread degrades to a missing reading, never a deadlock.
    fn browser_pid(app: &tauri::AppHandle, id: &str) -> Option<u32> {
        let wv = app.get_webview(&account_label(id))?;
        let (tx, rx) = std::sync::mpsc::channel::<Option<u32>>();
        wv.with_webview(move |platform| unsafe {
            let pid = platform
                .controller()
                .CoreWebView2()
                .ok()
                .and_then(|core| {
                    let mut pid = 0u32;
                    core.BrowserProcessId(&mut pid).ok().map(|()| pid)
                })
                .filter(|pid| *pid != 0);
            let _ = tx.send(pid);
        })
        .ok()?;
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .ok()
            .flatten()
    }

    struct Handle(windows::Win32::Foundation::HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }

    /// One Toolhelp snapshot of every process: pid -> parent pid.
    fn process_parents() -> HashMap<u32, u32> {
        use windows::Win32::System::Diagnostics::ToolHelp::*;
        let mut parents = HashMap::new();
        unsafe {
            let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return parents;
            };
            let snapshot = Handle(snapshot);
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snapshot.0, &mut entry).is_ok() {
                loop {
                    parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
                    if Process32NextW(snapshot.0, &mut entry).is_err() {
                        break;
                    }
                }
            }
        }
        parents
    }

    /// PrivateUsage bytes for one process, if it can be opened.
    fn process_private_usage(pid: u32) -> Option<u64> {
        use windows::Win32::System::ProcessStatus::*;
        use windows::Win32::System::Threading::*;
        unsafe {
            let handle = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
            let mut counters = PROCESS_MEMORY_COUNTERS_EX {
                cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                ..Default::default()
            };
            GetProcessMemoryInfo(
                handle.0,
                &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
                counters.cb,
            )
            .ok()?;
            Some(counters.PrivateUsage as u64)
        }
    }

    pub fn private_usage(app: &tauri::AppHandle, ids: &[String]) -> HashMap<String, u64> {
        let roots: Vec<(String, u32)> = ids
            .iter()
            .filter_map(|id| browser_pid(app, id).map(|pid| (id.clone(), pid)))
            .collect();
        if roots.is_empty() {
            return HashMap::new();
        }
        // Exactly one snapshot per poll, shared by every character.
        let parents = process_parents();
        // Gate B item 11: open only the account browser trees,
        // never every process on the OS.
        let root_pids: Vec<u32> = roots.iter().map(|(_, pid)| *pid).collect();
        let tree = lobby_core::tier::descendant_pids(&root_pids, &parents);
        {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static LAST_TREE: AtomicUsize = AtomicUsize::new(usize::MAX);
            if LAST_TREE.swap(tree.len(), Ordering::Relaxed) != tree.len() {
                crate::audit!(
                    debug,
                    "telemetry.processes",
                    opened = tree.len(),
                    total = parents.len()
                );
            }
        }
        let mut usage: HashMap<u32, u64> = HashMap::new();
        for pid in &tree {
            if let Some(bytes) = process_private_usage(*pid) {
                usage.insert(*pid, bytes);
            }
        }
        roots
            .into_iter()
            .map(|(id, pid)| {
                let bytes = lobby_core::tier::sum_private_usage(pid, &parents, &usage);
                (id, bytes)
            })
            .collect()
    }
}
