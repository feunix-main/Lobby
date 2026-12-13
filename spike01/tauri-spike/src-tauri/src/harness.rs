//! Spike 01 RAM + leak harness (Windows CI). Clean-room, MIT.
//! Emits JSON lines to stderr and $LOBBY_SPIKE_OUT (default spike01-harness.jsonl).
//! Exit code 0 only if every leak gate passes.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::Duration;
use tauri::Manager;

pub const SERVER_PORT: u16 = 23200;
static REPORTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static PROXY_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static NEW_WINDOW: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn log_new_window(uri: String) {
    NEW_WINDOW.lock().unwrap().push(uri);
}

fn emit(v: serde_json::Value) {
    let line = v.to_string();
    eprintln!("SPIKEJSON {line}");
    let path =
        std::env::var("LOBBY_SPIKE_OUT").unwrap_or_else(|_| "spike01-harness.jsonl".to_string());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

const HEAVY: &str = "<!doctype html><html><body><div id=r></div><canvas id=c width=800 height=600></canvas><script>\
const keep=[];for(let i=0;i<24;i++){keep.push(new Uint8Array(1024*1024).fill(i));}\
let h='';for(let i=0;i<6000;i++){h+='<div style=\"padding:2px\">row '+i+' lorem ipsum dolor sit amet consectetur</div>';}\
document.getElementById('r').innerHTML=h;\
const x=document.getElementById('c').getContext('2d');for(let i=0;i<400;i++){x.fillStyle='hsl('+i+',60%,50%)';x.fillRect(i%800,i%600,120,80);}\
window.__keep=keep;document.title='heavy-ready';</script></body></html>";

const LEAK: &str = "<!doctype html><html><body><script>\
(async()=>{const out={candidates:[],canary:'pending',quic:'pending',popup:'pending'};\
try{const pc=new RTCPeerConnection({iceServers:[{urls:'stun:127.0.0.1:3478'}]});\
pc.createDataChannel('x');\
await new Promise(res=>{pc.onicecandidate=e=>{if(e.candidate){out.candidates.push(e.candidate.candidate);}else{res();}};\
pc.createOffer().then(o=>pc.setLocalDescription(o));setTimeout(res,6000);});}catch(e){out.rtcError=String(e);}\
try{const r=await fetch('http://dns-canary.lobby-spike.invalid/probe');out.canary='status '+r.status;}catch(e){out.canary='error '+e;}\
try{await fetch('https://quic-canary.lobby-spike.invalid/probe');out.quic='fetched';}catch(e){out.quic='error';}\
try{const w=window.open('http://127.0.0.1:23200/popup','_blank');out.popup=w?'opened':'blocked-null';}catch(e){out.popup='error '+e;}\
await fetch('http://127.0.0.1:23200/report',{method:'POST',body:JSON.stringify(out)});\
document.title='leak-done';})();</script></body></html>";

pub fn start_servers(proxy_ports: &[u16], tokens: &[String]) {
    // Local page/report server (loopback bypasses proxy in Chromium).
    let listener = TcpListener::bind(("127.0.0.1", SERVER_PORT)).expect("bind server");
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut buf = [0u8; 65536];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = if req.starts_with("POST /report") {
                    if let Some(i) = req.find("\r\n\r\n") {
                        REPORTS.lock().unwrap().push(req[i + 4..].to_string());
                    }
                    "{}".to_string()
                } else if req.contains("/leak") {
                    LEAK.to_string()
                } else {
                    HEAVY.to_string()
                };
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            });
        }
    });
    // Per-account CONNECT proxies recording requests, token-guarded (407).
    for (idx, (port, token)) in proxy_ports.iter().zip(tokens).enumerate() {
        let listener = TcpListener::bind(("127.0.0.1", *port)).expect("bind proxy");
        let expected = format!("Basic {}", b64(format!("lobby:{token}").as_bytes()));
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let expected = expected.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 16384];
                    let n = s.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first = req.lines().next().unwrap_or("").to_string();
                    if !req.contains(&expected) {
                        PROXY_LOG
                            .lock()
                            .unwrap()
                            .push(format!("acct{idx} 407 {first}"));
                        let _ = write!(s, "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"lobby\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        return;
                    }
                    PROXY_LOG
                        .lock()
                        .unwrap()
                        .push(format!("acct{idx} OK {first}"));
                    if first.starts_with("CONNECT") {
                        // Record hostname (DNS-at-proxy evidence), then close:
                        // TLS to a canary cannot complete, by design.
                        let _ = write!(s, "HTTP/1.1 200 Connection Established\r\n\r\n");
                    } else {
                        let body = "canary-ok";
                        let _ = write!(
                            s,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                    }
                });
            }
        });
    }
}

fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        out.push(T[(b[0] >> 2) as usize] as char);
        out.push(T[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if c.len() > 1 {
            T[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[(b[2] & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ---------- Windows process measurement ----------
#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    pub struct Proc {
        pub ppid: u32,
    }

    pub fn snapshot() -> HashMap<u32, Proc> {
        let mut map = HashMap::new();
        unsafe {
            let snap = match CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
                Ok(h) => h,
                Err(_) => return map,
            };
            let mut e = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    map.insert(
                        e.th32ProcessID,
                        Proc {
                            ppid: e.th32ParentProcessID,
                        },
                    );
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        map
    }

    pub fn private_usage(pid: u32) -> u64 {
        unsafe {
            let h = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(h) => h,
                Err(_) => return 0,
            };
            let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
            let ok = GetProcessMemoryInfo(
                h,
                &mut c as *mut _ as *mut _,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            )
            .is_ok();
            let _ = CloseHandle(h);
            if ok {
                c.PrivateUsage as u64
            } else {
                0
            }
        }
    }

    /// Sum PrivateUsage of root + descendants. Returns (root, descendants, count).
    pub fn tree_usage(map: &HashMap<u32, Proc>, root: u32) -> (u64, u64, usize) {
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        for (pid, p) in map {
            children.entry(p.ppid).or_default().push(*pid);
        }
        let mut stack = vec![root];
        let mut seen = Vec::new();
        while let Some(pid) = stack.pop() {
            if seen.contains(&pid) {
                continue;
            }
            seen.push(pid);
            if let Some(kids) = children.get(&pid) {
                stack.extend(kids);
            }
        }
        let root_bytes = private_usage(root);
        let desc: u64 = seen
            .iter()
            .filter(|&&p| p != root)
            .map(|&p| private_usage(p))
            .sum();
        (root_bytes, desc, seen.len())
    }

    /// Non-loopback UDP endpoints owned by given pids (leak evidence).
    pub fn udp_leaks(pids: &[u32]) -> Vec<String> {
        use windows::Win32::NetworkManagement::IpHelper::{
            GetExtendedUdpTable, MIB_UDPTABLE_OWNER_PID, UDP_TABLE_OWNER_PID,
        };
        let mut out = Vec::new();
        unsafe {
            let mut size: u32 = 0;
            let _ = GetExtendedUdpTable(None, &mut size, false, 2, UDP_TABLE_OWNER_PID, 0);
            if size == 0 {
                return out;
            }
            let mut buf = vec![0u8; size as usize];
            if GetExtendedUdpTable(
                Some(buf.as_mut_ptr() as *mut _),
                &mut size,
                false,
                2, // AF_INET
                UDP_TABLE_OWNER_PID,
                0,
            ) != 0
            {
                return out;
            }
            let table = &*(buf.as_ptr() as *const MIB_UDPTABLE_OWNER_PID);
            let rows =
                std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize);
            for r in rows {
                if pids.contains(&r.dwOwningPid) {
                    let a = r.dwLocalAddr.to_ne_bytes();
                    if a != [127, 0, 0, 1] && a != [0, 0, 0, 0] {
                        out.push(format!(
                            "pid {} udp {}.{}.{}.{}:{}",
                            r.dwOwningPid,
                            a[0],
                            a[1],
                            a[2],
                            a[3],
                            u16::from_be(r.dwLocalPort as u16)
                        ));
                    }
                }
            }
        }
        out
    }
}

fn browser_pid(app: &tauri::AppHandle, id: &str) -> Option<u32> {
    let wv = app.get_webview(id)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = wv.with_webview(move |platform| {
        #[cfg(windows)]
        {
            let pid = unsafe {
                platform
                    .controller()
                    .CoreWebView2()
                    .ok()
                    .and_then(|c| {
                        let mut p = 0u32;
                        c.BrowserProcessId(&mut p).ok().map(|_| p)
                    })
                    .unwrap_or(0)
            };
            let _ = tx.send(pid);
        }
        #[cfg(not(windows))]
        {
            let _ = platform;
            let _ = tx.send(0u32);
        }
    });
    rx.recv_timeout(Duration::from_secs(10))
        .ok()
        .filter(|&p| p != 0)
}

fn runtime_version(app: &tauri::AppHandle, id: &str) -> String {
    let Some(wv) = app.get_webview(id) else {
        return "unknown".into();
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = wv.with_webview(move |platform| {
        #[cfg(windows)]
        {
            let v = unsafe {
                let mut pw = windows::core::PWSTR::null();
                match platform.environment().BrowserVersionString(&mut pw) {
                    Ok(()) => pw.to_string().unwrap_or_default(),
                    Err(e) => format!("error {e}"),
                }
            };
            let _ = tx.send(v);
        }
        #[cfg(not(windows))]
        {
            let _ = platform;
            let _ = tx.send("n/a".to_string());
        }
    });
    rx.recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|_| "timeout".into())
}

fn measure(app: &tauri::AppHandle, phase: &str, ids: &[String], settle_s: u64) {
    std::thread::sleep(Duration::from_secs(settle_s));
    #[cfg(windows)]
    {
        let map = win::snapshot();
        let host_pid = std::process::id();
        let host = win::private_usage(host_pid);
        let mut accounts = Vec::new();
        let mut total: u64 = 0;
        for id in ids {
            if let Some(pid) = browser_pid(app, id) {
                let (root, desc, n) = win::tree_usage(&map, pid);
                total += root + desc;
                accounts.push(serde_json::json!({
                    "id": id, "browser_pid": pid, "processes": n,
                    "browser_root_mib": mib(root), "descendants_mib": mib(desc),
                    "total_mib": mib(root + desc)
                }));
            } else {
                accounts.push(serde_json::json!({"id": id, "missing": true}));
            }
        }
        // Main chrome webview tree, if distinct from account trees.
        let main = browser_pid(app, "main").map(|pid| {
            let (r, d, n) = win::tree_usage(&map, pid);
            serde_json::json!({"browser_pid": pid, "processes": n, "total_mib": mib(r + d)})
        });
        emit(serde_json::json!({
            "kind": "ram", "phase": phase, "settle_s": settle_s,
            "host_process_mib": mib(host), "main_chrome": main,
            "accounts_total_mib": mib(total), "accounts": accounts
        }));
    }
    #[cfg(not(windows))]
    {
        let _ = (app, phase, ids);
        emit(serde_json::json!({"kind":"ram","phase":phase,"unsupported":"non-windows"}));
    }
}

fn mib(b: u64) -> f64 {
    (b as f64 / 1048576.0 * 10.0).round() / 10.0
}

fn com_action(app: &tauri::AppHandle, id: &str, action: &'static str) {
    if let Some(wv) = app.get_webview(id) {
        let _ = wv.with_webview(move |platform| {
            #[cfg(windows)]
            unsafe {
                use webview2_com::Microsoft::Web::WebView2::Win32::*;
                use windows::core::Interface;
                let controller = platform.controller();
                if let Ok(core) = controller.CoreWebView2() {
                    match action {
                        "low" => {
                            if let Ok(v) = core.cast::<ICoreWebView2_19>() {
                                let _ = v.SetMemoryUsageTargetLevel(
                                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
                                );
                            }
                        }
                        "normal" => {
                            if let Ok(v) = core.cast::<ICoreWebView2_19>() {
                                let _ = v.SetMemoryUsageTargetLevel(
                                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
                                );
                            }
                        }
                        "suspend" => {
                            let _ = controller.SetIsVisible(false);
                            if let Ok(v) = core.cast::<ICoreWebView2_3>() {
                                let handler = webview2_com::TrySuspendCompletedHandler::create(
                                    Box::new(|_sender, ok| {
                                        eprintln!("spike01: TrySuspend completed ok={ok:?}");
                                        Ok(())
                                    }),
                                );
                                let r = v.TrySuspend(&handler);
                                eprintln!("spike01: TrySuspend -> {r:?}");
                            }
                        }
                        _ => {}
                    }
                }
            }
            #[cfg(not(windows))]
            let _ = (platform, action);
        });
    }
}

pub async fn run(app: tauri::AppHandle, ids: Vec<String>) -> i32 {
    emit(serde_json::json!({"kind":"start","accounts":ids.len(),
        "page":"local heavy page: 24MiB JS heap + 6000 DOM rows + canvas, served on 127.0.0.1"}));
    measure(&app, "baseline_chrome_only", &[], 5);
    crate::spawn_accounts_now(&app).await;
    emit(
        serde_json::json!({"kind":"runtime","webview2_version":runtime_version(&app,"account-0")}),
    );
    // Navigate all accounts to the heavy page.
    for id in &ids {
        if let Some(wv) = app.get_webview(id) {
            let _ = wv.navigate(
                format!("http://127.0.0.1:{SERVER_PORT}/heavy")
                    .parse()
                    .unwrap(),
            );
        }
    }
    measure(&app, "all14_normal_pass1", &ids, 20);
    measure(&app, "all14_normal_pass2", &ids, 10);
    // Tiered: 0 Active, 1-2 Warm(Low), 3-13 Suspended.
    for (i, id) in ids.iter().enumerate() {
        match i {
            0 => {
                com_action(&app, id, "normal");
                let _ = crate::show(&app, id, true);
            }
            1 | 2 => {
                com_action(&app, id, "low");
                let _ = crate::show(&app, id, false);
            }
            _ => {
                let _ = crate::show(&app, id, false);
                com_action(&app, id, "suspend");
            }
        }
    }
    measure(&app, "tiered_1active_2warm_11suspended_pass1", &ids, 30);
    measure(&app, "tiered_1active_2warm_11suspended_pass2", &ids, 10);

    for id in &ids[3..6] {
        if let Some(wv) = app.get_webview(id) {
            let id2 = id.clone();
            let _ = wv.with_webview(move |platform| {
                #[cfg(windows)]
                unsafe {
                    use webview2_com::Microsoft::Web::WebView2::Win32::*;
                    use windows::core::Interface;
                    if let Ok(core) = platform.controller().CoreWebView2() {
                        if let Ok(v) = core.cast::<ICoreWebView2_3>() {
                            let mut b = windows::core::BOOL(0);
                            let r = v.IsSuspended(&mut b);
                            eprintln!("spike01: {id2} IsSuspended={} ({r:?})", b.as_bool());
                        }
                    }
                }
                #[cfg(not(windows))]
                let _ = (platform, &id2);
            });
        }
    }
    std::thread::sleep(Duration::from_secs(2));
    // ---- Leak gate on account-0 ----
    let mut failures: Vec<String> = Vec::new();
    if let Some(wv) = app.get_webview("account-0") {
        let _ = wv.navigate(
            format!("http://127.0.0.1:{SERVER_PORT}/leak")
                .parse()
                .unwrap(),
        );
    }
    let mut report = String::new();
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(500));
        if let Some(r) = REPORTS.lock().unwrap().last() {
            report = r.clone();
            break;
        }
    }
    if report.is_empty() {
        failures.push("leak page never reported".into());
    }
    let parsed: serde_json::Value = serde_json::from_str(&report).unwrap_or(serde_json::json!({}));
    let cands: Vec<String> = parsed["candidates"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    // Any host/srflx candidate with a non-loopback, non-mDNS address is a leak.
    for c in &cands {
        let parts: Vec<&str> = c.split_whitespace().collect();
        if parts.len() >= 8 {
            let addr = parts[4];
            let typ = parts[7];
            let ok = addr == "127.0.0.1" || addr.ends_with(".local") || typ == "relay";
            if !ok {
                failures.push(format!("ICE candidate leak: {c}"));
            }
        }
    }
    #[cfg(windows)]
    {
        let pids: Vec<u32> = ids.iter().filter_map(|id| browser_pid(&app, id)).collect();
        // Include descendants: collect from snapshot.
        let map = win::snapshot();
        let mut all = pids.clone();
        for (pid, p) in &map {
            if pids.contains(&p.ppid) {
                all.push(*pid);
            }
        }
        for leak in win::udp_leaks(&all) {
            failures.push(format!("non-loopback UDP endpoint: {leak}"));
        }
    }
    let proxy = PROXY_LOG.lock().unwrap().clone();
    let dns_ok = proxy
        .iter()
        .any(|l| l.contains("dns-canary.lobby-spike.invalid"));
    if !dns_ok {
        failures.push("DNS canary hostname never reached CONNECT proxy".into());
    }
    let quic_connect = proxy
        .iter()
        .any(|l| l.contains("CONNECT quic-canary.lobby-spike.invalid"));
    if !quic_connect {
        failures.push("HTTPS canary did not arrive as TCP CONNECT (QUIC bypass suspected)".into());
    }
    std::thread::sleep(Duration::from_secs(2));
    let nw = NEW_WINDOW.lock().unwrap().clone();
    if nw.is_empty() {
        failures.push("NewWindowRequested never fired for window.open".into());
    }
    emit(serde_json::json!({
        "kind":"leak","candidates":cands,"report":parsed,
        "proxy_log":proxy,"new_window_requested":nw,
        "dns_at_proxy":dns_ok,"https_via_connect_tcp":quic_connect,
        "method":"ICE candidate inspection + non-loopback UDP endpoint table for browser process trees + proxy hostname log; QUIC evidence is CONNECT arrival under --disable-quic (no HTTP/3 server in harness)",
        "failures":failures
    }));

    // Discarded tier: close suspended accounts, measure remainder.
    for id in &ids[3..] {
        if let Some(wv) = app.get_webview(id) {
            let _ = wv.close();
        }
    }
    measure(&app, "discarded_11_closed_1active_2warm", &ids[..3], 15);
    emit(serde_json::json!({"kind":"done","leak_failures":failures.len()}));
    if failures.is_empty() {
        0
    } else {
        1
    }
}
