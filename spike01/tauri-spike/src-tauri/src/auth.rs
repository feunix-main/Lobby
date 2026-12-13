//! Spike 01 proxy-auth navigation harness (Windows CI). Clean-room, MIT.
//! Verifies BasicAuthenticationRequested token presentation on real
//! top-level navigation classes through the authenticated loopback
//! proxy: HTML, redirect chain, subresources, fetch/XHR, POST body,
//! WebSocket upgrade, HTTPS CONNECT, plus negatives (wrong token,
//! origin 401 must never receive the proxy token).
//! Method: local HTTP origin on 127.0.0.1 behind fake
//! *.lobby-spike.invalid hostnames; the proxy forwards absolute-form
//! requests to the origin and tunnels CONNECT. No external network,
//! no TLS origin (CONNECT auth evidence is the tunnel request itself).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::Duration;
use tauri::Manager;

pub const ORIGIN_PORT: u16 = 23201;
static ORIGIN_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static AUTH_REPORT: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn record_auth_report(body: String) {
    AUTH_REPORT.lock().unwrap().push(body);
}

const NAV_PAGE: &str = "<!doctype html><html><head><script src=\"/sub.js\"></script></head><body>\
<img src=\"/img.png\">\
<script>(async()=>{const out={landed:location.href,subjs:window.__subjs||'missing'};\
try{const r=await fetch('/api/fetch');out.fetch=r.status+':'+await r.text();}catch(e){out.fetch='error '+e;}\
try{out.xhr=await new Promise((res,rej)=>{const x=new XMLHttpRequest();x.open('GET','/api/xhr');x.onload=()=>res(x.status+':'+x.responseText);x.onerror=()=>rej('xhr-error');x.send();});}catch(e){out.xhr='error '+e;}\
try{const r=await fetch('/api/post',{method:'POST',body:'post-body-42'});out.post=r.status+':'+await r.text();}catch(e){out.post='error '+e;}\
try{out.ws=await new Promise((res,rej)=>{const w=new WebSocket('ws://auth2.lobby-spike.invalid:23201/ws');const t=setTimeout(()=>rej('ws-timeout'),8000);w.onopen=()=>w.send('ping-auth');w.onmessage=m=>{clearTimeout(t);res('msg:'+m.data);w.close();};w.onerror=()=>{clearTimeout(t);rej('ws-error');};});}catch(e){out.ws='error '+e;}\
try{const r=await fetch('/api/unauth');out.unauth='status '+r.status;}catch(e){out.unauth='error '+e;}\
try{await fetch('https://connect-canary.lobby-spike.invalid/probe');out.connect='fetched';}catch(e){out.connect='error';}\
await fetch('/report-auth',{method:'POST',body:JSON.stringify(out)});\
document.title='auth-done';})();</script></body></html>";

fn read_request(s: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]).to_string();
            let len: usize = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.eq_ignore_ascii_case("content-length") {
                        v.trim().parse().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            if buf.len() >= pos + 4 + len {
                return Some((head, buf[pos + 4..pos + 4 + len].to_vec()));
            }
        }
        if buf.len() > 131072 {
            return None;
        }
        match s.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.eq_ignore_ascii_case(name) {
            Some(v.trim())
        } else {
            None
        }
    })
}

pub fn start_origin() {
    let listener = TcpListener::bind(("127.0.0.1", ORIGIN_PORT)).expect("bind origin");
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            std::thread::spawn(move || handle_origin(s));
        }
    });
}

fn handle_origin(mut s: TcpStream) {
    let Some((head, body)) = read_request(&mut s) else {
        return;
    };
    let first = head.lines().next().unwrap_or("").to_string();
    let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
    let authz = header(&head, "authorization").unwrap_or("");
    // Never log credential values; only whether the proxy token leaked.
    let leak = authz.contains("spike-token");
    ORIGIN_LOG.lock().unwrap().push(format!(
        "origin {first} authorization_present={} proxy_token_leaked={leak}",
        !authz.is_empty()
    ));
    if path == "/report-auth" {
        record_auth_report(String::from_utf8_lossy(&body).to_string());
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        return;
    }
    if path == "/ws" {
        if let Some(key) = header(&head, "sec-websocket-key") {
            let accept = ws_accept(key);
            let _ = write!(s, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
            if let Some(payload) = read_ws_frame(&mut s) {
                let msg = format!("ws-echo:{payload}");
                let mut frame = vec![0x81u8, msg.len() as u8];
                frame.extend_from_slice(msg.as_bytes());
                let _ = s.write_all(&frame);
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        return;
    }
    let (status, ctype, resp, extra): (&str, &str, String, String) = match path.as_str() {
        "/start" => (
            "302 Found",
            "text/plain",
            String::new(),
            "Location: http://auth2.lobby-spike.invalid:23201/nav\r\n".into(),
        ),
        "/nav" => ("200 OK", "text/html", NAV_PAGE.to_string(), String::new()),
        "/sub.js" => (
            "200 OK",
            "text/javascript",
            "window.__subjs='loaded';".into(),
            String::new(),
        ),
        "/img.png" => (
            "200 OK",
            "image/png",
            "not-a-real-png".into(),
            String::new(),
        ),
        "/api/fetch" => ("200 OK", "text/plain", "fetch-ok".into(), String::new()),
        "/api/xhr" => ("200 OK", "text/plain", "xhr-ok".into(), String::new()),
        "/api/post" => (
            "200 OK",
            "text/plain",
            format!("post-echo:{}", String::from_utf8_lossy(&body)),
            String::new(),
        ),
        "/api/unauth" => (
            "401 Unauthorized",
            "text/plain",
            "origin-auth-required".into(),
            "WWW-Authenticate: Basic realm=\"origin\"\r\n".into(),
        ),
        _ => ("404 Not Found", "text/plain", "nf".into(), String::new()),
    };
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{resp}",
        resp.len()
    );
}

fn read_ws_frame(s: &mut TcpStream) -> Option<String> {
    let mut h = [0u8; 2];
    s.read_exact(&mut h).ok()?;
    let masked = h[1] & 0x80 != 0;
    let mut len = (h[1] & 0x7f) as usize;
    if len == 126 {
        let mut b = [0u8; 2];
        s.read_exact(&mut b).ok()?;
        len = u16::from_be_bytes(b) as usize;
    }
    let mut mask = [0u8; 4];
    if masked {
        s.read_exact(&mut mask).ok()?;
    }
    let mut payload = vec![0u8; len];
    s.read_exact(&mut payload).ok()?;
    if masked {
        for (i, p) in payload.iter_mut().enumerate() {
            *p ^= mask[i % 4];
        }
    }
    Some(String::from_utf8_lossy(&payload).to_string())
}

fn ws_accept(key: &str) -> String {
    let digest = sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
    crate::harness::b64(&digest)
}

/// Minimal SHA-1 (FIPS 180-1) for the WebSocket handshake only.
fn sha1(input: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bitlen = (input.len() as u64) * 8;
    let mut msg = input.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bitlen.to_be_bytes());
    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// Authenticated CONNECT/absolute-form proxy connection handler.
/// Logs class evidence without credential values.
pub fn handle_proxy_conn(mut s: TcpStream, idx: usize, expected: &str) {
    let Some((head, body)) = read_request(&mut s) else {
        return;
    };
    let first = head.lines().next().unwrap_or("").to_string();
    let proxy_auth = header(&head, "proxy-authorization").unwrap_or("");
    if proxy_auth != expected {
        crate::harness::record_proxy(format!(
            "acct{idx} 407 {first} auth_present={}",
            !proxy_auth.is_empty()
        ));
        let _ = write!(s, "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"lobby\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    crate::harness::record_proxy(format!("acct{idx} OK {first}"));
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if method == "CONNECT" {
        let _ = write!(s, "HTTP/1.1 200 Connection Established\r\n\r\n");
        // Relay only the WebSocket tunnel (origin port); canary
        // CONNECTs close after 200 so TLS fails fast, by design.
        if target.ends_with(&format!(":{ORIGIN_PORT}")) {
            if let Ok(origin) = TcpStream::connect(("127.0.0.1", ORIGIN_PORT)) {
                relay(s, origin);
            }
        }
        return;
    }
    // Absolute-form http://host[:port]/path -> local origin.
    let path = target
        .strip_prefix("http://")
        .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
        .unwrap_or("/")
        .to_string();
    let Ok(mut origin) = TcpStream::connect(("127.0.0.1", ORIGIN_PORT)) else {
        return;
    };
    let mut fwd = format!("{method} {path} HTTP/1.1\r\n");
    for line in head.lines().skip(1) {
        let name = line.split(':').next().unwrap_or("");
        if name.eq_ignore_ascii_case("proxy-authorization")
            || name.eq_ignore_ascii_case("proxy-connection")
        {
            continue;
        }
        fwd.push_str(line);
        fwd.push_str("\r\n");
    }
    fwd.push_str("\r\n");
    if origin.write_all(fwd.as_bytes()).is_err() || origin.write_all(&body).is_err() {
        return;
    }
    relay(s, origin);
}

fn relay(client: TcpStream, origin: TcpStream) {
    let (Ok(mut c_read), Ok(mut o_write)) = (client.try_clone(), origin.try_clone()) else {
        return;
    };
    let up = std::thread::spawn(move || {
        let _ = std::io::copy(&mut c_read, &mut o_write);
        let _ = o_write.shutdown(std::net::Shutdown::Write);
    });
    let mut o_read = origin;
    let mut c_write = client;
    let _ = std::io::copy(&mut o_read, &mut c_write);
    let _ = c_write.shutdown(std::net::Shutdown::Write);
    let _ = up.join();
}

fn wrong_token_probe(proxy_port: u16) -> bool {
    // Direct TCP: wrong token must get 407, correct-shape request.
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", proxy_port)) else {
        return false;
    };
    let bad = format!("Basic {}", crate::harness::b64(b"lobby:wrong-token-value"));
    let req = format!(
        "GET http://auth.lobby-spike.invalid:{ORIGIN_PORT}/nav HTTP/1.1\r\nHost: auth.lobby-spike.invalid\r\nProxy-Authorization: {bad}\r\nConnection: close\r\n\r\n"
    );
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 1024];
    let n = s.read(&mut buf).unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).contains("407")
}

/// Run the navigation-auth phase on account-0. Returns gate failures.
pub fn run_phase(app: &tauri::AppHandle, proxy_port: u16) -> Vec<String> {
    let mut failures: Vec<String> = Vec::new();
    let wrong_rejected = wrong_token_probe(proxy_port);
    if !wrong_rejected {
        failures.push("wrong proxy token was not rejected with 407".into());
    }
    let proxy_before = crate::harness::proxy_log().len();
    if let Some(wv) = app.get_webview("account-0") {
        let _ = wv.navigate(
            format!("http://auth.lobby-spike.invalid:{ORIGIN_PORT}/start")
                .parse()
                .unwrap(),
        );
    }
    let mut report = String::new();
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(500));
        if let Some(r) = AUTH_REPORT.lock().unwrap().last() {
            report = r.clone();
            break;
        }
    }
    std::thread::sleep(Duration::from_secs(3));
    if report.is_empty() {
        failures.push("auth navigation page never reported".into());
    }
    let parsed: serde_json::Value = serde_json::from_str(&report).unwrap_or(serde_json::json!({}));
    let proxy_all = crate::harness::proxy_log();
    let proxy: Vec<String> = proxy_all[proxy_before.min(proxy_all.len())..].to_vec();
    let origin = ORIGIN_LOG.lock().unwrap().clone();
    let ok = |needle: &str| {
        proxy
            .iter()
            .any(|l| l.contains(" OK ") && l.contains(needle))
    };
    let classes = serde_json::json!({
        "top_level_navigation": ok("/start"),
        "redirect_chain": ok("auth2.lobby-spike.invalid") && ok("/nav"),
        "subresource_script": ok("/sub.js"),
        "subresource_img": ok("/img.png"),
        "fetch": ok("/api/fetch"),
        "xhr": ok("/api/xhr"),
        "post": ok("POST") && ok("/api/post"),
        "websocket_upgrade": ok(&format!("CONNECT auth2.lobby-spike.invalid:{ORIGIN_PORT}")) && origin.iter().any(|l| l.contains("GET /ws")),
        "https_connect": ok("CONNECT connect-canary.lobby-spike.invalid"),
    });
    for (name, v) in classes.as_object().unwrap() {
        if v.as_bool() != Some(true) {
            failures.push(format!("proxy token not presented for class {name}"));
        }
    }
    if parsed["fetch"].as_str() != Some("200:fetch-ok") {
        failures.push(format!("fetch result unexpected: {}", parsed["fetch"]));
    }
    if parsed["xhr"].as_str() != Some("200:xhr-ok") {
        failures.push(format!("xhr result unexpected: {}", parsed["xhr"]));
    }
    if parsed["post"].as_str() != Some("200:post-echo:post-body-42") {
        failures.push(format!("post result unexpected: {}", parsed["post"]));
    }
    if parsed["ws"].as_str() != Some("msg:ws-echo:ping-auth") {
        failures.push(format!("websocket result unexpected: {}", parsed["ws"]));
    }
    if parsed["subjs"].as_str() != Some("loaded") {
        failures.push(format!(
            "subresource script not loaded: {}",
            parsed["subjs"]
        ));
    }
    let leaked = origin.iter().any(|l| l.contains("proxy_token_leaked=true"));
    if leaked {
        failures.push("proxy token leaked to origin Authorization header".into());
    }
    // Background service CONNECTs: report only, not gated.
    let bg_407 = proxy_all
        .iter()
        .filter(|l| l.contains(" 407 ") && !l.contains("lobby-spike.invalid"))
        .count();
    let bg_ok = proxy_all
        .iter()
        .filter(|l| l.contains(" OK ") && !l.contains("lobby-spike.invalid"))
        .count();
    crate::harness::emit(serde_json::json!({
        "kind":"proxy_auth_navigation",
        "method":"local HTTP origin behind fake *.lobby-spike.invalid hostnames, absolute-form forwarding + CONNECT tunnel; no TLS origin",
        "classes_token_presented": classes,
        "page_report": parsed,
        "wrong_token_rejected_407": wrong_rejected,
        "proxy_token_leaked_to_origin": leaked,
        "background_service_proxy_407_count": bg_407,
        "background_service_proxy_ok_count": bg_ok,
        "proxy_log_phase": proxy,
        "origin_log": origin,
        "failures": failures
    }));
    failures
}
