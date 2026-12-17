import { useEffect, useRef, useState } from "react";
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
  onAssign: (poolId: string | null) => void;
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
                  onAssign(pool.id);
                  setNotice(
                    `${pool.name} assigned to ${activeName ?? "Character"}.`,
                  );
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
            onAssign(null);
            setNotice(`Route cleared for ${activeName ?? "Character"}.`);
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

/** Logs is honest about what exists (Gate D): the host records
 * nothing for this surface yet, so no lines are invented. */
export function LogsView() {
  return (
    <section aria-label="Logs">
      <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
        Logs
      </h1>
      <p className="pt-1 text-ink3">
        Logs are not implemented yet. Nothing is recorded here.
      </p>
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
