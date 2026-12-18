import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import { UpdateRow } from "./edge";
import type { UpdateState } from "./update";

/**
 * PR3 chrome views: Settings / Pools / Logs full-area tabs and
 * full-area confirmations. The sidebar always stays visible; the
 * account webview is hidden (IsVisible=false) by the host while a
 * chrome view is open. No floating modal, no snapshot backdrop.
 * Copy follows EDGE-STATES.md where it applies; routing
 * assignment is explicit per Character; importing alone sends
 * zero traffic. The routing engine (lobby-netd, single Proton
 * slot, fail-closed) is live behind each Character endpoint.
 */

export type ChromeView = "settings" | "pools" | "logs";

/** Settings is honest about what exists (Gate D): memory tiers
 * are fixed host invariants, vault export/import is not
 * implemented, and the only live control is the updater. No
 * control pretends to save anything. */
export function SettingsView({
  update,
  onUpdateDownload,
  onUpdateLater,
  onUpdateRetry,
  onUpdateRestart,
  onUpdateCheck,
}: {
  update: UpdateState;
  onUpdateDownload: () => void;
  onUpdateLater: () => void;
  onUpdateRetry: () => void;
  onUpdateRestart: () => void;
  onUpdateCheck: () => void;
}) {
  return (
    <section aria-label="Settings">
      <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
        Settings
      </h1>
      <h2 className="heading-shadow pt-4 text-[13px] font-semibold">Memory</h2>
      <p className="pt-1 text-ink3">
        Idle Characters are Discarded; Suspended is a short grace tier only. At
        most 1 Active and 2 Warm keep the laptop light. These are fixed for now.
      </p>
      <h2 className="heading-shadow pt-6 text-[13px] font-semibold">Vault</h2>
      <p className="pt-1 text-ink3">
        Vault export and import are not implemented yet. Characters and proxy
        configs stay on this PC.
      </p>
      <h2 className="heading-shadow pt-6 text-[13px] font-semibold">Updates</h2>
      <UpdateRow
        state={update}
        onDownload={onUpdateDownload}
        onLater={onUpdateLater}
        onRetry={onUpdateRetry}
        onRestart={onUpdateRestart}
        onCheck={onUpdateCheck}
      />
    </section>
  );
}

export interface Pool {
  id: string;
  name: string;
  kind: string;
  assigned_to: string | null;
}

/** Real pools from the host: import persists sealed, assignment
 * is explicit per Character, importing alone sends zero traffic.
 * Direct is an explicit choice, never a fallback. */
export function PoolsView({
  pools,
  activeName,
  onImport,
  onAssign,
  onRemovePool,
}: {
  pools: Pool[];
  activeName: string | null;
  onImport: (name: string, confText: string) => Promise<string | null>;
  onAssign: (poolId: string | null) => Promise<string | null>;
  onRemovePool: (poolId: string) => void;
}) {
  const [importError, setImportError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  const importFile = async (file: File) => {
    const text = await file.text();
    const name = file.name.replace(/\.conf$/i, "");
    const error = await onImport(name, text);
    if (error) {
      setNotice(null);
      setImportError(error);
    } else {
      setImportError(null);
      setNotice(
        `${name} imported and saved. Assign it to a Character to connect.`,
      );
    }
  };
  const rows: Pool[] = [
    ...pools,
    { id: "direct", name: "Direct", kind: "direct", assigned_to: null },
  ];
  return (
    <section aria-label="Proxy Pools">
      <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
        Proxy Pools
      </h1>
      <p className="pt-1 text-ink3">
        Import a WireGuard .conf once; it is saved sealed on this PC. Nothing
        connects until you assign a pool to a Character. Proton Free allows one
        active slot; a dropped tunnel pauses the session instead of falling back
        to Direct.
      </p>
      {pools.length === 0 ? (
        <p className="pt-3 text-ink2">
          No pool yet. Import your Proton .conf below, then assign it to{" "}
          {activeName ?? "a Character"}.
        </p>
      ) : null}
      <ul className="pt-2">
        {rows.map((pool) => (
          <li
            key={pool.id}
            className="chrome-row flex items-center justify-between gap-4 py-3"
          >
            <span className="flex min-w-0 items-center gap-2">
              <span
                className="inline-block h-[5px] w-[5px] shrink-0 rotate-45 border border-ink4"
                aria-hidden="true"
              />
              <span className="truncate text-ink1">{pool.name}</span>
              <span className="text-ink4">
                {pool.kind === "wireguard" ? "WireGuard" : "No proxy"}
              </span>
              {pool.assigned_to ? (
                <span className="text-ink3">assigned</span>
              ) : null}
            </span>
            <span className="flex items-center gap-2">
              <button
                type="button"
                className="chrome-button pressable px-3 py-1.5 text-ink1"
                disabled={activeName === null}
                onClick={() => {
                  void onAssign(pool.id).then((error) => {
                    if (error) {
                      setNotice(null);
                      setImportError(
                        `Route not assigned: ${error}. Traffic stays blocked.`,
                      );
                    } else {
                      setImportError(null);
                      setNotice(
                        `${pool.name} assigned to ${activeName ?? "Character"}.`,
                      );
                    }
                  });
                }}
              >
                Use for {activeName ?? "Character"}
              </button>
              {pool.id !== "direct" ? (
                <button
                  type="button"
                  className="chrome-button pressable px-3 py-1.5 text-ink2"
                  onClick={() => onRemovePool(pool.id)}
                >
                  Remove
                </button>
              ) : null}
            </span>
          </li>
        ))}
      </ul>
      <div className="flex flex-wrap items-center gap-2 pt-4">
        <input
          ref={fileRef}
          type="file"
          accept=".conf"
          className="sr-only"
          aria-label="WireGuard config file"
          aria-describedby={importError ? "pool-import-error" : undefined}
          onChange={(e) => {
            const file = e.target.files?.[0];
            if (file) void importFile(file);
            e.target.value = "";
          }}
        />
        <button
          type="button"
          className="chrome-button pressable px-3 py-2 text-ink1"
          onClick={() => fileRef.current?.click()}
        >
          Import .conf
        </button>
        <button
          type="button"
          className="chrome-button pressable px-3 py-2 text-ink2"
          disabled={activeName === null}
          onClick={() => {
            void onAssign(null).then((error) => {
              if (error) {
                setNotice(null);
                setImportError(`Route not cleared: ${error}.`);
              } else {
                setImportError(null);
                setNotice(`Route cleared for ${activeName ?? "Character"}.`);
              }
            });
          }}
        >
          Clear route
        </button>
      </div>
      {notice ? <p className="pt-2 text-ink2">{notice}</p> : null}
      {importError ? (
        <p id="pool-import-error" role="alert" className="pt-2 text-crimson">
          {importError}
        </p>
      ) : null}
      <h2 className="heading-shadow pt-6 text-[13px] font-semibold">
        Leak-check
      </h2>
      <p className="pt-1 text-ink3">
        Leak check is not implemented yet, so no result is shown as safe. A
        dropped tunnel still fails closed and pauses the session.
      </p>
    </section>
  );
}

/** Logs: the host audit log, read back through logs_snapshot.
 * Recent lines in mono, selectable and scrollable, with copy
 * and open-folder actions so a debug report is two clicks.
 * Refreshes every time the view opens; an empty log says so
 * plainly instead of inventing lines. Feedback is inline,
 * never a floating notification. */
const QA_LOG_LINES = [
  "2026-12-17T05:56:04.266Z seq=1 level=info event=app.start version=0.2.3 os=windows arch=x86_64",
  "2026-12-17T05:56:04.273Z seq=3 level=info event=netd.spawn result=ok restart=false",
  "2026-12-17T05:56:04.799Z seq=9 level=info event=panel.create id=c-1 target=muse.ai/",
  "2026-12-17T05:56:09.314Z seq=18 level=info event=quota.probe.start id=c-1 name=Zen",
  "2026-12-17T05:56:11.902Z seq=19 level=info event=quota.probe.ok id=c-1 name=Zen used_percent=42 path=preload scripts=31 elapsed_ms=2588",
  "2026-12-17T05:57:04.310Z seq=24 level=info event=route.applied id=c-1 kind=wireguard latency_ms=212",
].join("\n");

export function LogsView() {
  const qaPopulated =
    new URLSearchParams(window.location.search).get("qa") === "logs-populated";
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const scrollRef = useRef<HTMLPreElement>(null);

  const load = useCallback(async () => {
    if (!("__TAURI_INTERNALS__" in window)) {
      // Browser preview has no host log; show the honest empty
      // state instead of an error or invented lines. The
      // qa=logs-populated fixture exists only so visual QA can
      // see the filled slab; it never appears in the app.
      setText(qaPopulated ? QA_LOG_LINES : "");
      if (qaPopulated) setCopied(true);
      return;
    }
    try {
      const snapshot = await invoke<string>("logs_snapshot");
      setText(snapshot);
      setError(null);
    } catch {
      setText(null);
      setError("Logs could not be read from the host.");
    }
  }, [qaPopulated]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    const el = scrollRef.current;
    if (el && text !== null) el.scrollTop = el.scrollHeight;
  }, [text]);

  const copyLogs = async () => {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch {
      // Clipboard permission denied: select the text so a manual
      // copy still works, and say so inline.
      const el = scrollRef.current;
      if (el) {
        const range = document.createRange();
        range.selectNodeContents(el);
        const selection = window.getSelection();
        selection?.removeAllRanges();
        selection?.addRange(range);
      }
      setCopied(false);
      setError("Copy was blocked; the log text is selected for manual copy.");
      return;
    }
    window.setTimeout(() => setCopied(false), 2500);
  };

  const openFolder = async () => {
    try {
      await invoke("open_log_folder");
    } catch {
      setError("The log folder could not be opened.");
    }
  };

  const lineCount = text ? text.split("\n").filter(Boolean).length : 0;
  return (
    <section aria-label="Logs">
      <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
        Logs
      </h1>
      <p className="pt-1 text-ink3">
        Lobby records its own actions here for debugging: starts, routes, quota
        checks, updates, and errors. Passwords, keys, cookies, and page content
        are never recorded.
      </p>
      <div className="flex flex-wrap items-center gap-2 pt-4">
        <button
          type="button"
          className="chrome-button pressable px-3 py-2 text-ink1"
          disabled={!text}
          onClick={() => void copyLogs()}
        >
          Copy logs
        </button>
        <button
          type="button"
          className="chrome-button pressable px-3 py-2 text-ink2"
          onClick={() => void openFolder()}
        >
          Open log folder
        </button>
        <button
          type="button"
          className="chrome-button pressable px-3 py-2 text-ink2"
          onClick={() => void load()}
        >
          Refresh
        </button>
        {copied ? <span className="text-ink2">Copied.</span> : null}
        {text ? (
          <span className="text-ink4">
            Last {lineCount} {lineCount === 1 ? "line" : "lines"}
          </span>
        ) : null}
      </div>
      {error ? (
        <p role="alert" className="pt-2 text-crimson">
          {error}
        </p>
      ) : null}
      {text === null && !error ? (
        <p className="pt-3 text-ink3">Reading logs…</p>
      ) : text === "" ? (
        <p className="pt-3 text-ink3">
          No log lines yet. Actions Lobby takes from now on will appear here.
        </p>
      ) : text ? (
        <pre
          ref={scrollRef}
          className="chrome-log scroll-paper mt-3 max-h-[52vh] select-text overflow-auto whitespace-pre-wrap break-all p-3 font-mono text-[11px] leading-relaxed text-ink2"
          role="log"
          aria-label="Audit log lines"
        >
          {text}
        </pre>
      ) : null}
    </section>
  );
}

export interface Confirmation {
  title: string;
  body: string;
  confirmLabel: string;
  onConfirm: () => void;
}

/** Full-area confirmation: replaces the viewport, account webview
 * hidden, sidebar stays. Never a floating modal. */
export function ConfirmationView({
  confirmation,
  onCancel,
}: {
  confirmation: Confirmation;
  onCancel: () => void;
}) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    // Safe action takes initial focus; Escape cancels natively.
    cancelRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);
  return (
    <section aria-label={confirmation.title} className="max-w-[560px]">
      <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
        {confirmation.title}
      </h1>
      <p className="pt-2 text-ink2">{confirmation.body}</p>
      <div className="flex gap-2 pt-5">
        <button
          type="button"
          className="chrome-button-primary pressable px-4 py-2"
          onClick={confirmation.onConfirm}
        >
          {confirmation.confirmLabel}
        </button>
        <button
          ref={cancelRef}
          type="button"
          className="chrome-button pressable px-4 py-2 text-ink1"
          onClick={onCancel}
        >
          Cancel
        </button>
      </div>
    </section>
  );
}
