import { useEffect, useRef, useState } from "react";
import {
  LeakCheckRow,
  type LeakState,
  UpdateRow,
  type UpdateState,
} from "./edge";

/**
 * PR3 chrome views: Settings / Pools / Logs full-area tabs and
 * full-area confirmations. The sidebar always stays visible; the
 * account webview is hidden (IsVisible=false) by the host while a
 * chrome view is open. No floating modal, no snapshot backdrop.
 * Dropdowns are the custom .cselect only (zero native select) and
 * live only inside chrome views, never over a visible account
 * webview. Copy follows EDGE-STATES.md where it applies; routing
 * assignment lands with the vault, so pool actions here are local
 * state only and every pool reads Standby (zero traffic, latency
 * null). The routing engine itself (lobby-netd, single Proton
 * slot, fail-closed) is live behind each Character endpoint.
 */

export type ChromeView = "settings" | "pools" | "logs";

export interface CSelectOption {
  value: string;
  label: string;
}

interface CSelectProps {
  label: string;
  value: string;
  options: CSelectOption[];
  onChange: (value: string) => void;
  defaultOpen?: boolean;
}

/** Custom smoked stone-glass dropdown (DESIGN.md section 5):
 * recessed stone-slab trigger, chevron rotates, popover anchored
 * to the trigger rect, selected option gets a SAND wash and a
 * right-aligned 5px micro-diamond, no checkmark. Native Tab /
 * Enter / Escape / Arrow keys only. */
export function CSelect({
  label,
  value,
  options,
  onChange,
  defaultOpen = false,
}: CSelectProps) {
  const [open, setOpen] = useState(defaultOpen);
  const [rect, setRect] = useState<DOMRect | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const selected = options.find((o) => o.value === value) ?? options[0];

  useEffect(() => {
    if (defaultOpen && triggerRef.current)
      setRect(triggerRef.current.getBoundingClientRect());
    // Anchors the initially open popover (QA state shot).
  }, [defaultOpen]);

  useEffect(() => {
    if (!open) return;
    const close = () => setOpen(false);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    const onPointer = (e: PointerEvent) => {
      if (!(e.target as HTMLElement).closest(".cselect")) setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointerdown", onPointer);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", close, true);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointerdown", onPointer);
      window.removeEventListener("resize", close);
      window.removeEventListener("scroll", close, true);
    };
  }, [open]);

  const toggle = () => {
    if (!open && triggerRef.current)
      setRect(triggerRef.current.getBoundingClientRect());
    setOpen((v) => !v);
  };

  const pick = (next: string) => {
    onChange(next);
    setOpen(false);
    triggerRef.current?.focus();
  };

  const onListKey = (e: React.KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const items = Array.from(
      e.currentTarget.querySelectorAll<HTMLButtonElement>("[role=option]"),
    );
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    const next =
      e.key === "ArrowDown"
        ? Math.min(index + 1, items.length - 1)
        : Math.max(index - 1, 0);
    items[next]?.focus();
  };

  const flipUp = rect !== null && rect.bottom > window.innerHeight - 220;

  return (
    <span className="cselect relative inline-block">
      <button
        ref={triggerRef}
        type="button"
        className="cselect-trigger pressable flex items-center justify-between gap-3 px-3 py-2 text-left text-ink1"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={label}
        onClick={toggle}
      >
        <span className="truncate">{selected?.label}</span>
        <svg
          width="12"
          height="12"
          viewBox="0 0 12 12"
          aria-hidden="true"
          className="cselect-chevron shrink-0 text-ink3"
          style={{ transform: open ? "rotate(180deg)" : undefined }}
        >
          <path
            d="M2.5 4.5 6 8l3.5-3.5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.4"
            strokeLinecap="round"
          />
        </svg>
      </button>
      {open && rect ? (
        <span
          role="listbox"
          aria-label={label}
          className="cselect-popover fixed z-[42] block py-1"
          style={{
            left: rect.left,
            width: rect.width,
            ...(flipUp
              ? { bottom: window.innerHeight - rect.top + 4 }
              : { top: rect.bottom + 4 }),
          }}
          onKeyDown={onListKey}
        >
          {options.map((option) => (
            <button
              key={option.value}
              type="button"
              role="option"
              aria-selected={option.value === value}
              className={`cselect-option flex w-full items-center justify-between px-3 py-1.5 text-left ${
                option.value === value
                  ? "cselect-option-selected text-ink1"
                  : "text-ink2"
              }`}
              onClick={() => pick(option.value)}
            >
              <span className="truncate">{option.label}</span>
              {option.value === value ? (
                <span
                  className="inline-block h-[5px] w-[5px] shrink-0 rotate-45 bg-accent"
                  aria-hidden="true"
                />
              ) : null}
            </button>
          ))}
        </span>
      ) : null}
    </span>
  );
}

interface SwitchProps {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}

/** Switch: ON is Warm SAND, never green (DESIGN.md section 5). */
export function Switch({ label, checked, onChange }: SwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      className={`switch pressable ${checked ? "switch-on" : ""}`}
      onClick={() => onChange(!checked)}
    >
      <span className="switch-knob" aria-hidden="true" />
    </button>
  );
}

function Row({
  title,
  hint,
  children,
}: {
  title: string;
  hint: string;
  children: React.ReactNode;
}) {
  return (
    <div className="chrome-row flex items-center justify-between gap-6 py-3">
      <span className="min-w-0">
        <span className="block text-ink1">{title}</span>
        <span className="block text-[12px] text-ink4">{hint}</span>
      </span>
      <span className="shrink-0">{children}</span>
    </div>
  );
}

export function SettingsView({
  onConfirmVaultExport,
  onConfirmVaultImport,
  vaultErrorSeed = null,
  vaultAttempts = 0,
  update,
  onUpdateDownload,
  onUpdateLater,
  onUpdateRetry,
  onUpdateLog,
  onUpdateRestart,
  onUpdateCheck,
  cselectOpen = false,
}: {
  onConfirmVaultExport: () => void;
  onConfirmVaultImport: () => void;
  vaultErrorSeed?: string | null;
  vaultAttempts?: number;
  update: UpdateState;
  onUpdateDownload: () => void;
  onUpdateLater: () => void;
  onUpdateRetry: () => void;
  onUpdateLog: () => void;
  onUpdateRestart: () => void;
  onUpdateCheck: () => void;
  cselectOpen?: boolean;
}) {
  const [idle, setIdle] = useState("discard");
  const [warmLimit, setWarmLimit] = useState("2");
  const [confirmDiscard, setConfirmDiscard] = useState(true);
  const [reduceMotion, setReduceMotion] = useState(false);
  const [passphrase, setPassphrase] = useState("");
  const [vaultError] = useState<string | null>(vaultErrorSeed);
  const passphraseRef = useRef<HTMLInputElement>(null);

  // Routine feedback is an inline crossfade beside the action
  // (DESIGN.md section 4): no notification in the 272px sidebar,
  // at most one action, auto-recovering after 2.5 seconds. The
  // generation token keeps a stale timer from clearing newer
  // feedback.
  const [saved, setSaved] = useState(false);
  const savedGen = useRef(0);
  const save = () => {
    savedGen.current += 1;
    const gen = savedGen.current;
    setSaved(true);
    window.setTimeout(() => {
      if (savedGen.current === gen) setSaved(false);
    }, 2500);
  };

  return (
    <section aria-label="Settings">
      <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
        Settings
      </h1>
      <p className="pt-1 text-ink3">
        Memory tiers and vault. Routing per Character lands with the pool
        controls; nothing here starts network traffic.
      </p>
      <div className="pt-3">
        <Row
          title="Idle Characters"
          hint="Discard is the default idle tier; Suspended is a short grace tier only."
        >
          <CSelect
            label="Idle Characters"
            defaultOpen={cselectOpen}
            value={idle}
            onChange={setIdle}
            options={[
              { value: "discard", label: "Discard when idle" },
              { value: "grace", label: "Suspend 60s, then Discard" },
            ]}
          />
        </Row>
        <Row
          title="Warm limit"
          hint="1 Active plus at most 2 Warm keeps the laptop light."
        >
          <CSelect
            label="Warm limit"
            value={warmLimit}
            onChange={setWarmLimit}
            options={[
              { value: "1", label: "1 Warm" },
              { value: "2", label: "2 Warm" },
            ]}
          />
        </Row>
        <Row
          title="Confirm before Discard"
          hint="Ask in a full-area view before closing a Character session."
        >
          <Switch
            label="Confirm before Discard"
            checked={confirmDiscard}
            onChange={setConfirmDiscard}
          />
        </Row>
        <Row
          title="Reduce motion"
          hint="Turns off transform animation in chrome."
        >
          <Switch
            label="Reduce motion"
            checked={reduceMotion}
            onChange={setReduceMotion}
          />
        </Row>
      </div>
      <h2 className="heading-shadow pt-6 text-[13px] font-semibold">Vault</h2>
      <p className="pt-1 text-ink3">
        Export or import the encrypted vault file. The current vault never
        changes until an import succeeds in full.
      </p>
      <div className="flex flex-wrap items-center gap-2 pt-3">
        <button
          type="button"
          className="chrome-button pressable px-3 py-2 text-ink1"
          onClick={onConfirmVaultExport}
        >
          Export vault
        </button>
        <label className="sr-only" htmlFor="vault-passphrase">
          Vault passphrase
        </label>
        <input
          ref={passphraseRef}
          id="vault-passphrase"
          type="password"
          value={passphrase}
          onChange={(e) => setPassphrase(e.target.value)}
          placeholder="Passphrase"
          aria-describedby={vaultError ? "vault-error" : undefined}
          className="chrome-input px-3 py-2 text-ink1"
        />
        <button
          type="button"
          className="chrome-button pressable px-3 py-2 text-ink1"
          onClick={onConfirmVaultImport}
          disabled={vaultAttempts >= 3}
        >
          Import vault
        </button>
      </div>
      {vaultError ? (
        <p id="vault-error" role="alert" className="pt-2 text-crimson">
          {vaultError}
        </p>
      ) : null}
      <h2 className="heading-shadow pt-6 text-[13px] font-semibold">
        Pembaruan
      </h2>
      <UpdateRow
        state={update}
        onDownload={onUpdateDownload}
        onLater={onUpdateLater}
        onRetry={onUpdateRetry}
        onLog={onUpdateLog}
        onRestart={onUpdateRestart}
        onCheck={onUpdateCheck}
      />
      <div className="flex items-center gap-3 pt-6">
        <button
          type="button"
          className="chrome-button-primary pressable px-4 py-2"
          onClick={save}
        >
          Save settings
        </button>
        {saved ? (
          <span
            className="inline-feedback flex items-center gap-2"
            aria-live="polite"
          >
            <span className="text-ink2">Settings saved</span>
            <button
              type="button"
              className="pressable border border-transparent px-2 py-0.5 text-accent"
              style={{ borderRadius: "var(--r-sm)" }}
              onClick={() => {
                setIdle("discard");
                setSaved(false);
              }}
            >
              Undo
            </button>
          </span>
        ) : null}
      </div>
    </section>
  );
}

interface Pool {
  id: string;
  name: string;
  kind: string;
  status: string;
}

const POOL_SEED: Pool[] = [
  { id: "p-1", name: "Proton Free NL", kind: "WireGuard", status: "Standby" },
  { id: "p-2", name: "Proton Free JP", kind: "WireGuard", status: "Standby" },
  { id: "p-3", name: "Direct", kind: "No proxy", status: "Standby" },
];

export function PoolsView({
  leakState = "unverified",
  onKickSlot,
  onSuspendActive,
}: {
  leakState?: LeakState;
  onKickSlot: (poolName: string) => void;
  onSuspendActive: (() => void) | null;
}) {
  const [mode, setMode] = useState("wireguard");
  const [pools, setPools] = useState<Pool[]>(POOL_SEED);
  const [leak, setLeak] = useState<LeakState>(leakState);
  const [importError, setImportError] = useState<string | null>(null);
  const [duplicate, setDuplicate] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  // Section 2: atomic import, safe cause only, never key values.
  // A config enters the pool only after both sections parse; a
  // failed file never reaches Standby and triggers no traffic.
  const importFile = async (file: File) => {
    const text = await file.text();
    const name = file.name.replace(/\.conf$/i, "");
    if (!text.includes("[Interface]") || !text.includes("[Peer]")) {
      setDuplicate(null);
      setImportError(
        "File ini bukan config WireGuard yang bisa dibaca Lobby. Section [Interface] atau [Peer] tidak ditemukan.",
      );
      return;
    }
    const existing = pools.find((pool) => pool.name === name);
    if (existing) {
      setImportError(null);
      setDuplicate(existing.name);
      return;
    }
    setImportError(null);
    setDuplicate(null);
    setPools((prev) => [
      ...prev,
      {
        id: `p-${prev.length + 1}`,
        name,
        kind: "WireGuard",
        status: "Standby",
      },
    ]);
  };
  return (
    <section aria-label="Proxy Pools">
      <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
        Proxy Pools
      </h1>
      <p className="pt-1 text-ink3">
        Every pool is Standby: zero traffic, latency null, no background health
        check. A pool only connects from an explicit click, and a dropped tunnel
        pauses the session instead of falling back to Direct.
      </p>
      <div className="pt-3">
        <Row
          title="Default routing"
          hint="Applied per Character; Proton Free allows one active slot."
        >
          <CSelect
            label="Default routing"
            value={mode}
            onChange={setMode}
            options={[
              { value: "wireguard", label: "WireGuard (Proton Free)" },
              { value: "http", label: "HTTP proxy" },
              { value: "socks5", label: "SOCKS5 proxy" },
              { value: "direct", label: "Direct" },
            ]}
          />
        </Row>
      </div>
      <ul className="pt-2">
        {pools.map((pool) => (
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
              <span className="text-ink4">{pool.kind}</span>
            </span>
            <span className="flex items-center gap-3">
              <span className="font-mono text-[11px] text-ink3">
                {pool.status} · —
              </span>
              {pool.kind === "WireGuard" ? (
                <button
                  type="button"
                  className="chrome-button pressable px-3 py-1.5 text-ink1"
                  onClick={() => onKickSlot(pool.name)}
                >
                  Aktifkan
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
          aria-label="File config WireGuard"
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
          aria-describedby={importError ? "pool-import-error" : undefined}
          onClick={() => fileRef.current?.click()}
        >
          Import .conf
        </button>
        {importError || duplicate ? (
          <>
            <button
              type="button"
              className="chrome-button pressable px-3 py-2 text-ink2"
              onClick={() => fileRef.current?.click()}
            >
              Pilih file lain
            </button>
            <button
              type="button"
              className="chrome-button pressable px-3 py-2 text-ink2"
              onClick={() => {
                setImportError(null);
                setDuplicate(null);
              }}
            >
              Batal
            </button>
          </>
        ) : null}
      </div>
      {importError ? (
        <p id="pool-import-error" role="alert" className="pt-2 text-crimson">
          {importError}
        </p>
      ) : null}
      {duplicate ? (
        <div className="pt-2">
          <p role="alert" className="text-crimson">
            Config ini sudah ada di pool sebagai {duplicate}.
          </p>
          <div className="flex gap-2 pt-2">
            <button
              type="button"
              className="chrome-button pressable px-3 py-2 text-ink1"
              onClick={() => setDuplicate(null)}
            >
              Lihat config
            </button>
            <button
              type="button"
              className="chrome-button pressable px-3 py-2 text-ink1"
              onClick={() => {
                setPools((prev) => [
                  ...prev,
                  {
                    id: `p-${prev.length + 1}`,
                    name: `${duplicate} salinan`,
                    kind: "WireGuard",
                    status: "Standby",
                  },
                ]);
                setDuplicate(null);
              }}
            >
              Impor sebagai salinan
            </button>
          </div>
        </div>
      ) : null}
      <h2 className="heading-shadow pt-6 text-[13px] font-semibold">
        Leak-check
      </h2>
      <LeakCheckRow
        state={leak}
        path="WebRTC/DNS"
        checkedAt={null}
        onRun={() => setLeak("unverified")}
        onPools={() => {}}
        onSuspend={onSuspendActive}
      />
    </section>
  );
}

const LOG_SEED = [
  "tier Research Active, Warm cap 2 respected",
  "telemetry PrivateUsage poll ok, 3 live environments",
  "pool Proton Free NL Standby, zero traffic",
  "info-bar strip reserved 32px, bounds unchanged",
  "chrome view opened, account webview hidden",
];

export function LogsView({ long = false }: { long?: boolean }) {
  const [level, setLevel] = useState("all");
  const seed = long
    ? Array.from({ length: 60 }, (_, i) => LOG_SEED[i % LOG_SEED.length] ?? "")
    : LOG_SEED;
  const lines =
    level === "all" ? seed : seed.filter((line) => line.includes(level));
  return (
    <section aria-label="Logs">
      <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
        Logs
      </h1>
      <p className="pt-1 text-ink3">
        Local diagnostics only. Exit IP detail appears here only after an
        explicit Test Exit IP click.
      </p>
      <div className="pt-3">
        <Row title="Level" hint="Filter the lines below.">
          <CSelect
            label="Log level"
            value={level}
            onChange={setLevel}
            options={[
              { value: "all", label: "All levels" },
              { value: "tier", label: "Tier" },
              { value: "telemetry", label: "Telemetry" },
              { value: "pool", label: "Pools" },
            ]}
          />
        </Row>
      </div>
      <pre className="chrome-log scroll-paper mt-3 overflow-x-auto p-3 font-mono text-[11px] leading-5 text-ink2">
        {lines.length > 0 ? lines.join("\n") : "No lines at this level."}
      </pre>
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
          Batal
        </button>
      </div>
    </section>
  );
}
