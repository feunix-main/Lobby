import { useEffect, useRef, useState } from "react";

/**
 * PR5 edge states (EDGE-STATES.md sections 1-9 plus addendum
 * A1-A5, copy folded in verbatim). Every state is a full-area
 * chrome view replacing the account viewport: the host hides the
 * account webview (IsVisible=false), nothing resizes or reflows,
 * and there is no floating modal, backdrop, or native dialog.
 * Status is never color only: a 5px micro-diamond plus a text
 * label. Errors never fall back to Direct silently and never
 * show credential or crypto detail. No keyboard shortcuts;
 * native Tab/Enter/Escape only, initial focus on the safe
 * action (Cancel) for destructive confirmations.
 */

function EdgeShell({
  title,
  children,
}: {
  title: string;
  children: React.ReactNode;
}) {
  return (
    <section aria-label={title} className="max-w-[560px]">
      <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
        {title}
      </h1>
      {children}
    </section>
  );
}

function Primary({
  children,
  onClick,
  disabled = false,
}: {
  children: React.ReactNode;
  onClick: () => void;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      className="chrome-button-primary pressable px-4 py-2 disabled:opacity-32"
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function Secondary({
  children,
  onClick,
  disabled = false,
  autoFocus = false,
}: {
  children: React.ReactNode;
  onClick: () => void;
  disabled?: boolean;
  autoFocus?: boolean;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (autoFocus) ref.current?.focus();
  }, [autoFocus]);
  return (
    <button
      ref={ref}
      type="button"
      className="chrome-button pressable px-4 py-2 text-ink1 disabled:opacity-32"
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

/** A5 / section 9: WebView2 Runtime missing. The NSIS
 * downloadBootstrapper is the primary mechanism; this view is
 * the in-app surface when the host reports the runtime absent,
 * never a native dialog or a white screen. */
export type RuntimeState = "missing" | "installing" | "failed" | "offline";

export function RuntimeMissingView({
  state,
  onInstall,
  onClose,
}: {
  state: RuntimeState;
  onInstall: () => void;
  onClose: () => void;
}) {
  return (
    <EdgeShell title="WebView2 Runtime is not installed">
      <p className="pt-2 text-ink2">
        Lobby needs the Microsoft Edge WebView2 Runtime to open Characters, and
        that runtime is not on this Windows yet. Install it once; your
        Characters and configs do not change.
      </p>
      {state === "installing" ? (
        <p className="pt-3 text-ink3" aria-live="polite">
          Installing WebView2 Runtime…
        </p>
      ) : null}
      {state === "failed" ? (
        <p className="pt-3 text-crimson" role="alert">
          Installation did not succeed. Check the connection, then try again.
        </p>
      ) : null}
      {state === "offline" ? (
        <p className="pt-3 text-crimson" role="alert">
          No connection to download the runtime. Connect to the internet, then
          try again.
        </p>
      ) : null}
      <div className="flex gap-2 pt-5">
        <Primary onClick={onInstall} disabled={state === "installing"}>
          {state === "failed" || state === "offline"
            ? "Try again"
            : "Install WebView2 Runtime"}
        </Primary>
        <Secondary onClick={onClose}>Close Lobby</Secondary>
      </div>
      {state === "installing" ? (
        <p className="pt-2 text-[12px] text-ink4">
          The install button is disabled while the runtime installs.
        </p>
      ) : null}
    </EdgeShell>
  );
}

/** Section 4: tunnel dropped mid-session, fail-closed. The
 * top Page A band keeps the locked alert copy; this full-area view
 * replaces the hidden webview. Retry is the only trigger of new
 * traffic; there is no silent auto-reconnect. */
export function TunnelDroppedView({
  name,
  config,
  onRetry,
  onChooseConfig,
  onCloseCharacter,
}: {
  name: string;
  config: string;
  onRetry: () => void;
  onChooseConfig: () => void;
  onCloseCharacter: () => void;
}) {
  return (
    <EdgeShell title="Character connection closed safely">
      <p className="pt-2 text-ink2">
        The {name} tunnel via {config} dropped, so its session is paused. This
        Character is not switched to a direct connection.
      </p>
      <p className="flex items-center gap-2 pt-3 text-ink3">
        <span
          className="inline-block h-[5px] w-[5px] shrink-0 rotate-45 bg-crimson"
          aria-hidden="true"
        />
        Fail-Closed · latency —
      </p>
      <div className="flex flex-wrap gap-2 pt-5">
        <Primary onClick={onRetry}>Retry connection</Primary>
        <Secondary onClick={onChooseConfig}>Choose another config</Secondary>
        <Secondary onClick={onCloseCharacter}>Close Character</Secondary>
      </div>
    </EdgeShell>
  );
}

/** Section 7: empty roster / first run. Copy does not assume a
 * new user; recovery (add Character, open Proxy Pools) stays
 * visible. */
export function EmptyRosterView({
  onAdd,
  onPools,
}: {
  onAdd: () => void;
  onPools: () => void;
}) {
  return (
    <EdgeShell title="No Characters yet">
      <p className="pt-2 text-ink2">
        Add a Character to begin, then set up its proxy pool. Removing every
        Character returns to this same view; the saved vault and configs do not
        change.
      </p>
      <div className="flex flex-wrap gap-2 pt-5">
        <Primary onClick={onAdd}>+ New Character</Primary>
        <Secondary onClick={onPools}>Open Proxy Pools</Secondary>
      </div>
    </EdgeShell>
  );
}

/** Section 1: third Warm while the cap (1 Active, max 2 Warm)
 * is full. No automatic choice and no silent LRU demotion on
 * this path: the user picks which Warm Character suspends. */
export function WarmCapView({
  warm,
  targetName,
  onSuspendThenWarm,
  onCancel,
}: {
  warm: Array<{ id: string; name: string; ramLabel: string }>;
  targetName: string;
  onSuspendThenWarm: (suspendId: string) => void;
  onCancel: () => void;
}) {
  return (
    <EdgeShell title="Warm limit reached">
      <p className="pt-2 text-ink2">
        Two Warm Characters keep the laptop light. To warm {targetName}, choose
        one Warm Character to suspend; its background stream will stop.
      </p>
      <ul className="pt-3">
        {warm.map((c) => (
          <li
            key={c.id}
            className="chrome-row flex items-center justify-between gap-4 py-3"
          >
            <span className="min-w-0">
              <span className="block truncate text-ink1">{c.name}</span>
              <span className="block font-mono text-[11px] text-ink3">
                Warm · {c.ramLabel}
              </span>
            </span>
            <Secondary onClick={() => onSuspendThenWarm(c.id)}>
              Suspend {c.name}, then Warm {targetName}
            </Secondary>
          </li>
        ))}
      </ul>
      <div className="flex gap-2 pt-5">
        <Secondary onClick={onCancel} autoFocus>
          Cancel
        </Secondary>
      </div>
    </EdgeShell>
  );
}

/** Section 8: waking a Discarded Character, and its failure. */
export function WakeView({ name }: { name: string }) {
  return (
    <EdgeShell title={`Opening ${name}…`}>
      <p className="pt-2 text-ink3" aria-live="polite">
        Preparing the {name} session. The Character becomes Active only after
        the webview is ready.
      </p>
    </EdgeShell>
  );
}

export function WakeFailedView({
  name,
  onRetry,
  onBack,
}: {
  name: string;
  onRetry: () => void;
  onBack: () => void;
}) {
  return (
    <EdgeShell title={`${name} could not be opened`}>
      <p className="flex items-center gap-2 pt-2 text-crimson" role="alert">
        <span
          className="inline-block h-[5px] w-[5px] shrink-0 rotate-45 bg-crimson"
          aria-hidden="true"
        />
        This Character profile or connection has a problem; the Character is not
        marked Active.
      </p>
      <div className="flex gap-2 pt-5">
        <Primary onClick={onRetry}>Try again</Primary>
        <Secondary onClick={onBack} autoFocus>
          Back to the list
        </Secondary>
      </div>
    </EdgeShell>
  );
}

/** A1: Proton slot kick confirmation. Affected Characters are
 * named one per line when the slot is shared (refcount > 1);
 * initial focus stays on Cancel. */
export function KickSlotView({
  affected,
  activeConfig,
  newConfig,
  targetName,
  onConfirm,
  onCancel,
}: {
  affected: string[];
  activeConfig: string;
  newConfig: string;
  targetName: string;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const first = affected[0] ?? targetName;
  return (
    <EdgeShell title="Move the Proton slot?">
      <p className="pt-2 text-ink2">
        {first} is using the Proton slot via {activeConfig}. Activating{" "}
        {newConfig} for {targetName} will stop the {first} tunnel and pause its
        session. Other Characters do not change.
      </p>
      {affected.length > 1 ? (
        <ul className="pt-3 text-ink2">
          {affected.map((name) => (
            <li key={name} className="py-0.5">
              {name}
            </li>
          ))}
        </ul>
      ) : null}
      <div className="flex flex-wrap gap-2 pt-5">
        <Primary onClick={onConfirm}>Move slot to {targetName}</Primary>
        <Secondary onClick={onCancel} autoFocus>
          Cancel
        </Secondary>
      </div>
    </EdgeShell>
  );
}

/** A2: external link confirmation. The full URL is a wrapping
 * mono readout, never truncated silently; nothing opens
 * automatically. */
export function ExternalLinkView({
  characterName,
  url,
  onOpen,
  onCopy,
  onCancel,
}: {
  characterName: string;
  url: string;
  onOpen: () => void;
  onCopy: () => void;
  onCancel: () => void;
}) {
  return (
    <EdgeShell title="Open link outside Lobby?">
      <p className="pt-2 text-ink2">
        This link will open in the system browser, outside the {characterName}{" "}
        session and connection route in Lobby.
      </p>
      <p className="chrome-log mt-3 p-3 font-mono text-[11px] leading-5 break-all text-ink2">
        {url}
      </p>
      <div className="flex flex-wrap gap-2 pt-5">
        <Primary onClick={onOpen}>Open in system browser</Primary>
        <Secondary onClick={onCopy}>Copy link</Secondary>
        <Secondary onClick={onCancel} autoFocus>
          Cancel
        </Secondary>
      </div>
    </EdgeShell>
  );
}

/** A3: vault export with passphrase + repeat, inline error. */
export function VaultExportView({
  onExport,
  onCancel,
}: {
  onExport: (passphrase: string) => void;
  onCancel: () => void;
}) {
  const [passphrase, setPassphrase] = useState("");
  const [repeat, setRepeat] = useState("");
  const [error, setError] = useState<string | null>(null);
  const submit = () => {
    if (passphrase.length === 0) {
      setError("Passphrase must not be empty.");
      return;
    }
    if (passphrase !== repeat) {
      setError("Passphrase and its repeat do not match.");
      return;
    }
    onExport(passphrase);
  };
  return (
    <EdgeShell title="Export vault">
      <p className="pt-2 text-ink2">
        The vault file contains your Characters and proxy configs, locked with
        the passphrase you set here. Anyone with the file and its passphrase can
        open its contents.
      </p>
      <div className="flex flex-col gap-2 pt-4">
        <label className="sr-only" htmlFor="vault-export-passphrase">
          Vault passphrase
        </label>
        <input
          id="vault-export-passphrase"
          type="password"
          value={passphrase}
          onChange={(e) => setPassphrase(e.target.value)}
          placeholder="Passphrase"
          aria-describedby={error ? "vault-export-error" : undefined}
          className="chrome-input max-w-[320px] px-3 py-2 text-ink1"
        />
        <label className="sr-only" htmlFor="vault-export-repeat">
          Repeat vault passphrase
        </label>
        <input
          id="vault-export-repeat"
          type="password"
          value={repeat}
          onChange={(e) => setRepeat(e.target.value)}
          placeholder="Repeat passphrase"
          aria-describedby={error ? "vault-export-error" : undefined}
          className="chrome-input max-w-[320px] px-3 py-2 text-ink1"
        />
      </div>
      {error ? (
        <p id="vault-export-error" role="alert" className="pt-2 text-crimson">
          {error}
        </p>
      ) : null}
      {passphrase.length === 0 || repeat.length === 0 ? (
        <p className="pt-2 text-[12px] text-ink4">
          Enter and repeat the passphrase to enable export.
        </p>
      ) : passphrase !== repeat ? (
        <p className="pt-2 text-[12px] text-ink4">
          Passphrase and its repeat must match to enable export.
        </p>
      ) : null}
      <div className="flex gap-2 pt-5">
        <Primary
          onClick={submit}
          disabled={
            passphrase.length === 0 ||
            repeat.length === 0 ||
            passphrase !== repeat
          }
        >
          Export vault
        </Primary>
        <Secondary onClick={onCancel} autoFocus>
          Cancel
        </Secondary>
      </div>
    </EdgeShell>
  );
}

/** A4: vault import replace confirmation (passphrase error
 * itself stays section 3, inline in Settings). */
export function VaultImportView({
  characterCount,
  configCount,
  onConfirm,
  onCancel,
}: {
  characterCount: number;
  configCount: number;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  return (
    <EdgeShell title="Import this vault?">
      <p className="pt-2 text-ink2">
        This file contains {characterCount} Characters and {configCount}{" "}
        configs. The current vault is replaced only after the import fully
        succeeds. If it fails, the current vault does not change.
      </p>
      <div className="flex gap-2 pt-5">
        <Primary onClick={onConfirm}>Import and replace</Primary>
        <Secondary onClick={onCancel} autoFocus>
          Cancel
        </Secondary>
      </div>
    </EdgeShell>
  );
}

/** Section 5: leak-check, three distinct states. A stale or
 * unverified result is never shown as safe, and the real IP
 * never appears on this surface. */
export type LeakState = "failed" | "unverified" | "passed";

export function LeakCheckRow({
  state,
  path,
  checkedAt,
  onRun,
  onPools,
  onSuspend,
}: {
  state: LeakState;
  path: string;
  checkedAt: string | null;
  onRun: () => void;
  onPools: () => void;
  onSuspend: (() => void) | null;
}) {
  const label =
    state === "failed"
      ? "Leak check failed"
      : state === "passed"
        ? `Leak check passed${checkedAt ? ` · ${checkedAt}` : ""}`
        : "Not verified yet";
  return (
    <div className="chrome-row py-3">
      <p className="flex items-center gap-2">
        <span
          className={`inline-block h-[5px] w-[5px] shrink-0 rotate-45 ${
            state === "failed"
              ? "bg-crimson"
              : state === "passed"
                ? "bg-emerald"
                : "border border-ink4"
          }`}
          aria-hidden="true"
        />
        <span className={state === "failed" ? "text-crimson" : "text-ink2"}>
          {label}
        </span>
        <span className="text-ink4">{path}</span>
      </p>
      {state === "failed" ? (
        <p className="pt-1 text-ink3">
          The {path} route was detected outside the tunnel. Detail lives only in
          Logs, opened explicitly.
        </p>
      ) : null}
      <div className="flex flex-wrap gap-2 pt-3">
        <Secondary onClick={onRun}>Run leak check again</Secondary>
        <Secondary onClick={onPools}>Open Proxy Pools</Secondary>
        {onSuspend ? (
          <Secondary onClick={onSuspend}>
            Suspend Character until fixed
          </Secondary>
        ) : null}
      </div>
    </div>
  );
}

/** Section 6: updater states on one calm chrome surface.
 * Minisign verification failure never offers install-anyway,
 * and restart is never automatic. */
export type UpdateState =
  | { kind: "idle" }
  | { kind: "available"; version: string }
  | { kind: "downloading"; version: string; percent: number | null }
  | { kind: "failed" }
  | { kind: "ready"; version: string; closing: string[] };

export function UpdateRow({
  state,
  onDownload,
  onLater,
  onRetry,
  onLog,
  onRestart,
  onCheck,
}: {
  state: UpdateState;
  onDownload: () => void;
  onLater: () => void;
  onRetry: () => void;
  onLog: () => void;
  onRestart: () => void;
  onCheck: () => void;
}) {
  return (
    <div className="chrome-row py-3" aria-live="polite">
      {state.kind === "idle" ? (
        <div className="flex items-center justify-between gap-4">
          <span className="text-ink2">Lobby updates</span>
          <Secondary onClick={onCheck}>Check for updates</Secondary>
        </div>
      ) : null}
      {state.kind === "available" ? (
        <div className="flex flex-wrap items-center gap-3">
          <span className="flex-1 text-ink1">
            Lobby {state.version} is available.
          </span>
          <Primary onClick={onDownload}>Download</Primary>
          <Secondary onClick={onLater}>Later</Secondary>
        </div>
      ) : null}
      {state.kind === "downloading" ? (
        <p className="text-ink2">
          Downloading Lobby {state.version}
          {state.percent === null ? "…" : ` · ${state.percent}%`}
        </p>
      ) : null}
      {state.kind === "failed" ? (
        <div className="flex flex-wrap items-center gap-3">
          <span
            className="flex flex-1 items-center gap-2 text-crimson"
            role="alert"
          >
            <span
              className="inline-block h-[5px] w-[5px] shrink-0 rotate-45 bg-crimson"
              aria-hidden="true"
            />
            Update not verified — not installed.
          </span>
          <Secondary onClick={onRetry}>Try again</Secondary>
          <Secondary onClick={onLog}>View log</Secondary>
        </div>
      ) : null}
      {state.kind === "ready" ? (
        <div>
          <p className="text-ink1">
            Update ready. Restart Lobby to install it.
          </p>
          {state.closing.length > 0 ? (
            <p className="pt-1 text-ink3">
              Characters that will close: {state.closing.join(", ")}.
            </p>
          ) : null}
          <div className="flex gap-2 pt-3">
            <Primary onClick={onRestart}>Restart now</Primary>
            <Secondary onClick={onLater}>Later</Secondary>
          </div>
        </div>
      ) : null}
    </div>
  );
}
