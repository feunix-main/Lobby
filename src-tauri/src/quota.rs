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
    /// True when the early registration hook had already
    /// captured at least one id before the probe ran, so the
    /// audit log separates early capture from bundle fallback.
    pub captured: bool,
    pub action_found: bool,
    pub preload_found: bool,
    pub module_found: bool,
    /// module / call-server / none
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
    // Two passes: a node with numeric/status usage wins over a
    // state-only node (for example UNLIMITED with no percent),
    // and unrelated `state` fields elsewhere in the payload
    // never shadow the real usage node.
    find_usage_pass(value, depth, false).or_else(|| find_usage_pass(value, depth, true))
}

fn find_usage_pass(
    value: &serde_json::Value,
    depth: u8,
    state_only: bool,
) -> Option<&serde_json::Map<String, serde_json::Value>> {
    if depth > 6 {
        return None;
    }
    match value {
        serde_json::Value::Object(map) => {
            let has_usage = if state_only {
                map.get("state").is_some_and(|v| v.is_string())
            } else {
                ["percentUsed", "percent_used", "quotaStatus", "quota_status"]
                    .iter()
                    .any(|k| map.contains_key(*k))
            };
            if has_usage {
                return Some(map);
            }
            map.values()
                .find_map(|v| find_usage_pass(v, depth + 1, state_only))
        }
        serde_json::Value::Array(items) => items
            .iter()
            .find_map(|v| find_usage_pass(v, depth + 1, state_only)),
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
    // State-only usage (a status word with no numeric percent)
    // is still a reading: UNLIMITED keeps percent unknown and
    // the sidebar shows the status, DEPLETED/EXHAUSTED means
    // exactly nothing left, any other status stays unknown.
    let depleted = status.as_deref().is_some_and(|s| {
        s.eq_ignore_ascii_case("depleted") || s.eq_ignore_ascii_case("exhausted")
    });
    let percent_left = match percent_used {
        Some(used) => Some((100.0 - used).round().clamp(0.0, 100.0) as u8),
        None if depleted => Some(0),
        None if status.is_some() => None,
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
        captured: flag("captured"),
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

/// Early registration hook, installed as an initialization
/// script on every account webview so it runs before the page's
/// own scripts. By the time a probe could evaluate inside the
/// loaded page, the chunk registry that names the subscription
/// action and modules is gone (the runtime replaced the queue),
/// so the ids must be captured while chunks register: this
/// wraps the registration queue's push, and a property setter
/// adopts the runtime object when it replaces the queue and
/// wraps its push the same way. Each registering chunk's module
/// factories are scanned by source for the subscription action
/// reference, the module defining it (the numeric id preceding
/// its factory, or its key in a module map), and the preload
/// module id in the exact preload call shape. Captured ids land
/// on `window.__lobbyQuotaIds` for the probe; nothing else is
/// read, stored, or sent anywhere, and scanning stops once all
/// three ids are known. Only muse.ai is hooked, the hook is
/// idempotent per page, every step is guarded so it can never
/// break the page, and original push behavior and return values
/// are preserved exactly.
pub const QUOTA_EARLY_HOOK_SCRIPT: &str = r#"
(() => {
  try {
    if (location.hostname !== "muse.ai") return;
    if (window.__lobbyQuotaHook) return;
    window.__lobbyQuotaHook = true;
    const ids = window.__lobbyQuotaIds ||
      (window.__lobbyQuotaIds = {
        action: null, subscriptionModule: null, preloadModule: null
      });
    const stats = window.__lobbyQuotaHookStats ||
      (window.__lobbyQuotaHookStats = { chunks: 0, modules: 0 });
    const actionPattern =
      /createServerReference\)\s*\(\s*["']([0-9a-f]{32,64})["'][^)]*?["']fetchSubscriptionAction["']\)/;
    const preloadPattern = /\.A\((\d+)\)\.then\(\(\{preloadHatchSettingsData/;
    const complete = () =>
      Boolean(ids.action && ids.subscriptionModule && ids.preloadModule);
    const scanFactory = (moduleId, factory) => {
      stats.modules += 1;
      if (complete()) return;
      let source = "";
      try { source = Function.prototype.toString.call(factory); }
      catch (_) { return; }
      if (!ids.action) {
        const match = source.match(actionPattern);
        if (match) ids.action = match[1];
      }
      if (!ids.subscriptionModule &&
          source.includes("fetchSubscriptionAction")) {
        ids.subscriptionModule = moduleId;
      }
      if (!ids.preloadModule) {
        const match = source.match(preloadPattern);
        if (match) ids.preloadModule = Number(match[1]);
      }
    };
    const seen = new WeakSet();
    const scanChunk = (chunk, depth) => {
      try {
        if (!chunk || typeof chunk !== "object" || depth > 3) return;
        if (seen.has(chunk)) return;
        seen.add(chunk);
        stats.chunks += 1;
        if (!Array.isArray(chunk)) {
          for (const [moduleId, factory] of Object.entries(chunk)) {
            if (/^\d+$/.test(moduleId) && typeof factory === "function") {
              scanFactory(Number(moduleId), factory);
            }
          }
          return;
        }
        for (let i = 0; i < chunk.length; i += 1) {
          const part = chunk[i];
          if (typeof part === "number" &&
              typeof chunk[i + 1] === "function") {
            scanFactory(part, chunk[i + 1]);
          } else if (part && typeof part === "object") {
            scanChunk(part, depth + 1);
          }
        }
      } catch (_) { /* scanning must never break registration */ }
    };
    const wrapPush = (target) => {
      try {
        if (!target || typeof target.push !== "function") return;
        if (target.push.__lobbyQuotaWrapped) return;
        const original = target.push;
        const wrapped = function (...args) {
          for (const arg of args) scanChunk(arg, 0);
          return original.apply(this, args);
        };
        wrapped.__lobbyQuotaWrapped = true;
        try {
          Object.defineProperty(target, "push", {
            value: wrapped, writable: true, configurable: true
          });
        } catch (_) {
          try { target.push = wrapped; } catch (_) { /* keep original */ }
        }
      } catch (_) { /* keep the page's own push */ }
    };
    let current = globalThis.TURBOPACK;
    const adopt = (value) => {
      current = value;
      if (Array.isArray(value)) {
        for (const chunk of value) scanChunk(chunk, 0);
      }
      wrapPush(value);
    };
    try {
      Object.defineProperty(globalThis, "TURBOPACK", {
        configurable: true,
        enumerable: true,
        get() { return current; },
        set(value) { if (value !== current) adopt(value); }
      });
    } catch (_) { /* fall through to wrapping what exists */ }
    if (current !== undefined && current !== null) adopt(current);
  } catch (_) { /* the hook must never break the page */ }
})()
"#;

/// In-page probe, evaluated inside the account webview. It only
/// runs on the muse.ai origin and asks the page's own runtime
/// for the subscription data the page itself loads:
///
/// 1. Use the ids the early registration hook captured while
///    chunks loaded (see QUOTA_EARLY_HOOK_SCRIPT).
/// 2. If ids are still missing, scan the site's own script
///    bundles once per page load (all of them: the needed chunk
///    sat beyond the old 64-script cap on Feunix's laptop, and
///    re-fetching dozens of bundles every retry is waste) for
///    the action reference and the exact preload call shape.
/// 3. If the subscription module is still missing but the
///    preload module is known, load the preload module through
///    the runtime's async loader; registering its chunk lets
///    the early hook capture the subscription module, which is
///    then called through the runtime's sync require. The
///    runtime's server-action caller with the discovered action
///    reference is the last fallback. No reference is
///    hardcoded: everything is discovered from the page in this
///    session and cached on the page only.
///
/// The probe first waits (bounded) for the page runtime to
/// finish loading: before that, its global is only a queue
/// and asking it runs nothing. Responses are inspected
/// recursively for usage fields, including state-only usage.
/// The result left on `window.__lobbyQuotaResult` carries only
/// the usage summary, an error category, and diagnostic counts,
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
    captured: false, actionFound: false, preloadFound: false,
    moduleFound: false, path: "none"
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
  const pickUsage = (node, depth, allowState) => {
    if (typeof node === "string" && depth === 0) {
      try { node = JSON.parse(node); } catch (_) { return null; }
    }
    if (!node || typeof node !== "object" || depth > 8) return null;
    if ("percentUsed" in node || "percent_used" in node ||
        "quotaStatus" in node || "quota_status" in node) return node;
    if (allowState && typeof node.state === "string") return node;
    for (const value of Object.values(node)) {
      const found = pickUsage(value, depth + 1, allowState);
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
    const usage = pickUsage(result, 0, false) || pickUsage(result, 0, true);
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
  const preloadPattern = /\.A\((\d+)\)\.then\(\(\{preloadHatchSettingsData/;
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
      diag.captured = Boolean(
        ids.action || ids.subscriptionModule || ids.preloadModule
      );
      const stats = window.__lobbyQuotaHookStats;
      if (stats) {
        diag.chunksScanned = stats.chunks || 0;
        diag.modulesScanned = stats.modules || 0;
      }
      // Bundle fallback, at most once per page load and only
      // while ids are missing: scan every bundle the page
      // loaded, because the needed chunk can sit past any
      // fixed cap, then remember the attempt on the page so
      // retries minutes later never re-fetch the set.
      if ((!ids.action || !ids.subscriptionModule || !ids.preloadModule) &&
          !window.__lobbyQuotaScanned) {
        window.__lobbyQuotaScanned = true;
        const scripts = Array.from(
          document.querySelectorAll('script[src*="/_next/static/"]')
        );
        for (const script of scripts) {
          if (ids.action && ids.preloadModule) break;
          try {
            const text = await fetch(script.src, { cache: "force-cache" })
              .then((r) => r.text());
            diag.scriptsScanned += 1;
            if (!ids.action) {
              const match = text.match(actionPattern);
              if (match) ids.action = match[1];
            }
            if (!ids.preloadModule) {
              const match = text.match(preloadPattern);
              if (match) ids.preloadModule = Number(match[1]);
            }
          } catch (_) { /* one unreadable bundle never blocks the rest */ }
        }
      }
      // Loading the preload module registers its chunk, which
      // the early hook scans as it registers; the subscription
      // module id can appear on the shared ids object here.
      if (!ids.subscriptionModule && ids.preloadModule &&
          typeof ctx.A === "function") {
        try { await ctx.A(ids.preloadModule); }
        catch (_) { /* the callServer fallback may still answer */ }
      }
      diag.actionFound = Boolean(ids.action);
      diag.preloadFound = Boolean(ids.preloadModule);
      diag.moduleFound = Boolean(ids.subscriptionModule);
      // The subscription module's own function, through the
      // runtime's sync require: the minified export first, then
      // the default, then the first function export. Never a
      // blind walk over every export.
      let moduleError = null;
      if (ids.subscriptionModule) {
        const requireModule = typeof ctx.i === "function" ? ctx.i
          : (typeof ctx.r === "function" ? ctx.r : null);
        if (requireModule) {
          try {
            const mod = await requireModule.call(ctx, ids.subscriptionModule);
            const ns = mod && mod.exports &&
              typeof mod.exports === "object" ? mod.exports : mod;
            const fn = ns && (typeof ns.f === "function" ? ns.f
              : typeof ns.default === "function" ? ns.default
              : Object.values(ns).find((v) => typeof v === "function"));
            if (fn) {
              const result = await fn({ includeAgreement: true });
              const fromModule = usageOf(result);
              if (fromModule) { diag.path = "module"; done(fromModule); return; }
            }
          } catch (error) {
            // A throw on the module path never aborts the
            // probe: the callServer fallback still gets its
            // chance, and this category is only reported if
            // nothing else answers either.
            moduleError = classify(error);
          }
        }
      }
      // Last fallback: the runtime's server-action caller with
      // the discovered action reference.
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
      if (moduleError === "auth-required" || moduleError === "checkpoint") {
        done({ ok: false, error: moduleError });
      } else if (!ids.action && !ids.subscriptionModule && !ids.preloadModule) {
        done({ ok: false, error: "action-missing" });
      } else if (!ids.subscriptionModule && !ids.action) {
        done({ ok: false, error: "module-missing" });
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
    fn state_only_usage_is_a_reading() {
        // The page can answer with a state word and no percent
        // or quotaStatus at all; that used to be discarded.
        let reading = parse_quota_payload(
            &payload(r#"{"ok":true,"usage":{"state":"UNLIMITED"}}"#),
            5,
        )
        .expect("reading");
        assert_eq!(reading.percent_left, None);
        assert_eq!(reading.status.as_deref(), Some("UNLIMITED"));
        // A real usage node wins over an unrelated state field.
        let reading = parse_quota_payload(
            &payload(r#"{"state":"ready","usage":{"percentUsed":25,"state":"NORMAL"}}"#),
            5,
        )
        .expect("reading");
        assert_eq!(reading.percent_left, Some(75));
        assert_eq!(reading.status.as_deref(), Some("NORMAL"));
        // DEPLETED is exactly nothing left, never a dash.
        let reading = parse_quota_payload(
            &payload(r#"{"ok":true,"usage":{"state":"DEPLETED"}}"#),
            5,
        )
        .expect("reading");
        assert_eq!(reading.percent_left, Some(0));
        assert_eq!(reading.status.as_deref(), Some("DEPLETED"));
    }

    #[test]
    fn missing_usage_and_errors_keep_last_known() {
        assert!(parse_quota_payload(&payload(r#"{"ok":false,"error":"401"}"#), 5).is_none());
        assert!(parse_quota_payload(&payload(r#"{"ok":true,"usage":{}}"#), 5).is_none());
        assert!(parse_quota_payload(&payload(r#"{"unrelated":true}"#), 5).is_none());
        // Status-only is a reading now, with unknown percent.
        let status_only =
            parse_quota_payload(&payload(r#"{"usage":{"quotaStatus":"NORMAL"}}"#), 5)
                .expect("reading");
        assert_eq!(status_only.percent_left, None);
        assert_eq!(status_only.status.as_deref(), Some("NORMAL"));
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
                r#"{"ok":false,"error":"usage-missing","diag":{"scriptsScanned":12,"chunksScanned":3,"modulesScanned":40,"captured":true,"actionFound":true,"preloadFound":true,"moduleFound":false,"path":"none"}}"#,
            ),
            5,
        );
        assert!(report.reading.is_none());
        assert_eq!(report.error, Some("usage-missing"));
        assert_eq!(report.diag.scripts_scanned, 12);
        assert_eq!(report.diag.chunks_scanned, 3);
        assert!(report.diag.captured);
        assert!(report.diag.action_found);
        assert!(report.diag.preload_found);
        assert!(!report.diag.module_found);
        let ok = parse_probe_payload(
            &payload(
                r#"{"ok":true,"usage":{"percentUsed":10},"diag":{"path":"module","scriptsScanned":0,"captured":true}}"#,
            ),
            5,
        );
        assert_eq!(ok.reading.expect("reading").percent_left, Some(90));
        assert_eq!(ok.diag.path, "module");
        assert!(ok.diag.captured);
        assert_eq!(ok.error, None);
    }

    #[test]
    fn early_hook_captures_ids_at_registration() {
        // 0.2.5 probed only after load, when the chunk registry
        // was already gone (chunks=0 in every log line), so the
        // ids must be captured while chunks register.
        for needle in [
            "__lobbyQuotaHook",
            "__lobbyQuotaIds",
            "defineProperty(globalThis, \"TURBOPACK\"",
            "wrapPush",
            "original.apply(this, args)",
            "fetchSubscriptionAction",
            "preloadHatchSettingsData",
            "subscriptionModule",
            "preloadModule",
        ] {
            assert!(QUOTA_EARLY_HOOK_SCRIPT.contains(needle), "missing {needle}");
        }
        // Only muse.ai, and no hardcoded action reference.
        assert!(QUOTA_EARLY_HOOK_SCRIPT.contains("location.hostname"));
        assert!(!QUOTA_EARLY_HOOK_SCRIPT.contains("createServerReference)(\\\"0"));
    }

    #[test]
    fn probe_script_uses_captured_ids_and_bounded_fallbacks() {
        for needle in [
            // Readiness wait: the pre-load queue is an array and
            // must never be mistaken for the loaded runtime.
            "waitRuntime",
            "!Array.isArray(runtime)",
            "await sleep(250)",
            "__lobbyQuotaIds",
            "captured",
            // Bundle fallback: every script, once per page load.
            // The old 64-script cap hid the needed chunk.
            "__lobbyQuotaScanned",
            "preloadHatchSettingsData",
            "ctx.A(ids.preloadModule)",
            "ctx.i",
            "ns.f",
            "includeAgreement",
            "callServer",
            "fetchSubscriptionAction",
        ] {
            assert!(QUOTA_PROBE_SCRIPT.contains(needle), "missing {needle}");
        }
        // Dead code stays dead: no late registry scan (the
        // runtime is never an array by then), no script cap, no
        // guessed module ids, no blind export walk.
        for gone in ["slice(0, 64)", "moduleIdBefore", "callExport", "noteSource"] {
            assert!(!QUOTA_PROBE_SCRIPT.contains(gone), "still has {gone}");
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
