import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { memo, useCallback, useEffect, useRef, useState } from "react";
import {
  type ChromeView,
  type Confirmation,
  ConfirmationView,
  LogsView,
  type Pool,
  PoolsView,
  SettingsView,
} from "./chrome";
import {
  EmptyRosterView,
  ExternalLinkView,
  KickSlotView,
  RuntimeMissingView,
  type RuntimeState,
  TunnelDroppedView,
  WakeFailedView,
  WakeView,
  WarmCapView,
} from "./edge";
import {
  isTopBandUpdate,
  type UpdateCheckResult,
  type UpdateState,
  updateCheckOutcome,
} from "./update";

/**
 * PR3 chrome views on the PR2 roster and PR1 shell: fixed 272px
 * sidebar, v31 concentric cutout/moat, Page B frame cut equally
 * at top and bottom so the web sits flush inside it, Page A
 * bands above (notifications) and below (status) Page B, square
 * HWND airspace inset.
 * Rows mount once and update in place (memoized, stable keys,
 * unchanged row objects keep identity on telemetry/switch).
 * Tier is always a text label, never color only. Routing is a
 * second axis (Standby / Active Tunnel / Direct / Fail-Closed);
 * latency is null unless the tunnel is active, no fake numbers.
 * A fail-closed character raises the locked alert in the top Page A band with
 * one visible Retry action; demotion notices use the same band:
 * DESIGN.md section 4 forbids notifications in the sidebar.
 * No keyboard shortcuts; native Tab/Enter/Escape only.
 */

type Tier = "Active" | "Warm" | "Suspended" | "Discarded";

/** Routing axis from netd, never conflated with memory tier. */
type Routing = "standby" | "connecting" | "active" | "direct" | "fail_closed";

interface Character {
  id: string;
  name: string;
  tier: Tier;
  ram_bytes: number | null;
  latency_ms: number | null;
  routing: Routing;
  route_kind?: string;
  pool_id?: string | null;
  pool_name?: string | null;
  url?: string;
  /** Sidebar quota, last known reading. Percent left is null
   * when unknown or unlimited; quota_status tells them apart,
   * quota_fetched_at_ms keeps staleness honest. */
  quota_percent_left?: number | null;
  quota_status?: string | null;
  quota_reset_at_ms?: number | null;
  quota_plan?: string | null;
  quota_fetched_at_ms?: number | null;
  /** Plain-English reason the last quota probe could not read
   * a value; shown in the quota tooltip, cleared on success. */
  quota_error_label?: string | null;
  last_used: number;
}

interface RosterDto {
  characters: Array<Omit<Character, "last_used">>;
  notices: string[];
}

interface TelemetryDto {
  readings: Array<Omit<Character, "last_used">>;
}

const inTauri = "__TAURI_INTERNALS__" in window;

/** Browser-only preview seed (headless QA screenshots): shows every
 * tier with sample RAM. Never rendered inside the Tauri host, where
 * the roster comes from the backend snapshot. */
const PREVIEW_SEED: Character[] = [
  {
    id: "c-1",
    name: "Research",
    tier: "Active",
    ram_bytes: 412 * 1024 * 1024,
    latency_ms: null,
    routing: "standby",
    quota_percent_left: 59,
    quota_status: "NORMAL",
    quota_plan: "Plus",
    quota_fetched_at_ms: Date.now() - 5 * 60 * 1000,
    last_used: 5,
  },
  {
    id: "c-2",
    name: "Design review",
    tier: "Warm",
    ram_bytes: 188 * 1024 * 1024,
    latency_ms: null,
    routing: "standby",
    quota_percent_left: 82,
    quota_status: "NORMAL",
    quota_fetched_at_ms: Date.now() - 2 * 60 * 60 * 1000,
    last_used: 4,
  },
  {
    id: "c-3",
    name: "Support inbox",
    tier: "Warm",
    ram_bytes: 164 * 1024 * 1024,
    latency_ms: null,
    routing: "standby",
    quota_error_label: "page answered without usage data",
    last_used: 3,
  },
  {
    id: "c-4",
    name: "Archive",
    tier: "Suspended",
    ram_bytes: 231 * 1024 * 1024,
    latency_ms: null,
    routing: "standby",
    quota_percent_left: 23,
    quota_status: "NORMAL",
    quota_fetched_at_ms: Date.now() - 26 * 60 * 60 * 1000,
    last_used: 2,
  },
  {
    id: "c-5",
    name: "Old project with a long name",
    tier: "Discarded",
    ram_bytes: null,
    latency_ms: null,
    routing: "standby",
    last_used: 1,
  },
];

function formatRam(bytes: number | null): string {
  if (bytes === null) return "—";
  const mib = bytes / (1024 * 1024);
  if (mib < 1024) return `${Math.round(mib)} MiB`;
  return `${(mib / 1024).toFixed(2)} GiB`;
}

function monogram(name: string): string {
  const parts = name.trim().split(/\s+/).filter(Boolean);
  const first = parts[0]?.charAt(0) ?? "N";
  const second = parts[1]?.charAt(0) ?? "";
  return (first + second).toUpperCase();
}

/** Merge a backend snapshot into current rows, preserving object
 * identity for unchanged rows so memoized rows do not re-render. */
function mergeRows(
  prev: Character[],
  next: RosterDto["characters"],
): Character[] {
  return next.map((incoming) => {
    const existing = prev.find((c) => c.id === incoming.id);
    if (
      existing &&
      existing.name === incoming.name &&
      existing.tier === incoming.tier &&
      existing.ram_bytes === incoming.ram_bytes &&
      existing.latency_ms === incoming.latency_ms &&
      existing.routing === incoming.routing &&
      existing.route_kind === incoming.route_kind &&
      existing.pool_id === incoming.pool_id &&
      existing.pool_name === incoming.pool_name &&
      existing.url === incoming.url &&
      existing.quota_percent_left === incoming.quota_percent_left &&
      existing.quota_status === incoming.quota_status &&
      existing.quota_reset_at_ms === incoming.quota_reset_at_ms &&
      existing.quota_plan === incoming.quota_plan &&
      existing.quota_fetched_at_ms === incoming.quota_fetched_at_ms &&
      existing.quota_error_label === incoming.quota_error_label
    ) {
      return existing;
    }
    return { ...incoming, last_used: existing?.last_used ?? 0 };
  });
}

type TierAction =
  "select" | "warm" | "suspend" | "discard" | "remove" | "rename";

/** Preview-only mirror of the lobby-core cap rules, so the browser
 * preview behaves like the host (1 Active, max 2 Warm, LRU warm
 * demoted to Discarded with a notice). The host is authoritative
 * inside Tauri. */
function previewTransition(
  chars: Character[],
  action: TierAction,
  id: string,
  seq: number,
): { chars: Character[]; notice: string | null } {
  let notice: string | null = null;
  let next = chars.map((c) => ({ ...c }));
  const target = next.find((c) => c.id === id);
  if (!target) return { chars, notice };
  if (action === "remove") {
    const wasActive = target.tier === "Active";
    next = next.filter((c) => c.id !== id);
    if (wasActive) {
      const promote = next
        .filter((c) => c.tier === "Warm" || c.tier === "Suspended")
        .sort((a, b) => b.last_used - a.last_used)[0];
      if (promote) promote.tier = "Active";
    }
    return { chars: next, notice };
  }
  if (action === "select") {
    for (const c of next)
      if (c.tier === "Active" && c.id !== id) c.tier = "Warm";
    target.tier = "Active";
    target.last_used = seq;
  } else if (action === "warm" && target.tier !== "Active") {
    target.tier = "Warm";
    target.last_used = seq;
  } else if (action === "suspend" && target.tier === "Warm") {
    target.tier = "Suspended";
  } else if (action === "discard") {
    const wasActive = target.tier === "Active";
    target.tier = "Discarded";
    target.ram_bytes = null;
    if (wasActive) {
      const promote = next
        .filter((c) => c.tier === "Warm" || c.tier === "Suspended")
        .sort((a, b) => b.last_used - a.last_used)[0];
      if (promote) promote.tier = "Active";
    }
  }
  let warm = next.filter((c) => c.tier === "Warm");
  while (warm.length > 2) {
    const lru = warm
      .filter((c) => c.id !== id)
      .sort((a, b) => a.last_used - b.last_used)[0];
    if (!lru) break;
    lru.tier = "Discarded";
    lru.ram_bytes = null;
    notice = `${lru.name} discarded to keep the 1 Active / 2 Warm limit`;
    warm = next.filter((c) => c.tier === "Warm");
  }
  return { chars: next, notice };
}

interface RowProps {
  character: Character;
  waking: boolean;
  menuOpen: boolean;
  menuUp: boolean;
  onSelect: (id: string) => void;
  onMenu: (id: string, up: boolean) => void;
  onAction: (action: TierAction, id: string) => void;
}

/** Two-axis routing label, shared by roster rows and the bottom
 * Page A status band. Tier says how alive the session is, the
 * route axis says what traffic may do: Suspended reads "Route
 * paused" and Discarded "Route off" instead of "Proton Standby",
 * because neither holds the Proton slot nor sends packets;
 * Standby is reserved for Active/Warm Characters whose assigned
 * config is waiting with zero traffic. Fail-Closed overrides
 * every tier. A proven HTTP/SOCKS5 upstream is a proxy, never a
 * Proton tunnel; only WireGuard reads Proton. */
function routingLabel(character: Character): string {
  const { tier, latency_ms, routing, route_kind } = character;
  const isProxy = route_kind === "http" || route_kind === "socks5";
  return routing === "fail_closed"
    ? "Fail-Closed"
    : tier === "Suspended"
      ? "Route paused"
      : tier === "Discarded"
        ? "Route off"
        : routing === "active"
          ? isProxy
            ? `Proxy ${latency_ms === null ? "Active" : `${latency_ms} ms`}`
            : `Proton ${latency_ms === null ? "Active Tunnel" : `${latency_ms} ms`}`
          : routing === "direct"
            ? "Direct"
            : routing === "connecting"
              ? isProxy
                ? "Proxy Connecting"
                : "Proton Connecting"
              : "Proton Standby";
}

/** Sidebar meta is quota (Feunix decision 2026-12-17): the
 * bottom Page A band already carries the active Character's
 * tier and route, so the sidebar shows what is left per
 * Character instead of repeating it. Unknown reads as an em
 * dash, stale readings carry their age, never a fake number.
 * Non-active tiers stay as a text label after the quota. */
function quotaLabel(character: Character): string {
  const { quota_percent_left, quota_status, quota_fetched_at_ms } = character;
  let label: string;
  if (quota_status?.toUpperCase() === "UNLIMITED") {
    label = "Quota unlimited";
  } else if (quota_percent_left === null || quota_percent_left === undefined) {
    label = "Quota —";
  } else {
    label = `Quota ${quota_percent_left}% left`;
  }
  if (quota_fetched_at_ms) {
    const ageMs = Date.now() - quota_fetched_at_ms;
    if (ageMs >= 30 * 60 * 1000) {
      const hours = Math.floor(ageMs / (60 * 60 * 1000));
      label +=
        hours >= 24
          ? ` · ${Math.floor(hours / 24)}d ago`
          : ` · ${Math.max(hours, 1)}h ago`;
    }
  }
  return character.tier === "Active" ? label : `${label} · ${character.tier}`;
}

/** Hover detail for the quota line: plan, reset time, and when
 * the reading was taken. */
function quotaTitle(character: Character): string | undefined {
  const parts: string[] = [];
  if (character.quota_plan) parts.push(`${character.quota_plan} plan`);
  if (character.quota_reset_at_ms) {
    parts.push(
      `Quota resets ${new Date(character.quota_reset_at_ms).toLocaleString()}`,
    );
  }
  if (character.quota_fetched_at_ms) {
    parts.push(
      `Read ${new Date(character.quota_fetched_at_ms).toLocaleString()}`,
    );
  }
  if (character.quota_error_label) {
    parts.push(
      character.quota_fetched_at_ms
        ? `Last check could not read quota · ${character.quota_error_label}`
        : `Quota could not be read yet · ${character.quota_error_label}`,
    );
  }
  return parts.length > 0 ? parts.join(" · ") : undefined;
}

const CharacterRow = memo(function CharacterRow({
  character,
  waking,
  menuOpen,
  menuUp,
  onSelect,
  onMenu,
  onAction,
}: RowProps) {
  const { id, name, tier, ram_bytes } = character;
  const meta = waking ? "Opening…" : quotaLabel(character);
  const diamond =
    tier === "Active"
      ? "bg-emerald border-emerald"
      : tier === "Warm"
        ? "border-accent"
        : tier === "Suspended"
          ? "border-ink4"
          : "border-crimson";
  const menuItem =
    "block w-full px-3 py-1.5 text-left text-ink2 transition-colors duration-150 hover:bg-hover hover:text-ink1 disabled:opacity-32";
  return (
    <div
      className={`char-row group relative flex items-center ${menuOpen ? "menu-open" : ""}`}
      style={{ height: "var(--char-row-h)", borderRadius: "var(--r-md)" }}
    >
      <button
        type="button"
        className="flex min-w-0 flex-1 items-center gap-2.5 px-2 text-left"
        style={{ height: "var(--char-row-h)" }}
        onClick={() => onSelect(id)}
        onContextMenu={(e) => {
          e.preventDefault();
          onMenu(id, e.clientY > window.innerHeight - 240);
        }}
        aria-current={tier === "Active" ? "true" : undefined}
      >
        <span
          className={`avatar-tile flex shrink-0 items-center justify-center text-[11px] font-semibold ${
            tier === "Active"
              ? "bg-accent text-accent-ink"
              : "bg-surface text-ink2"
          }`}
          aria-hidden="true"
        >
          {monogram(name)}
        </span>
        <span className="min-w-0 flex-1">
          <span
            className={`flex items-center gap-1.5 truncate ${
              tier === "Active"
                ? "heading-shadow font-semibold text-ink1"
                : "text-ink2"
            }`}
            title={name}
          >
            <span
              className={`inline-block h-[5px] w-[5px] shrink-0 rotate-45 border ${diamond}`}
              aria-hidden="true"
            />
            <span className="truncate">{name}</span>
          </span>
          {/* Meta is the second line: quota per Character, running
              under the RAM readout (which sits on the name line)
              across the full inner sidebar width, so truncation
              only happens at the sidebar's right edge and the
              non-active tier label stays whole. Reset and plan
              detail live in the hover title. */}
          <span
            className="block truncate pl-[11px] text-[10px] tracking-[-0.01em] text-ink4"
            style={{ width: "calc(100% + 60px)" }}
            title={waking ? undefined : quotaTitle(character)}
          >
            {meta}
          </span>
        </span>
      </button>
      <span className="relative flex w-[60px] shrink-0 items-center justify-end pr-2">
        <span className="ram font-mono text-[11px] text-ink3">
          {formatRam(ram_bytes)}
        </span>
        <button
          type="button"
          className="dots pressable absolute right-1 flex h-6 w-6 items-center justify-center border border-transparent text-ink3 hover:text-ink1"
          style={{ borderRadius: "var(--r-sm)" }}
          aria-label={`Actions for ${name}`}
          aria-haspopup="menu"
          aria-expanded={menuOpen}
          onClick={(e) =>
            onMenu(
              id,
              e.currentTarget.getBoundingClientRect().bottom >
                window.innerHeight - 240,
            )
          }
        >
          <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
            <circle cx="3" cy="8" r="1.3" fill="currentColor" />
            <circle cx="8" cy="8" r="1.3" fill="currentColor" />
            <circle cx="13" cy="8" r="1.3" fill="currentColor" />
          </svg>
        </button>
      </span>
      {menuOpen ? (
        <div
          role="menu"
          aria-label={`Actions for ${name}`}
          className="roster-menu absolute right-0 z-40 w-[184px] py-1"
          style={{
            borderRadius: "var(--r-md)",
            ...(menuUp
              ? { bottom: "calc(100% - 6px)" }
              : { top: "calc(100% - 6px)" }),
          }}
        >
          <button
            type="button"
            role="menuitem"
            className={menuItem}
            disabled={tier === "Active"}
            onClick={() => onAction("select", id)}
          >
            Open
          </button>
          <button
            type="button"
            role="menuitem"
            className={menuItem}
            disabled={tier === "Active" || tier === "Warm"}
            onClick={() => onAction("warm", id)}
          >
            Keep warm
          </button>
          <button
            type="button"
            role="menuitem"
            className={menuItem}
            disabled={tier !== "Warm"}
            onClick={() => onAction("suspend", id)}
          >
            Suspend
          </button>
          <button
            type="button"
            role="menuitem"
            className={menuItem}
            disabled={tier === "Discarded"}
            onClick={() => onAction("discard", id)}
          >
            Discard
          </button>
          <button
            type="button"
            role="menuitem"
            className={menuItem}
            onClick={() => onAction("rename", id)}
          >
            Rename
          </button>
          <button
            type="button"
            role="menuitem"
            className={menuItem}
            onClick={() => onAction("remove", id)}
          >
            Remove
          </button>
        </div>
      ) : null}
    </div>
  );
});

const OVERFLOW_SEED: Character[] = Array.from({ length: 20 }, (_, i) => ({
  id: `c-overflow-${i + 1}`,
  name: `Character ${i + 1}`,
  tier: i === 0 ? "Active" : i < 3 ? "Warm" : "Discarded",
  ram_bytes: i < 3 ? (412 - i * 100) * 1024 * 1024 : null,
  latency_ms: null,
  routing: "standby",
  last_used: 20 - i,
}));

type EdgeView =
  | { kind: "runtime"; state: RuntimeState }
  | { kind: "warm-cap"; targetId: string }
  | { kind: "kick"; pool: string }
  | { kind: "external"; url: string; name: string }
  | { kind: "wake-failed"; id: string; name: string };

export function App() {
  const paperBRef = useRef<HTMLDivElement>(null);
  const seqRef = useRef(10);
  const qa = new URLSearchParams(window.location.search).get("qa");
  const [characters, setCharacters] = useState<Character[]>(
    inTauri
      ? []
      : qa === "empty"
        ? []
        : qa === "overflow"
          ? OVERFLOW_SEED
          : qa === "notice" || qa === "menu"
            ? // P1-2: notice and roster agree in the same frame;
              // Archive really is Discarded when the strip says so.
              PREVIEW_SEED.map((c) =>
                c.id === "c-4"
                  ? { ...c, tier: "Discarded" as Tier, ram_bytes: null }
                  : c,
              )
            : qa === "failclosed" || qa === "tunnel"
              ? // Headless QA state shot: Active character fail-closed,
                // locked info-bar alert plus full-area view (section 4).
                PREVIEW_SEED.map((c) =>
                  c.id === "c-1"
                    ? { ...c, routing: "fail_closed" as Routing }
                    : c,
                )
              : PREVIEW_SEED,
  );
  const [notice, setNotice] = useState<string | null>(
    qa === "menu" || qa === "notice"
      ? "Archive discarded to keep the 1 Active / 2 Warm limit"
      : null,
  );
  const [view, setView] = useState<ChromeView | null>(
    qa === "settings" ||
      qa === "pools" ||
      qa === "logs" ||
      qa === "logs-populated"
      ? ((qa === "logs-populated" ? "logs" : qa) as ChromeView)
      : qa?.startsWith("update-")
        ? "settings"
        : qa === "overflow"
          ? "logs"
          : qa === "pool-duplicate"
            ? "pools"
            : null,
  );
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [edge, setEdge] = useState<EdgeView | null>(
    qa === "runtime"
      ? { kind: "runtime", state: "missing" }
      : qa === "runtime-offline"
        ? { kind: "runtime", state: "offline" }
        : qa === "runtime-failed"
          ? { kind: "runtime", state: "failed" }
          : qa === "runtime-installing"
            ? { kind: "runtime", state: "installing" }
            : qa === "warm-cap"
              ? { kind: "warm-cap", targetId: "c-4" }
              : qa === "kick"
                ? { kind: "kick", pool: "Proton Free JP" }
                : qa === "external"
                  ? {
                      kind: "external",
                      url: "https://example.com/some/long/path?ref=lobby",
                      name: "Research",
                    }
                  : qa === "wake-failed"
                    ? {
                        kind: "wake-failed",
                        id: "c-5",
                        name: "Old project with a long name",
                      }
                    : null,
  );
  const [search, setSearch] = useState(qa === "search-empty" ? "zzz" : "");
  const [offline, setOffline] = useState(
    qa === "offline" || (typeof navigator !== "undefined" && !navigator.onLine),
  );
  const [wakingId, setWakingId] = useState<string | null>(
    qa === "wake" ? "c-5" : null,
  );
  const [update, setUpdate] = useState<UpdateState>(
    qa === "update-checking"
      ? { kind: "checking" }
      : qa === "update-up-to-date"
        ? { kind: "upToDate", version: "0.2.1" }
        : qa === "update-check-failed"
          ? { kind: "checkFailed" }
          : qa === "update-available"
            ? { kind: "available", version: "0.2.1" }
            : qa === "update-downloading"
              ? { kind: "downloading", version: "0.2.1", percent: 42 }
              : qa === "update-failed"
                ? { kind: "failed" }
                : qa === "update-ready"
                  ? { kind: "ready", version: "0.2.1", closing: ["Research"] }
                  : { kind: "idle" },
  );
  const [pools, setPools] = useState<Pool[]>([]);
  const [nameForm, setNameForm] = useState<{
    mode: "add" | "rename";
    id?: string;
    value: string;
    url: string;
  } | null>(null);
  const charactersRef = useRef(characters);
  charactersRef.current = characters;
  const failClosedEarly = characters.find((c) => c.routing === "fail_closed");
  const routeNotSet =
    characters.find((c) => c.tier === "Active" && !c.pool_id) !== undefined;
  const chromeView =
    nameForm !== null ||
    (routeNotSet && view === null) ||
    view !== null ||
    confirmation !== null ||
    edge !== null ||
    wakingId !== null ||
    characters.length === 0 ||
    failClosedEarly !== undefined;
  const [menu, setMenu] = useState<{ id: string; up: boolean } | null>(
    qa === "menu" ? { id: "c-2", up: false } : null,
  );

  const applySnapshot = useCallback((dto: RosterDto) => {
    setCharacters((prev) => mergeRows(prev, dto.characters));
    if (dto.notices.length > 0) setNotice(dto.notices[0] ?? null);
  }, []);

  useEffect(() => {
    if (!inTauri) return;
    void invoke<RosterDto>("roster_snapshot")
      .then(applySnapshot)
      .catch(() => {});
    void invoke<Pool[]>("pools_snapshot")
      .then(setPools)
      .catch(() => {});
    const unlisteners = [
      listen<TelemetryDto>("telemetry", (event) => {
        setCharacters((prev) =>
          mergeRows(
            prev,
            prev.map((c) => {
              const reading = event.payload.readings.find((r) => r.id === c.id);
              return reading ?? c;
            }),
          ),
        );
      }),
      listen<RosterDto>("roster", (event) => applySnapshot(event.payload)),
      // A2: host intercepts NewWindowRequested and asks here;
      // nothing opens in the system browser automatically.
      listen<{ url: string; id: string }>("external-link", (event) => {
        setEdge({
          kind: "external",
          url: event.payload.url,
          name:
            charactersRef.current.find((c) => c.id === event.payload.id)
              ?.name ?? "Character",
        });
      }),
      listen<{ percent: number | null }>("update-progress", (event) => {
        setUpdate((prev) =>
          prev.kind === "downloading"
            ? { ...prev, percent: event.payload.percent }
            : prev,
        );
      }),
    ];
    return () => {
      for (const p of unlisteners) void p.then((unlisten) => unlisten());
    };
  }, [applySnapshot]);

  useEffect(() => {
    const onOnline = () => setOffline(false);
    const onOffline = () => setOffline(true);
    window.addEventListener("online", onOnline);
    window.addEventListener("offline", onOffline);
    return () => {
      window.removeEventListener("online", onOnline);
      window.removeEventListener("offline", onOffline);
    };
  }, []);

  useEffect(() => {
    const el = paperBRef.current;
    if (!el) return;
    // Gate B item 5: coalesce resize bursts to one report per
    // animation frame and drop identical rects, so a window drag
    // cannot flood the host with set_airspace IPC.
    let frame = 0;
    let lastKey = "";
    const report = () => {
      const r = el.getBoundingClientRect();
      const key = `${r.x}|${r.y}|${r.width}|${r.height}|${!chromeView}`;
      if (key === lastKey) return;
      lastKey = key;
      void invoke("set_airspace", {
        paperB: { x: r.x, y: r.y, width: r.width, height: r.height },
        visible: !chromeView,
      }).catch(() => {
        // Browser-only preview (no Tauri host): shell still renders.
      });
    };
    const schedule = () => {
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        report();
      });
    };
    report();
    const observer = new ResizeObserver(schedule);
    observer.observe(el);
    window.addEventListener("resize", schedule);
    return () => {
      if (frame) cancelAnimationFrame(frame);
      observer.disconnect();
      window.removeEventListener("resize", schedule);
    };
  }, [chromeView]);

  useEffect(() => {
    if (!menu) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMenu(null);
    };
    const onPointer = (e: PointerEvent) => {
      if (!(e.target as HTMLElement).closest(".roster-menu, .dots"))
        setMenu(null);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointerdown", onPointer);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointerdown", onPointer);
    };
  }, [menu]);

  const runActionConfirmed = useCallback(
    (action: TierAction, id: string) => {
      if (!inTauri) {
        seqRef.current += 1;
        const seq = seqRef.current;
        setCharacters((prev) => {
          const result = previewTransition(prev, action, id, seq);
          if (result.notice) setNotice(result.notice);
          return result.chars;
        });
        if (action === "select") {
          window.setTimeout(() => setWakingId(null), 600);
        }
        return;
      }
      const call =
        action === "select"
          ? invoke<RosterDto>("select_character", { id })
          : action === "remove"
            ? invoke<RosterDto>("remove_character", { id })
            : invoke<RosterDto>("set_character_tier", { id, action });
      void call
        .then((dto) => {
          setWakingId(null);
          applySnapshot(dto);
        })
        .catch(() => {
          // Section 8: a failed wake is a full-area error, never
          // a Character silently marked Active.
          if (action === "select") {
            setWakingId((waking) => {
              if (waking === id) {
                setEdge({
                  kind: "wake-failed",
                  id,
                  name:
                    charactersRef.current.find((c) => c.id === id)?.name ??
                    "Character",
                });
              }
              return null;
            });
          }
        });
    },
    [applySnapshot],
  );

  // Headless QA state shots (?qa=remove / ?qa=export): open the same
  // full-area confirmations the real actions open.
  useEffect(() => {
    if (qa === "remove") {
      setConfirmation({
        title: "Remove Research?",
        body: "The Character leaves the roster and its local session profile is deleted. This cannot be undone.",
        confirmLabel: "Remove Character",
        onConfirm: () => {
          setConfirmation(null);
          runActionConfirmed("remove", "c-1");
        },
      });
    }
  }, [qa, runActionConfirmed]);

  const runAction = useCallback(
    (action: TierAction, id: string) => {
      setMenu(null);
      if (action === "rename") {
        const target = characters.find((c) => c.id === id);
        setNameForm({
          mode: "rename",
          id,
          value: target?.name ?? "",
          url: target?.url ?? "https://muse.ai/",
        });
        return;
      }
      if (action === "remove") {
        const target = characters.find((c) => c.id === id);
        setConfirmation({
          title: `Remove ${target?.name ?? "Character"}?`,
          body: "The Character leaves the roster and its local session profile is deleted. This cannot be undone.",
          confirmLabel: "Remove Character",
          onConfirm: () => {
            setConfirmation(null);
            runActionConfirmed("remove", id);
          },
        });
        return;
      }
      const target = characters.find((c) => c.id === id);
      // Clicking a Character always returns to its panel:
      // any open chrome view, confirmation, or edge surface
      // closes first (waking a Discarded Character still
      // shows its calm surface below).
      if (action === "select") {
        setView(null);
        setConfirmation(null);
        setEdge(null);
        setNameForm(null);
      }
      // Section 1: a third Warm at cap asks first; no silent
      // LRU demotion on the explicit Warm path.
      if (
        action === "warm" &&
        target &&
        target.tier !== "Warm" &&
        target.tier !== "Active" &&
        characters.filter((c) => c.tier === "Warm").length >= 2
      ) {
        setEdge({ kind: "warm-cap", targetId: id });
        return;
      }
      // Section 8: waking a Discarded Character shows the calm
      // chrome surface until the webview is ready.
      if (action === "select" && target?.tier === "Discarded") {
        setWakingId(id);
      }
      runActionConfirmed(action, id);
    },
    [characters, runActionConfirmed],
  );

  const onSelect = useCallback(
    (id: string) => runAction("select", id),
    [runAction],
  );
  const onMenu = useCallback((id: string, up: boolean) => {
    setMenu((prev) => (prev?.id === id ? null : { id, up }));
  }, []);

  const addCharacter = useCallback(
    (name: string, url: string) => {
      setMenu(null);
      if (!inTauri) {
        seqRef.current += 1;
        const seq = seqRef.current;
        const id = `c-preview-${seq}`;
        setCharacters((prev) => {
          const added: Character = {
            id,
            name: name.trim() || "New character",
            tier: "Discarded",
            ram_bytes: null,
            latency_ms: null,
            routing: "standby",
            pool_id: null,
            pool_name: null,
            last_used: seq,
          };
          const result = previewTransition([...prev, added], "select", id, seq);
          if (result.notice) setNotice(result.notice);
          return result.chars;
        });
        return;
      }
      void invoke<RosterDto>("add_character", { name, url })
        .then(applySnapshot)
        .catch(() => {});
    },
    [applySnapshot],
  );

  const submitNameForm = useCallback(() => {
    if (!nameForm) return;
    const value = nameForm.value.trim();
    if (nameForm.mode === "add") {
      addCharacter(value || "New character", nameForm.url);
    } else if (nameForm.id && value) {
      if (!inTauri) {
        setCharacters((prev) =>
          prev.map((c) =>
            c.id === nameForm.id ? { ...c, name: value, url: nameForm.url } : c,
          ),
        );
      } else {
        void invoke<RosterDto>("rename_character", {
          id: nameForm.id,
          name: value,
          url: nameForm.url,
        })
          .then(applySnapshot)
          .catch(() => {});
      }
    }
    setNameForm(null);
    setView(null);
  }, [nameForm, addCharacter, applySnapshot]);

  const importPool = useCallback(
    async (name: string, confText: string): Promise<string | null> => {
      if (!inTauri) return "Import needs the Lobby app.";
      try {
        setPools(await invoke<Pool[]>("import_pool", { name, confText }));
        return null;
      } catch (error) {
        return String(error);
      }
    },
    [],
  );

  const assignPool = useCallback(
    (poolId: string | null) => {
      const target = charactersRef.current.find((c) => c.tier === "Active");
      if (!target || !inTauri) return;
      void invoke<RosterDto>("assign_pool", { id: target.id, poolId })
        .then((dto) => {
          applySnapshot(dto);
          void invoke<Pool[]>("pools_snapshot")
            .then(setPools)
            .catch(() => {});
        })
        .catch(() => {});
    },
    [applySnapshot],
  );

  const removePool = useCallback((poolId: string) => {
    if (!inTauri) return;
    void invoke<Pool[]>("remove_pool", { poolId })
      .then(setPools)
      .catch(() => {});
  }, []);

  const activeIndex = characters.findIndex((c) => c.tier === "Active");
  const active = activeIndex >= 0 ? characters[activeIndex] : undefined;
  const warmCount = characters.filter((c) => c.tier === "Warm").length;
  // Fail-closed alert (EDGE-STATES section 4): locked copy, one
  // visible action. The alert takes the top Page A band over routine
  // notices; retry is the only trigger of new traffic, there is no
  // silent auto-reconnect and no fall back to Direct.
  const failClosed = characters.find((c) => c.routing === "fail_closed");
  const retryFailClosed = useCallback(() => {
    if (!failClosed) return;
    if (!inTauri) {
      setCharacters((prev) =>
        prev.map((c) =>
          c.id === failClosed.id ? { ...c, routing: "standby" as Routing } : c,
        ),
      );
      return;
    }
    void invoke<RosterDto>("retry_route", { id: failClosed.id })
      .then(applySnapshot)
      .catch(() => {});
  }, [failClosed, applySnapshot]);

  // Updater (section 6): check/download/restart are explicit
  // clicks only. Verification failure is the failed state and
  // never offers install-anyway; restart is never automatic.
  const updateCheck = useCallback(() => {
    if (update.kind === "checking") return;
    setUpdate({ kind: "checking" });
    if (!inTauri) {
      window.setTimeout(
        () => setUpdate({ kind: "available", version: "0.2.1" }),
        800,
      );
      return;
    }
    void invoke<UpdateCheckResult>("update_check")
      .then((result) => setUpdate(updateCheckOutcome(result)))
      .catch(() => setUpdate(updateCheckOutcome(null)));
  }, [update.kind]);
  const updateDownload = useCallback(() => {
    const version = update.kind === "available" ? update.version : "0.2.1";
    setUpdate({ kind: "downloading", version, percent: null });
    if (!inTauri) {
      window.setTimeout(
        () =>
          setUpdate({
            kind: "ready",
            version,
            closing: characters
              .filter((c) => c.tier === "Active" || c.tier === "Warm")
              .map((c) => c.name),
          }),
        800,
      );
      return;
    }
    void invoke("update_download")
      .then(() =>
        setUpdate({
          kind: "ready",
          version,
          closing: charactersRef.current
            .filter((c) => c.tier === "Active" || c.tier === "Warm")
            .map((c) => c.name),
        }),
      )
      .catch(() => setUpdate({ kind: "failed" }));
  }, [update, characters]);
  const updateRestart = useCallback(() => {
    if (!inTauri) {
      setUpdate({ kind: "idle" });
      return;
    }
    void invoke("update_restart").catch(() => setUpdate({ kind: "failed" }));
  }, []);
  const installRuntime = useCallback(() => {
    if (offline) {
      setEdge({ kind: "runtime", state: "offline" });
      return;
    }
    setEdge({ kind: "runtime", state: "installing" });
    if (!inTauri) return;
    void invoke("install_runtime")
      .then(() => setEdge(null))
      .catch((error: unknown) =>
        setEdge({
          kind: "runtime",
          state: String(error).includes("offline") ? "offline" : "failed",
        }),
      );
  }, [offline]);
  const closeApp = useCallback(() => {
    if (inTauri) void invoke("close_app").catch(() => {});
    else setEdge(null);
  }, []);
  const filtered =
    search.trim() === ""
      ? characters
      : characters.filter((c) =>
          c.name.toLowerCase().includes(search.trim().toLowerCase()),
        );

  return (
    <div className="flex h-full bg-chassis">
      <aside
        className="flex shrink-0 flex-col"
        style={{ width: "var(--sidebar-w)" }}
      >
        <header className="px-4 pt-4 pb-3">
          <span className="heading-shadow text-[15px] font-semibold tracking-[-0.014em] text-accent">
            Lobby
          </span>
        </header>
        <div className="hairline-tapered mx-3" aria-hidden="true" />
        <div className="shrink-0 px-[13px] pt-2">
          <label className="sr-only" htmlFor="character-search">
            Search Characters
          </label>
          <input
            id="character-search"
            type="search"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search Characters"
            disabled={characters.length === 0 || edge?.kind === "runtime"}
            className="chrome-input w-full px-3 py-1.5 text-ink1 disabled:opacity-32"
          />
        </div>
        {/* Roster scroll region only; the dock below stays fixed
            and never scrolls with the roster. */}
        <nav
          className="scroll-sidebar min-h-0 flex-1 overflow-y-auto py-1"
          style={{ paddingInline: "13px" }}
          aria-label="Characters"
        >
          <div className="relative">
            {/* One sliding accent bar, 2x18px, hidden in chrome views. */}
            <span
              className="accent-bar absolute left-[-7px] w-[2px] bg-accent"
              style={{
                height: "18px",
                top: "17px",
                opacity:
                  activeIndex >= 0 && !chromeView && search.trim() === ""
                    ? 1
                    : 0,
                transform: `translateY(${Math.max(activeIndex, 0) * 52}px)`,
              }}
              aria-hidden="true"
            />
            {characters.length === 0 ? (
              <p className="px-1 py-2 text-ink3">
                Welcome to Lobby. Add your first Character to begin.
              </p>
            ) : filtered.length === 0 ? (
              <div className="px-1 py-2">
                <p className="text-ink3">
                  No Character matches &lsquo;{search.trim()}
                  &rsquo;.
                </p>
                <button
                  type="button"
                  className="pressable mt-2 border border-transparent px-2 py-1 text-accent"
                  style={{ borderRadius: "var(--r-sm)" }}
                  onClick={() => setSearch("")}
                >
                  Clear search
                </button>
              </div>
            ) : (
              filtered.map((character) => (
                <CharacterRow
                  key={character.id}
                  character={character}
                  waking={wakingId === character.id}
                  menuOpen={menu?.id === character.id}
                  menuUp={menu?.up ?? false}
                  onSelect={onSelect}
                  onMenu={onMenu}
                  onAction={runAction}
                />
              ))
            )}
          </div>
        </nav>
        <div className="shrink-0 px-[13px] pb-1">
          <button
            type="button"
            className="pressable w-full border border-transparent px-3 py-2 text-left text-ink2 transition-colors duration-150 hover:bg-hover hover:text-ink1"
            style={{ borderRadius: "var(--r-md)" }}
            onClick={() =>
              setNameForm({ mode: "add", value: "", url: "https://muse.ai/" })
            }
          >
            + New Character
          </button>
        </div>
        <div className="hairline-tapered mx-3" aria-hidden="true" />
        <div className="relative flex shrink-0 flex-col gap-1 p-3">
          {(
            [
              ["settings", "Settings"],
              ["pools", "Proxy Pools"],
              ["logs", "Logs"],
            ] as Array<[ChromeView, string]>
          ).map(([target, label]) => (
            <button
              key={target}
              type="button"
              aria-current={view === target ? "page" : undefined}
              className={`pressable border border-transparent px-3 py-2 text-left transition-colors duration-150 hover:bg-hover hover:text-ink1 ${
                view === target ? "bg-hover text-ink1" : "text-ink2"
              }`}
              style={{ borderRadius: "var(--r-md)" }}
              onClick={() => {
                setConfirmation(null);
                setEdge(null);
                setView((v) => (v === target ? null : target));
              }}
            >
              {label}
            </button>
          ))}
          <p className="px-3 pt-1 font-mono text-[11px] text-ink4">
            {active ? 1 : 0}A / {warmCount}W
          </p>
        </div>
      </aside>

      {/* Page A bands: Page B is cut 16px at the top and 16px
          at the bottom (the former 32px strip inside Page B,
          split equally), so the celah above and below Page B
          widens equally and Page A's top and bottom edges
          thicken into a 26px band each (10px breathing + 16px
          cut). The web keeps its exact size, flush inside
          Page B. Left/right celah unchanged. */}
      <main
        className="flex min-w-0 flex-1 flex-col"
        style={{ padding: "0 10px 0 0" }}
      >
        {/* Top Page A band: notifications and warnings live
              above Page B, outside it, so the web stays flush
              inside Page B and never shifts when a notice
              appears or disappears. One line, one action.
              Priority: fail-closed alert, network offline,
              updater (only while its Settings surface is
              closed, so one surface at a time), then routine
              demotion notices. */}
        <div
          className={`flex shrink-0 items-center gap-3 px-4 ${
            failClosed ||
            offline ||
            notice ||
            (view === null && isTopBandUpdate(update))
              ? "info-bar-notice"
              : ""
          }`}
          style={{ height: "var(--pagea-band-h)" }}
          aria-live="polite"
        >
          {failClosed ? (
            <>
              <span
                className="inline-block h-[5px] w-[5px] shrink-0 rotate-45"
                style={{ background: "var(--plum-diamond)" }}
                aria-hidden="true"
              />
              <span
                className="min-w-0 flex-1 truncate"
                style={{ color: "var(--plum-ink)" }}
                role="alert"
              >
                Tunnel dropped · Session paused — direct traffic blocked
              </span>
              <button
                type="button"
                className="info-bar-action pressable shrink-0 border border-transparent px-2 py-0.5"
                style={{
                  borderRadius: "var(--r-sm)",
                  color: "var(--plum-dim)",
                }}
                onClick={retryFailClosed}
              >
                Retry connection
              </button>
            </>
          ) : offline ? (
            <>
              <span
                className="inline-block h-[5px] w-[5px] shrink-0 rotate-45"
                style={{ background: "var(--plum-diamond)" }}
                aria-hidden="true"
              />
              <span
                className="min-w-0 flex-1 truncate"
                style={{ color: "var(--plum-ink)" }}
                role="alert"
              >
                Network offline · Sessions paused — direct traffic blocked
              </span>
              <button
                type="button"
                className="info-bar-action pressable shrink-0 border border-transparent px-2 py-0.5"
                style={{
                  borderRadius: "var(--r-sm)",
                  color: "var(--plum-dim)",
                }}
                onClick={() => setOffline(!navigator.onLine)}
              >
                Retry connection
              </button>
            </>
          ) : view === null && isTopBandUpdate(update) ? (
            <>
              <span
                className="inline-block h-[5px] w-[5px] shrink-0 rotate-45"
                style={{ background: "var(--plum-diamond)" }}
                aria-hidden="true"
              />
              <span
                className="min-w-0 flex-1 truncate"
                style={{ color: "var(--plum-ink)" }}
              >
                {update.kind === "available"
                  ? `Lobby ${update.version} is available.`
                  : update.kind === "downloading"
                    ? `Downloading Lobby ${update.version}${update.percent === null ? "…" : ` · ${update.percent}%`}`
                    : update.kind === "ready"
                      ? "Update ready. Restart Lobby to install it."
                      : "Update not verified — not installed."}
              </span>
              {update.kind === "available" ? (
                <button
                  type="button"
                  className="info-bar-action pressable shrink-0 border border-transparent px-2 py-0.5"
                  style={{
                    borderRadius: "var(--r-sm)",
                    color: "var(--plum-dim)",
                  }}
                  onClick={updateDownload}
                >
                  Download
                </button>
              ) : update.kind === "ready" ? (
                <button
                  type="button"
                  className="info-bar-action pressable shrink-0 border border-transparent px-2 py-0.5"
                  style={{
                    borderRadius: "var(--r-sm)",
                    color: "var(--plum-dim)",
                  }}
                  onClick={updateRestart}
                >
                  Restart now
                </button>
              ) : update.kind === "failed" ? (
                <button
                  type="button"
                  className="info-bar-action pressable shrink-0 border border-transparent px-2 py-0.5"
                  style={{
                    borderRadius: "var(--r-sm)",
                    color: "var(--plum-dim)",
                  }}
                  onClick={updateCheck}
                >
                  Try again
                </button>
              ) : null}
            </>
          ) : notice ? (
            <>
              <span
                className="inline-block h-[5px] w-[5px] shrink-0 rotate-45"
                style={{ background: "var(--plum-diamond)" }}
                aria-hidden="true"
              />
              <span
                className="min-w-0 flex-1 truncate"
                style={{ color: "var(--plum-ink)" }}
              >
                {notice}
              </span>
              <button
                type="button"
                className="info-bar-action pressable shrink-0 border border-transparent px-2 py-0.5"
                style={{
                  borderRadius: "var(--r-sm)",
                  color: "var(--plum-dim)",
                }}
                onClick={() => setNotice(null)}
              >
                Dismiss
              </button>
            </>
          ) : null}
        </div>
        {/* Concentric cutout: radius 11px, moat Layer 0, 5px all
            sides; Page B radius 6px inside (11 = 6 + 5). */}
        <div
          className="min-h-0 flex-1"
          style={{
            background: "var(--moat)",
            borderRadius: "var(--paperb-cutout-r)",
            padding: "var(--moat-w)",
          }}
        >
          <div
            ref={paperBRef}
            className="paper-b relative h-full overflow-hidden bg-canvas"
            style={{
              borderRadius: "var(--paperb-r)",
              boxShadow: "var(--shadow-frame)",
            }}
          >
            {chromeView ? (
              <section className="scroll-paper mx-auto h-full max-w-[var(--content-max-w)] overflow-y-auto px-6 py-4">
                {nameForm ? (
                  <section
                    aria-label={
                      nameForm.mode === "add"
                        ? "New Character"
                        : "Rename Character"
                    }
                  >
                    <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
                      {nameForm.mode === "add"
                        ? "New Character"
                        : "Rename Character"}
                    </h1>
                    <p className="pt-2 text-ink2">
                      {nameForm.mode === "add"
                        ? "Name this Character and its page. You assign its route next in Proxy Pools."
                        : "The session and route stay as they are; the page follows the URL."}
                    </p>
                    <label className="sr-only" htmlFor="character-name">
                      Character name
                    </label>
                    <input
                      id="character-name"
                      className="chrome-input mt-4 w-full max-w-[420px] px-3 py-2 text-ink1"
                      value={nameForm.value}
                      onChange={(e) =>
                        setNameForm({ ...nameForm, value: e.target.value })
                      }
                      onKeyDown={(e) => {
                        if (e.key === "Enter") submitNameForm();
                        if (e.key === "Escape") setNameForm(null);
                      }}
                    />
                    <label className="sr-only" htmlFor="character-url">
                      Character URL
                    </label>
                    <input
                      id="character-url"
                      className="chrome-input mt-3 w-full max-w-[420px] px-3 py-2 text-ink1"
                      value={nameForm.url}
                      onChange={(e) =>
                        setNameForm({ ...nameForm, url: e.target.value })
                      }
                      onKeyDown={(e) => {
                        if (e.key === "Enter") submitNameForm();
                        if (e.key === "Escape") setNameForm(null);
                      }}
                    />
                    <div className="flex gap-2 pt-5">
                      <button
                        type="button"
                        className="chrome-button-primary pressable px-4 py-2"
                        onClick={submitNameForm}
                      >
                        {nameForm.mode === "add"
                          ? "Add Character"
                          : "Save name"}
                      </button>
                      <button
                        type="button"
                        className="chrome-button pressable px-4 py-2 text-ink1"
                        onClick={() => setNameForm(null)}
                      >
                        Cancel
                      </button>
                    </div>
                  </section>
                ) : routeNotSet &&
                  view === null &&
                  !confirmation &&
                  !edge &&
                  !wakingId &&
                  characters.length > 0 ? (
                  <section aria-label="Route not set up">
                    <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
                      Route not set up
                    </h1>
                    <p className="pt-2 text-ink2">
                      {active?.name ?? "This Character"} has no route yet, so
                      Lobby keeps its traffic blocked instead of loading the
                      page directly. Import your Proton .conf in Proxy Pools and
                      assign it, or explicitly choose Direct.
                    </p>
                    <div className="flex gap-2 pt-5">
                      <button
                        type="button"
                        className="chrome-button-primary pressable px-4 py-2"
                        onClick={() => setView("pools")}
                      >
                        Open Proxy Pools
                      </button>
                      <button
                        type="button"
                        className="chrome-button pressable px-4 py-2 text-ink1"
                        onClick={() => assignPool("direct")}
                      >
                        Use Direct
                      </button>
                    </div>
                  </section>
                ) : confirmation ? (
                  <ConfirmationView
                    confirmation={confirmation}
                    onCancel={() => setConfirmation(null)}
                  />
                ) : edge?.kind === "runtime" ? (
                  <RuntimeMissingView
                    state={edge.state}
                    onInstall={installRuntime}
                    onClose={closeApp}
                  />
                ) : edge?.kind === "warm-cap" ? (
                  <WarmCapView
                    warm={characters
                      .filter((c) => c.tier === "Warm")
                      .map((c) => ({
                        id: c.id,
                        name: c.name,
                        ramLabel: formatRam(c.ram_bytes),
                      }))}
                    targetName={
                      characters.find((c) => c.id === edge.targetId)?.name ??
                      "Character"
                    }
                    onSuspendThenWarm={(suspendId) => {
                      setEdge(null);
                      runActionConfirmed("suspend", suspendId);
                      runActionConfirmed("warm", edge.targetId);
                    }}
                    onCancel={() => setEdge(null)}
                  />
                ) : edge?.kind === "kick" ? (
                  <KickSlotView
                    affected={[
                      characters.find(
                        (c) => c.tier === "Warm" && c.id !== active?.id,
                      )?.name ?? "Design review",
                    ]}
                    activeConfig="Proton Free NL"
                    newConfig={edge.pool}
                    targetName={active?.name ?? "Research"}
                    onConfirm={() => {
                      setEdge(null);
                      setNotice(`Proton slot moved to ${edge.pool}`);
                    }}
                    onCancel={() => setEdge(null)}
                  />
                ) : edge?.kind === "external" ? (
                  <ExternalLinkView
                    characterName={edge.name}
                    url={edge.url}
                    onOpen={() => {
                      if (inTauri) {
                        void invoke("open_external", { url: edge.url }).catch(
                          () => {},
                        );
                      }
                      setEdge(null);
                    }}
                    onCopy={() => {
                      const url = edge.url;
                      setEdge(null);
                      void navigator.clipboard
                        ?.writeText(url)
                        .then(() => setNotice("Link copied"))
                        .catch(() =>
                          setNotice("Copy failed — the link was not copied"),
                        );
                    }}
                    onCancel={() => setEdge(null)}
                  />
                ) : edge?.kind === "wake-failed" ? (
                  <WakeFailedView
                    name={edge.name}
                    onRetry={() => {
                      setEdge(null);
                      runAction("select", edge.id);
                    }}
                    onBack={() => setEdge(null)}
                  />
                ) : wakingId ? (
                  <WakeView
                    name={
                      characters.find((c) => c.id === wakingId)?.name ??
                      "Character"
                    }
                  />
                ) : failClosed && view === null ? (
                  <TunnelDroppedView
                    name={failClosed.name}
                    config="Proton Free NL"
                    onRetry={retryFailClosed}
                    onChooseConfig={() => setView("pools")}
                    onCloseCharacter={() =>
                      runActionConfirmed("discard", failClosed.id)
                    }
                  />
                ) : characters.length === 0 && view === null ? (
                  <EmptyRosterView
                    onAdd={() =>
                      setNameForm({
                        mode: "add",
                        value: "",
                        url: "https://muse.ai/",
                      })
                    }
                    onPools={() => setView("pools")}
                  />
                ) : view === "settings" ? (
                  <SettingsView
                    update={update}
                    onUpdateDownload={updateDownload}
                    onUpdateLater={() => setUpdate({ kind: "idle" })}
                    onUpdateRetry={updateCheck}
                    onUpdateRestart={updateRestart}
                    onUpdateCheck={updateCheck}
                  />
                ) : view === "pools" ? (
                  <PoolsView
                    pools={pools}
                    activeName={active?.name ?? null}
                    onImport={importPool}
                    onAssign={assignPool}
                    onRemovePool={removePool}
                  />
                ) : (
                  <LogsView />
                )}
              </section>
            ) : (
              /* Behind the account HWND in the host; visible only in
                 browser preview or before the webview is created. */
              <section className="flex h-full flex-col items-center justify-center gap-1 px-6 text-center">
                <p className="heading-shadow text-[15px] font-semibold tracking-[-0.014em] text-ink1">
                  {active ? active.name : "No character selected"}
                </p>
                <p className="text-ink4">
                  {active
                    ? `Tier ${active.tier} · ${
                        active.routing === "active"
                          ? active.route_kind === "http" ||
                            active.route_kind === "socks5"
                            ? `Proxy Active${active.latency_ms === null ? "" : ` · ${active.latency_ms} ms`}`
                            : `Proton Active Tunnel${active.latency_ms === null ? "" : ` · ${active.latency_ms} ms`}`
                          : active.routing === "direct"
                            ? "Direct"
                            : active.routing === "fail_closed"
                              ? "Fail-Closed"
                              : active.routing === "connecting"
                                ? active.route_kind === "http" ||
                                  active.route_kind === "socks5"
                                  ? "Proxy Connecting"
                                  : "Proton Connecting"
                                : "Proton Standby"
                      }`
                    : "Add a character to begin"}
                </p>
              </section>
            )}
          </div>
        </div>
        {/* Bottom Page A band: calm permanent status, below
            Page B. Active Character, its two-axis tier/routing
            label, and its RAM; never a notification surface. */}
        <footer
          className="flex shrink-0 items-center gap-3 px-4 text-[11px] text-ink3"
          style={{ height: "var(--pagea-band-h)" }}
        >
          {active ? (
            <>
              <span className="min-w-0 flex-1 truncate">
                {active.name} · {active.tier} · {routingLabel(active)}
              </span>
              <span className="shrink-0 font-mono text-ink4">
                {formatRam(active.ram_bytes)}
              </span>
            </>
          ) : (
            <span className="min-w-0 flex-1 truncate">
              No Character selected
            </span>
          )}
        </footer>
      </main>
    </div>
  );
}
