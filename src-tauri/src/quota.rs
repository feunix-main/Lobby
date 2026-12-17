//! Per-Character quota, read from inside the logged-in account
//! page (Feunix decision 2026-12-17, reference approach accepted
//! with safeguards). The page's own runtime is asked for its
//! subscription data; nothing is extracted from the page besides
//! quota percent, status, reset time, and plan name, and no
//! cookie or credential ever leaves the webview. Calls are
//! throttled to once per Character per quarter hour, failures
//! keep the last known reading, and a missing reading is shown
//! as unknown, never as a fabricated number. Clean-room, MIT.

/// Minimum gap between quota probes for one Character, success
/// or failure alike: no retry storms against the service.
pub const QUOTA_INTERVAL_MS: u64 = 15 * 60 * 1000;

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

/// A probe is due when the Character is live (Active/Warm, the
/// caller checks the tier) and neither a reading nor an attempt
/// is younger than the interval. Activation uses the same rule,
/// so selecting a Character refreshes only stale quota.
pub fn quota_due(last_reading_ms: Option<u64>, last_attempt_ms: Option<u64>, now_ms: u64) -> bool {
    let newest = last_reading_ms.into_iter().chain(last_attempt_ms).max();
    match newest {
        None => true,
        Some(t) => now_ms.saturating_sub(t) >= QUOTA_INTERVAL_MS,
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

/// In-page probe, evaluated inside the account webview. It only
/// runs on the muse.ai origin, asks the page runtime for the
/// subscription action the page itself uses (discovering the
/// action reference from the site's own script bundles when it
/// is not cached yet), and leaves a small JSON result on
/// `window.__lobbyQuotaResult` for the host to poll. The host
/// reads that variable with a second evaluation; this script
/// itself returns immediately and never navigates the page.
pub const QUOTA_PROBE_SCRIPT: &str = r#"
(() => {
  if (location.hostname !== "muse.ai") return "origin";
  if (window.__lobbyQuotaBusy) return "busy";
  window.__lobbyQuotaBusy = true;
  window.__lobbyQuotaResult = null;
  const done = (value) => {
    window.__lobbyQuotaResult = JSON.stringify(value);
    window.__lobbyQuotaBusy = false;
  };
  const pickReset = (node, depth) => {
    if (!node || typeof node !== "object" || depth > 6) return null;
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
    if (!node || typeof node !== "object" || depth > 6) return null;
    if ("percentUsed" in node || "percent_used" in node ||
        "quotaStatus" in node || "quota_status" in node) return node;
    for (const value of Object.values(node)) {
      const found = pickUsage(value, depth + 1);
      if (found) return found;
    }
    return null;
  };
  const pickPlan = (node, depth) => {
    if (!node || typeof node !== "object" || depth > 6) return null;
    if (node.tier && typeof node.tier.name === "string") return node.tier.name;
    for (const value of Object.values(node)) {
      const found = pickPlan(value, depth + 1);
      if (found) return found;
    }
    return null;
  };
  (async () => {
    try {
      const runtime = globalThis.TURBOPACK;
      if (!runtime || typeof runtime.push !== "function") {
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
      }
      const ctx = window.__lobbyRuntime;
      if (!ctx) { done({ ok: false, error: "runtime-missing" }); return; }
      if (!window.__lobbySubscriptionAction) {
        const scripts = Array.from(
          document.querySelectorAll('script[src*="/_next/static/"]')
        ).slice(0, 24);
        for (const script of scripts) {
          try {
            const text = await fetch(script.src, { cache: "force-cache" })
              .then((r) => r.text());
            const match = text.match(
              /createServerReference\)\("([0-9a-f]{32,64})"[^)]*?"fetchSubscriptionAction"\)/
            );
            if (match) { window.__lobbySubscriptionAction = match[1]; break; }
          } catch (_) { /* one unreadable bundle never blocks the rest */ }
        }
      }
      let callServer = null;
      if (ctx.c && typeof ctx.c.values === "function") {
        for (const mod of ctx.c.values()) {
          if (mod && mod.exports && typeof mod.exports.callServer === "function") {
            callServer = mod.exports.callServer;
            break;
          }
        }
      }
      if (!callServer || !window.__lobbySubscriptionAction) {
        done({ ok: false, error: "action-missing" });
        return;
      }
      const result = await callServer(
        window.__lobbySubscriptionAction,
        [{ includeAgreement: true }]
      );
      const usage = pickUsage(result, 0);
      if (!usage) { done({ ok: false, error: "usage-missing" }); return; }
      done({
        ok: true,
        usage: {
          percentUsed: usage.percentUsed ?? usage.percent_used ?? null,
          quotaStatus: usage.quotaStatus ?? usage.quota_status ?? usage.state ?? null,
          resetAtMs: pickReset(result, 0)
        },
        planName: pickPlan(result, 0)
      });
    } catch (error) {
      done({ ok: false, error: String((error && error.message) || error).slice(0, 120) });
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
    fn throttle_covers_readings_and_failed_attempts() {
        assert!(quota_due(None, None, 0));
        assert!(!quota_due(Some(1000), None, 1000 + QUOTA_INTERVAL_MS - 1));
        assert!(quota_due(Some(1000), None, 1000 + QUOTA_INTERVAL_MS));
        // A failed attempt throttles just like a reading.
        assert!(!quota_due(None, Some(1000), 2000));
        assert!(quota_due(Some(0), Some(1000), 1000 + QUOTA_INTERVAL_MS));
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
