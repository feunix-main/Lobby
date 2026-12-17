//! Per-Character quota, read from inside the logged-in account
//! page (Feunix decision 2026-12-17, reference approach accepted
//! with safeguards). The page's own runtime is asked for its
//! subscription data; nothing is extracted from the page besides
//! quota percent, status, reset time, and plan name, and no
//! cookie or credential ever leaves the webview. A successful
//! reading throttles the next probe for a quarter hour, a plain
//! failure retries after a few minutes, and an auth or
//! checkpoint answer waits the full quarter hour, so there is
//! never a retry storm. Failures keep the last known reading
//! and record a plain error category for the sidebar tooltip
//! and the audit log. Clean-room, MIT.

/// Minimum gap after a successful quota reading.
pub const QUOTA_INTERVAL_MS: u64 = 15 * 60 * 1000;
/// Retry gap after a plain failure (page still loading, runtime
/// shape changed, usage not found): soon enough to recover on
/// its own, far from a storm.
pub const QUOTA_RETRY_MS: u64 = 3 * 60 * 1000;
/// Retry gap after an auth/checkpoint answer: the account needs
/// the user, not more probes.
pub const QUOTA_AUTH_RETRY_MS: u64 = 15 * 60 * 1000;

/// How the last probe attempt ended, for throttle purposes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptKind {
    Success,
    Failure,
    Auth,
}

impl AttemptKind {
    fn interval_ms(self) -> u64 {
        match self {
            AttemptKind::Success => QUOTA_INTERVAL_MS,
            AttemptKind::Failure => QUOTA_RETRY_MS,
            AttemptKind::Auth => QUOTA_AUTH_RETRY_MS,
        }
    }
}

/// A probe is due when the Character is live (Active/Warm, the
/// caller checks the tier), no reading is younger than the
/// success interval, and the last attempt's own interval has
/// passed. Activation uses the same rule, so selecting a
/// Character refreshes only stale quota.
pub fn quota_due(
    last_reading_ms: Option<u64>,
    last_attempt: Option<(u64, AttemptKind)>,
    now_ms: u64,
) -> bool {
    if let Some(t) = last_reading_ms {
        if now_ms.saturating_sub(t) < QUOTA_INTERVAL_MS {
            return false;
        }
    }
    match last_attempt {
        None => true,
        Some((t, kind)) => now_ms.saturating_sub(t) >= kind.interval_ms(),
    }
}

/// Map a raw probe error word or message to a stable category.
/// Categories are the only error detail that leaves the page:
/// no page content, message text, or identifiers are kept.
pub fn error_category(raw: &str) -> &'static str {
    let m = raw.to_ascii_lowercase();
    match m.as_str() {
        "runtime-missing" => "runtime-missing",
        "action-missing" => "action-missing",
        "preload-missing" => "preload-missing",
        "module-missing" => "module-missing",
        "usage-missing" => "usage-missing",
        "origin" => "origin",
        "busy" => "busy",
        "timeout" => "timeout",
        "eval-failed" => "eval-failed",
        _ if m.contains("checkpoint") || m.contains("captcha") => "checkpoint",
        _ if m.contains("401")
            || m.contains("403")
            || m.contains("unauthorized")
            || m.contains("forbidden")
            || m.contains("auth")
            || m.contains("login")
            || m.contains("signed in") =>
        {
            "auth-required"
        }
        _ if m.contains("timed out") || m.contains("timeout") => "timeout",
        _ if m.contains("fetch") || m.contains("network") || m.contains("offline") => "network",
        _ => "script-error",
    }
}

/// Plain-English label for a category, shown in the sidebar
/// quota tooltip when no reading could be taken yet.
pub fn error_label(category: &str) -> &'static str {
    match category {
        "runtime-missing" => "page runtime not ready",
        "action-missing" => "subscription action not found on the page",
        "preload-missing" => "page preload data not found",
        "module-missing" => "subscription module not found on the page",
        "usage-missing" => "page answered without usage data",
        "auth-required" => "not signed in on this Character",
        "checkpoint" => "account checkpoint needs attention",
        "origin" => "page is not on muse.ai yet",
        "busy" => "a quota check is already running",
        "timeout" => "page did not answer in time",
        "eval-failed" => "page could not be asked",
        "network" => "network error while asking the page",
        _ => "page check failed",
    }
}

/// Categories that only mean "the page was not ready yet": the
/// panel had not navigated to muse.ai (origin), the page
/// runtime was still its pre-load queue (runtime-missing), or
/// an earlier probe is still running (busy). The host retries
/// these within seconds instead of recording a failure that
/// throttles the next probe for minutes: on Feunix's laptop
/// both startup and select probes fired before the page was
/// ready and the sidebar stayed a dash.
pub fn retryable_soon(category: &str) -> bool {
    matches!(category, "origin" | "runtime-missing" | "busy")
}

/// Attempt kind for a finished probe, from its error category.
pub fn attempt_kind(error: Option<&str>) -> AttemptKind {
    match error {
        None => AttemptKind::Success,
        Some("auth-required" | "checkpoint") => AttemptKind::Auth,
        Some(_) => AttemptKind::Failure,
    }
}

/// One quota reading, persisted in roster.json with the Character.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct QuotaReading {
    /// Percent of quota remaining, 0..=100. None only when the
    /// plan reports no numeric usage (for example unlimited).
    pub percent_left: Option<u8>,
    /// Service quota status word, kept verbatim but length-capped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// When the quota window resets, epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at_ms: Option<u64>,
    /// Plan or tier name, length-capped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// When this reading was taken, epoch milliseconds.
    pub fetched_at_ms: u64,
}

/// Diagnostic counts from one probe: how much of the page was
/// scanned and which path answered. Counts and category words
/// only, never page content; this is what the audit log records.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProbeDiag {
    pub scripts_scanned: u64,
    pub chunks_scanned: u64,
    pub modules_scanned: u64,
    pub action_found: bool,
    pub preload_found: bool,
    pub module_found: bool,
    /// preload / module / call-server / none
    pub path: String,
}

/// Outcome of one probe: a reading, or an error category.
#[derive(Clone, Debug)]
pub struct ProbeReport {
    pub reading: Option<QuotaReading>,
    pub error: Option<&'static str>,
    pub diag: ProbeDiag,
}

impl ProbeReport {
    pub fn failed(category: &'static str) -> Self {
        ProbeReport {
            reading: None,
            error: Some(category),
            diag: ProbeDiag {
                path: "none".to_string(),
                ..ProbeDiag::default()
            },
        }
    }
}

fn capped(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.chars().take(48).collect())
    }
}

fn find_usage(
    value: &serde_json::Value,
    depth: u8,
) -> Option<&serde_json::Map<String, serde_json::Value>> {
    if depth > 6 {
        return None;
    }
    match value {
        serde_json::Value::Object(map) => {
            let has_usage = ["percentUsed", "percent_used", "quotaStatus", "quota_status"]
                .iter()
                .any(|k| map.contains_key(*k));
            if has_usage {
                return Some(map);
            }
            map.values().find_map(|v| find_usage(v, depth + 1))
        }
        serde_json::Value::Array(items) => items.iter().find_map(|v| find_usage(v, depth + 1)),
        _ => None,
    }
}

fn find_string(value: &serde_json::Value, keys: &[&str], depth: u8) -> Option<String> {
    if depth > 6 {
        return None;
    }
    match value {
        serde_json::Value::Object(map) => {
            for key in keys {
                if let Some(serde_json::Value::String(s)) = map.get(*key) {
                    if let Some(s) = capped(s) {
                        return Some(s);
                    }
                }
            }
            map.values().find_map(|v| find_string(v, keys, depth + 1))
        }
        serde_json::Value::Array(items) => {
            items.iter().find_map(|v| find_string(v, keys, depth + 1))
        }
        _ => None,
    }
}

fn epoch_ms(value: &serde_json::Value) -> Option<u64> {
    let n = value.as_f64()?;
    if !n.is_finite() || n <= 0.0 {
        return None;
    }
    // Seconds and milliseconds both appear in service payloads;
    // the script normalizes date strings to milliseconds first.
    let ms = if n < 100_000_000_000.0 { n * 1000.0 } else { n };
    Some(ms as u64)
}

fn find_reset(value: &serde_json::Value, depth: u8) -> Option<u64> {
    if depth > 6 {
        return None;
    }
    match value {
        serde_json::Value::Object(map) => {
            for (key, v) in map {
                let k = key.to_ascii_lowercase();
                if k.contains("reset") || k.contains("renew") || k.contains("periodend") {
                    if let Some(ms) = epoch_ms(v) {
                        return Some(ms);
                    }
                }
            }
            map.values().find_map(|v| find_reset(v, depth + 1))
        }
        serde_json::Value::Array(items) => items.iter().find_map(|v| find_reset(v, depth + 1)),
        _ => None,
    }
}

/// Map one subscription payload (as extracted by the in-page
/// probe) to a reading. Returns None when the payload carries
/// no usage data at all: the caller keeps the last known
/// reading instead of overwriting it with a guess.
pub fn parse_quota_payload(payload: &serde_json::Value, now_ms: u64) -> Option<QuotaReading> {
    if payload.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        return None;
    }
    let usage = find_usage(payload, 0)?;
    let percent_used = usage
        .get("percentUsed")
        .or_else(|| usage.get("percent_used"))
        .and_then(|v| v.as_f64())
        .filter(|n| n.is_finite());
    let status = usage
        .get("quotaStatus")
        .or_else(|| usage.get("quota_status"))
        .or_else(|| usage.get("state"))
        .and_then(|v| v.as_str())
        .and_then(capped);
    let unlimited = status
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("unlimited"));
    let percent_left = match percent_used {
        Some(used) => Some((100.0 - used).round().clamp(0.0, 100.0) as u8),
        None if unlimited => None,
        None => return None,
    };
    Some(QuotaReading {
        percent_left,
        status,
        reset_at_ms: find_reset(payload, 0),
        plan: find_string(
            payload,
            &["planName", "plan_name", "tierName", "tier_name"],
            0,
        ),
        fetched_at_ms: now_ms,
    })
}

fn parse_diag(payload: &serde_json::Value) -> ProbeDiag {
    let diag = payload.get("diag");
    let num = |key: &str| {
        diag.and_then(|d| d.get(key))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    };
    let flag = |key: &str| {
        diag.and_then(|d| d.get(key))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    };
    ProbeDiag {
        scripts_scanned: num("scriptsScanned"),
        chunks_scanned: num("chunksScanned"),
        modules_scanned: num("modulesScanned"),
        action_found: flag("actionFound"),
        preload_found: flag("preloadFound"),
        module_found: flag("moduleFound"),
        path: diag
            .and_then(|d| d.get("path"))
            .and_then(|v| v.as_str())
            .and_then(capped)
            .unwrap_or_else(|| "none".to_string()),
    }
}

/// Full probe outcome from the JSON the in-page script leaves
/// behind: reading or error category, plus diagnostic counts.
pub fn parse_probe_payload(payload: &serde_json::Value, now_ms: u64) -> ProbeReport {
    let diag = parse_diag(payload);
    if let Some(reading) = parse_quota_payload(payload, now_ms) {
        return ProbeReport {
            reading: Some(reading),
            error: None,
            diag,
        };
    }
    let raw = payload
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("usage-missing");
    ProbeReport {
        reading: None,
        error: Some(error_category(raw)),
        diag,
    }
}

/// In-page probe, evaluated inside the account webview. It only
/// runs on the muse.ai origin and asks the page's own runtime
/// for the subscription data the page itself loads, trying the
/// paths the page offers, in order:
///
/// 1. Scan the Turbopack chunk registry already on the page:
///    module function sources name the subscription action, the
///    module that defines it, and the preload module that loads
///    account settings ahead of the UI.
/// 2. Scan the site's own script bundles (bounded) for the same
///    references when the registry did not yield them.
/// 3. Load the preload module through the runtime and inspect
///    what its preload call returns; then the subscription
///    module's own function; then the runtime's server-action
///    caller with the discovered action reference. No reference
///    is hardcoded: everything is discovered from the page in
///    this session and cached on the page only.
///
/// The probe first waits (bounded) for the page runtime to
/// finish loading: before that, its global is only a queue
/// and asking it runs nothing. Responses are inspected
/// recursively for usage fields. The
/// result left on `window.__lobbyQuotaResult` carries only the
/// usage summary, an error category, and diagnostic counts,
/// never page content. The script returns immediately and
/// never navigates the page.
pub const QUOTA_PROBE_SCRIPT: &str = r#"
(() => {
  if (location.hostname !== "muse.ai") return "origin";
  if (window.__lobbyQuotaBusy) return "busy";
  window.__lobbyQuotaBusy = true;
  window.__lobbyQuotaResult = null;
  const diag = {
    scriptsScanned: 0, chunksScanned: 0, modulesScanned: 0,
    actionFound: false, preloadFound: false, moduleFound: false,
    path: "none"
  };
  const done = (value) => {
    value.diag = diag;
    window.__lobbyQuotaResult = JSON.stringify(value);
    window.__lobbyQuotaBusy = false;
  };
  const pickReset = (node, depth) => {
    if (!node || typeof node !== "object" || depth > 8) return null;
    for (const [key, value] of Object.entries(node)) {
      if (/reset|renew|periodend/i.test(key)) {
        if (typeof value === "number" && value > 0) return value;
        if (typeof value === "string") {
          const parsed = Date.parse(value);
          if (!Number.isNaN(parsed)) return parsed;
        }
      }
    }
    for (const value of Object.values(node)) {
      const found = pickReset(value, depth + 1);
      if (found !== null) return found;
    }
    return null;
  };
  const pickUsage = (node, depth) => {
    if (typeof node === "string" && depth === 0) {
      try { node = JSON.parse(node); } catch (_) { return null; }
    }
    if (!node || typeof node !== "object" || depth > 8) return null;
    if ("percentUsed" in node || "percent_used" in node ||
        "quotaStatus" in node || "quota_status" in node) return node;
    for (const value of Object.values(node)) {
      const found = pickUsage(value, depth + 1);
      if (found) return found;
    }
    return null;
  };
  const pickPlan = (node, depth) => {
    if (!node || typeof node !== "object" || depth > 8) return null;
    if (node.tier && typeof node.tier.name === "string") return node.tier.name;
    for (const value of Object.values(node)) {
      const found = pickPlan(value, depth + 1);
      if (found) return found;
    }
    return null;
  };
  const usageOf = (result) => {
    const usage = pickUsage(result, 0);
    if (!usage) return null;
    return {
      ok: true,
      usage: {
        percentUsed: usage.percentUsed ?? usage.percent_used ?? null,
        quotaStatus: usage.quotaStatus ?? usage.quota_status ?? usage.state ?? null,
        resetAtMs: pickReset(result, 0)
      },
      planName: pickPlan(result, 0)
    };
  };
  const classify = (error) => {
    const text = String((error && error.message) || error || "").toLowerCase();
    if (/checkpoint|captcha/.test(text)) return "checkpoint";
    if (/401|403|unauthorized|forbidden|auth|login|signed in/.test(text)) {
      return "auth-required";
    }
    if (/timed out|timeout/.test(text)) return "timeout";
    if (/fetch|network|offline/.test(text)) return "network";
    return "script-error";
  };
  const actionPattern =
    /createServerReference\)\s*\(\s*["']([0-9a-f]{32,64})["'][^)]*?["']fetchSubscriptionAction["']\)/;
  const noteSource = (ids, moduleId, source) => {
    if (!source) return;
    if (!ids.action) {
      const match = source.match(actionPattern);
      if (match) ids.action = match[1];
    }
    if (source.includes("fetchSubscriptionAction") && moduleId !== null) {
      if (!ids.subscriptionModule) ids.subscriptionModule = moduleId;
    }
    if (moduleId !== null && /preload/i.test(source) &&
        (/subscription/i.test(source) || /settings/i.test(source))) {
      if (!ids.preloadModule) ids.preloadModule = moduleId;
    }
  };
  const moduleIdBefore = (text, index) => {
    const windowText = text.slice(Math.max(0, index - 6000), index);
    const matches = Array.from(windowText.matchAll(
      /(?:^|[,{])\s*"?(\d{2,8})"?\s*:\s*(?:async\s*)?(?:function|\()/g
    ));
    if (matches.length === 0) return null;
    return Number(matches[matches.length - 1][1]);
  };
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  // Before the page runtime finishes loading, TURBOPACK is
  // still a plain array queue: it has push, but pushing an
  // init callback into it runs nothing. Only the loaded
  // runtime is a non-array object whose push executes, so
  // wait for that shape (bounded) instead of failing at once.
  const waitRuntime = async () => {
    for (let attempt = 0; attempt < 60; attempt += 1) {
      const runtime = globalThis.TURBOPACK;
      if (runtime && !Array.isArray(runtime) &&
          typeof runtime.push === "function") {
        return runtime;
      }
      await sleep(250);
    }
    return null;
  };
  (async () => {
    try {
      const runtime = await waitRuntime();
      if (!runtime) {
        done({ ok: false, error: "runtime-missing" });
        return;
      }
      if (!window.__lobbyRuntime) {
        runtime.push(["__lobby_quota_init__", 999999992, (ctx) => {
          window.__lobbyRuntime = ctx;
        }]);
        runtime.push(["__lobby_quota_run__", {
          otherChunks: [], runtimeModuleIds: [999999992]
        }]);
        for (let attempt = 0; attempt < 20 && !window.__lobbyRuntime;
             attempt += 1) {
          await sleep(100);
        }
      }
      const ctx = window.__lobbyRuntime;
      if (!ctx) { done({ ok: false, error: "runtime-missing" }); return; }
      const ids = window.__lobbyQuotaIds ||
        (window.__lobbyQuotaIds = {
          action: null, subscriptionModule: null, preloadModule: null
        });
      // Path 1: scan chunks already registered on the page.
      // Each chunk entry carries a map of module id to factory
      // function; the sources name what we are looking for.
      if (Array.isArray(runtime) &&
          (!ids.action || !ids.subscriptionModule || !ids.preloadModule)) {
        for (const chunk of runtime) {
          if (!Array.isArray(chunk)) continue;
          diag.chunksScanned += 1;
          for (const part of chunk) {
            if (!part || typeof part !== "object") continue;
            for (const [moduleId, factory] of Object.entries(part)) {
              if (typeof factory !== "function") continue;
              diag.modulesScanned += 1;
              let source = "";
              try { source = Function.prototype.toString.call(factory); }
              catch (_) { continue; }
              if (source.includes("fetchSubscriptionAction") ||
                  /preload/i.test(source)) {
                noteSource(ids, Number(moduleId), source);
              }
            }
          }
          if (ids.action && ids.subscriptionModule && ids.preloadModule) break;
        }
      }
      // Path 2: scan the site's own script bundles, bounded.
      if (!ids.action || !ids.subscriptionModule || !ids.preloadModule) {
        const scripts = Array.from(
          document.querySelectorAll('script[src*="/_next/static/"]')
        ).slice(0, 64);
        for (const script of scripts) {
          if (ids.action && ids.subscriptionModule && ids.preloadModule) break;
          try {
            const text = await fetch(script.src, { cache: "force-cache" })
              .then((r) => r.text());
            diag.scriptsScanned += 1;
            if (!ids.action) {
              const match = text.match(actionPattern);
              if (match) ids.action = match[1];
            }
            if (!ids.subscriptionModule) {
              const at = text.indexOf("fetchSubscriptionAction");
              if (at >= 0) ids.subscriptionModule = moduleIdBefore(text, at);
            }
            if (!ids.preloadModule) {
              const preloadAt = text.search(/preload\w*(Subscription|Settings)/i);
              if (preloadAt >= 0) ids.preloadModule = moduleIdBefore(text, preloadAt);
            }
          } catch (_) { /* one unreadable bundle never blocks the rest */ }
        }
      }
      diag.actionFound = Boolean(ids.action);
      diag.preloadFound = Boolean(ids.preloadModule);
      diag.moduleFound = Boolean(ids.subscriptionModule);
      const loadModule = async (moduleId) => {
        if (moduleId === null || moduleId === undefined) return null;
        const loaders = [ctx.A, ctx.i, typeof ctx === "function" ? ctx : null];
        for (const load of loaders) {
          if (typeof load !== "function") continue;
          try {
            const mod = await load.call(ctx, moduleId);
            if (mod) return mod;
          } catch (_) { /* try the next loader */ }
        }
        return null;
      };
      const exportsOf = (mod) => {
        if (!mod || typeof mod !== "object") return null;
        return mod.exports && typeof mod.exports === "object" ? mod.exports : mod;
      };
      const callExport = async (mod, namePattern, args) => {
        const exports = exportsOf(mod);
        if (!exports) return { called: false, result: null };
        const entries = Object.entries(exports)
          .filter(([, value]) => typeof value === "function");
        const preferred = entries.filter(([name, value]) =>
          namePattern.test(name) || namePattern.test(value.name || ""));
        for (const [, fn] of [...preferred, ...entries]) {
          try {
            return { called: true, result: await fn(...args) };
          } catch (error) {
            const category = classify(error);
            if (category === "auth-required" || category === "checkpoint") {
              throw error;
            }
          }
        }
        return { called: false, result: null };
      };
      // Path 3a: the preload module loads account data ahead of
      // the UI; its result often already carries usage.
      if (ids.preloadModule) {
        const mod = await loadModule(ids.preloadModule);
        const direct = usageOf(mod);
        if (direct) { diag.path = "preload"; done(direct); return; }
        const { result } = await callExport(mod, /preload/i, []);
        const fromCall = usageOf(result);
        if (fromCall) { diag.path = "preload"; done(fromCall); return; }
      }
      // Path 3b: the subscription module's own function.
      if (ids.subscriptionModule) {
        const mod = await loadModule(ids.subscriptionModule);
        const { result } = await callExport(
          mod, /subscription/i, [{ includeAgreement: true }]
        );
        const fromModule = usageOf(result);
        if (fromModule) { diag.path = "module"; done(fromModule); return; }
      }
      // Path 3c: the runtime's server-action caller with the
      // discovered action reference.
      let callServer = null;
      if (ctx.c && typeof ctx.c.values === "function") {
        for (const mod of ctx.c.values()) {
          if (mod && mod.exports &&
              typeof mod.exports.callServer === "function") {
            callServer = mod.exports.callServer;
            break;
          }
        }
      }
      if (callServer && ids.action) {
        const result = await callServer(
          ids.action, [{ includeAgreement: true }]
        );
        const fromAction = usageOf(result);
        if (fromAction) { diag.path = "call-server"; done(fromAction); return; }
        done({ ok: false, error: "usage-missing" });
        return;
      }
      if (!ids.action && !ids.subscriptionModule && !ids.preloadModule) {
        done({ ok: false, error: "action-missing" });
      } else if (!ids.preloadModule && !ids.subscriptionModule) {
        done({ ok: false, error: "preload-missing" });
      } else {
        done({ ok: false, error: "usage-missing" });
      }
    } catch (error) {
      done({ ok: false, error: classify(error) });
    }
  })();
  return "started";
})()
"#;

/// Poll script: returns the probe result JSON string, or null
/// while the probe is still running.
pub const QUOTA_RESULT_SCRIPT: &str = "window.__lobbyQuotaResult || null";

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(json: &str) -> serde_json::Value {
        serde_json::from_str(json).expect("test payload")
    }

    #[test]
    fn percent_used_becomes_percent_left() {
        let reading = parse_quota_payload(
            &payload(r#"{"ok":true,"usage":{"percentUsed":41.4,"quotaStatus":"NORMAL","resetAtMs":1798000000000},"planName":"Plus"}"#),
            1000,
        )
        .expect("reading");
        assert_eq!(reading.percent_left, Some(59));
        assert_eq!(reading.status.as_deref(), Some("NORMAL"));
        assert_eq!(reading.reset_at_ms, Some(1798000000000));
        assert_eq!(reading.plan.as_deref(), Some("Plus"));
        assert_eq!(reading.fetched_at_ms, 1000);
    }

    #[test]
    fn depleted_and_overfull_clamp() {
        let depleted = parse_quota_payload(
            &payload(r#"{"usage":{"percent_used":100,"quota_status":"EXHAUSTED"}}"#),
            5,
        )
        .expect("reading");
        assert_eq!(depleted.percent_left, Some(0));
        let over =
            parse_quota_payload(&payload(r#"{"usage":{"percentUsed":130}}"#), 5).expect("reading");
        assert_eq!(over.percent_left, Some(0));
        let fresh =
            parse_quota_payload(&payload(r#"{"usage":{"percentUsed":0}}"#), 5).expect("reading");
        assert_eq!(fresh.percent_left, Some(100));
    }

    #[test]
    fn unlimited_has_no_numeric_percent() {
        let reading = parse_quota_payload(&payload(r#"{"usage":{"quotaStatus":"UNLIMITED"}}"#), 5)
            .expect("reading");
        assert_eq!(reading.percent_left, None);
        assert_eq!(reading.status.as_deref(), Some("UNLIMITED"));
    }

    #[test]
    fn missing_usage_and_errors_keep_last_known() {
        assert!(parse_quota_payload(&payload(r#"{"ok":false,"error":"401"}"#), 5).is_none());
        assert!(parse_quota_payload(&payload(r#"{"ok":true,"usage":{}}"#), 5).is_none());
        assert!(parse_quota_payload(&payload(r#"{"unrelated":true}"#), 5).is_none());
        assert!(
            parse_quota_payload(&payload(r#"{"usage":{"quotaStatus":"NORMAL"}}"#), 5).is_none()
        );
    }

    #[test]
    fn reset_seconds_normalize_to_ms() {
        let reading = parse_quota_payload(
            &payload(r#"{"usage":{"percentUsed":10,"resetsAt":1798000000}}"#),
            5,
        )
        .expect("reading");
        assert_eq!(reading.reset_at_ms, Some(1798000000000));
    }

    #[test]
    fn throttle_success_failure_and_auth_differ() {
        assert!(quota_due(None, None, 0));
        // Success: quarter hour from the reading.
        assert!(!quota_due(Some(1000), None, 1000 + QUOTA_INTERVAL_MS - 1));
        assert!(quota_due(Some(1000), None, 1000 + QUOTA_INTERVAL_MS));
        // Plain failure: retry after the short gap, not 15 min.
        let failed = Some((1000, AttemptKind::Failure));
        assert!(!quota_due(None, failed, 1000 + QUOTA_RETRY_MS - 1));
        assert!(quota_due(None, failed, 1000 + QUOTA_RETRY_MS));
        // Auth/checkpoint: full quarter hour, no storm.
        let auth = Some((1000, AttemptKind::Auth));
        assert!(!quota_due(None, auth, 1000 + QUOTA_RETRY_MS));
        assert!(quota_due(None, auth, 1000 + QUOTA_AUTH_RETRY_MS));
        // A fresh reading wins over an old failed attempt.
        assert!(!quota_due(Some(5000), failed, 6000));
    }

    #[test]
    fn error_categories_and_labels() {
        assert_eq!(error_category("runtime-missing"), "runtime-missing");
        assert_eq!(error_category("401 Unauthorized"), "auth-required");
        assert_eq!(error_category("checkpoint required"), "checkpoint");
        assert_eq!(error_category("Failed to fetch"), "network");
        assert_eq!(error_category("boom"), "script-error");
        assert_eq!(attempt_kind(None), AttemptKind::Success);
        assert_eq!(attempt_kind(Some("auth-required")), AttemptKind::Auth);
        assert_eq!(attempt_kind(Some("checkpoint")), AttemptKind::Auth);
        assert_eq!(attempt_kind(Some("usage-missing")), AttemptKind::Failure);
        assert!(!error_label("usage-missing").is_empty());
    }

    #[test]
    fn only_not_ready_categories_retry_soon() {
        // Feunix's 0.2.4 log: startup probe runtime-missing,
        // select probe origin, both before the page was ready.
        for category in ["origin", "runtime-missing", "busy"] {
            assert!(retryable_soon(category), "{category}");
        }
        for category in [
            "auth-required",
            "checkpoint",
            "usage-missing",
            "action-missing",
            "timeout",
            "network",
            "script-error",
            "eval-failed",
        ] {
            assert!(!retryable_soon(category), "{category}");
        }
    }

    #[test]
    fn probe_report_carries_diag_and_category() {
        let report = parse_probe_payload(
            &payload(
                r#"{"ok":false,"error":"usage-missing","diag":{"scriptsScanned":12,"chunksScanned":3,"modulesScanned":40,"actionFound":true,"preloadFound":true,"moduleFound":false,"path":"none"}}"#,
            ),
            5,
        );
        assert!(report.reading.is_none());
        assert_eq!(report.error, Some("usage-missing"));
        assert_eq!(report.diag.scripts_scanned, 12);
        assert_eq!(report.diag.chunks_scanned, 3);
        assert!(report.diag.action_found);
        assert!(report.diag.preload_found);
        assert!(!report.diag.module_found);
        let ok = parse_probe_payload(
            &payload(
                r#"{"ok":true,"usage":{"percentUsed":10},"diag":{"path":"preload","scriptsScanned":0}}"#,
            ),
            5,
        );
        assert_eq!(ok.reading.expect("reading").percent_left, Some(90));
        assert_eq!(ok.diag.path, "preload");
        assert_eq!(ok.error, None);
    }

    #[test]
    fn probe_script_has_chunk_preload_and_fallback_paths() {
        // The dash on Feunix's laptop came from a probe with only
        // the callServer path; these assertions keep every path.
        for needle in [
            // Readiness wait: the pre-load queue is an array and
            // must never be mistaken for the loaded runtime.
            "waitRuntime",
            "!Array.isArray(runtime)",
            "await sleep(250)",
            "Array.isArray(runtime)",
            "chunksScanned",
            "preloadModule",
            "subscriptionModule",
            "ctx.A",
            "ctx.i",
            "callServer",
            "slice(0, 64)",
            "fetchSubscriptionAction",
            "__lobbyQuotaIds",
        ] {
            assert!(QUOTA_PROBE_SCRIPT.contains(needle), "missing {needle}");
        }
        // No hardcoded action reference: discovery only.
        assert!(!QUOTA_PROBE_SCRIPT.contains("createServerReference)(\\\"0"));
    }

    #[test]
    fn reading_round_trips_through_storage_json() {
        let reading = QuotaReading {
            percent_left: Some(59),
            status: Some("NORMAL".to_string()),
            reset_at_ms: Some(1798000000000),
            plan: Some("Plus".to_string()),
            fetched_at_ms: 42,
        };
        let text = serde_json::to_string(&reading).expect("serialize");
        let back: QuotaReading = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(reading, back);
    }
}
