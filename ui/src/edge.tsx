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
 * action (Batal) for destructive confirmations.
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
    <EdgeShell title="WebView2 Runtime belum terpasang">
      <p className="pt-2 text-ink2">
        Lobby membutuhkan Microsoft Edge WebView2 Runtime untuk membuka
        Character, dan runtime itu belum ada di Windows ini. Pasang sekali saja;
        Character dan config kamu tidak berubah.
      </p>
      {state === "installing" ? (
        <p className="pt-3 text-ink3" aria-live="polite">
          Memasang WebView2 Runtime…
        </p>
      ) : null}
      {state === "failed" ? (
        <p className="pt-3 text-crimson" role="alert">
          Pemasangan belum berhasil. Periksa koneksi, lalu coba lagi.
        </p>
      ) : null}
      {state === "offline" ? (
        <p className="pt-3 text-crimson" role="alert">
          Tidak ada koneksi untuk mengunduh runtime. Sambungkan internet, lalu
          coba lagi.
        </p>
      ) : null}
      <div className="flex gap-2 pt-5">
        <Primary onClick={onInstall} disabled={state === "installing"}>
          {state === "failed" || state === "offline"
            ? "Coba lagi"
            : "Pasang WebView2 Runtime"}
        </Primary>
        <Secondary onClick={onClose}>Tutup Lobby</Secondary>
      </div>
      {state === "installing" ? (
        <p className="pt-2 text-[12px] text-ink4">
          Tombol pemasangan nonaktif selama runtime dipasang.
        </p>
      ) : null}
    </EdgeShell>
  );
}

/** Section 4: tunnel dropped mid-session, fail-closed. The
 * info-bar keeps the locked alert copy; this full-area view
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
    <EdgeShell title="Koneksi Character terputus dengan aman">
      <p className="pt-2 text-ink2">
        Tunnel {name} lewat {config} terputus, jadi sesinya dijeda. Character
        ini tidak dialihkan ke koneksi langsung.
      </p>
      <p className="flex items-center gap-2 pt-3 text-ink3">
        <span
          className="inline-block h-[5px] w-[5px] shrink-0 rotate-45 bg-crimson"
          aria-hidden="true"
        />
        Fail-Closed · latency —
      </p>
      <div className="flex flex-wrap gap-2 pt-5">
        <Primary onClick={onRetry}>Coba sambungkan lagi</Primary>
        <Secondary onClick={onChooseConfig}>Pilih config lain</Secondary>
        <Secondary onClick={onCloseCharacter}>Tutup Character</Secondary>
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
    <EdgeShell title="Belum ada Character">
      <p className="pt-2 text-ink2">
        Tambahkan Character untuk mulai, lalu atur proxy pool-nya. Character
        yang dihapus semua juga kembali ke tampilan ini; vault dan config yang
        tersimpan tidak berubah.
      </p>
      <div className="flex flex-wrap gap-2 pt-5">
        <Primary onClick={onAdd}>+ New Character</Primary>
        <Secondary onClick={onPools}>Buka Proxy Pools</Secondary>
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
    <EdgeShell title="Batas Warm penuh">
      <p className="pt-2 text-ink2">
        Dua Character Warm saat ini menjaga laptop tetap ringan. Untuk
        menghangatkan {targetName}, pilih satu Character Warm untuk di-suspend;
        stream latarnya akan berhenti.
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
              Suspend {c.name}, lalu Warm {targetName}
            </Secondary>
          </li>
        ))}
      </ul>
      <div className="flex gap-2 pt-5">
        <Secondary onClick={onCancel} autoFocus>
          Batal
        </Secondary>
      </div>
    </EdgeShell>
  );
}

/** Section 8: waking a Discarded Character, and its failure. */
export function WakeView({ name }: { name: string }) {
  return (
    <EdgeShell title={`Membuka ${name}…`}>
      <p className="pt-2 text-ink3" aria-live="polite">
        Menyiapkan sesi {name}. Character menjadi Active hanya setelah webview
        siap.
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
    <EdgeShell title={`${name} belum bisa dibuka`}>
      <p className="flex items-center gap-2 pt-2 text-crimson" role="alert">
        <span
          className="inline-block h-[5px] w-[5px] shrink-0 rotate-45 bg-crimson"
          aria-hidden="true"
        />
        Profil atau koneksi Character ini bermasalah; Character tidak ditandai
        Active.
      </p>
      <div className="flex gap-2 pt-5">
        <Primary onClick={onRetry}>Coba lagi</Primary>
        <Secondary onClick={onBack} autoFocus>
          Kembali ke daftar
        </Secondary>
      </div>
    </EdgeShell>
  );
}

/** A1: Proton slot kick confirmation. Affected Characters are
 * named one per line when the slot is shared (refcount > 1);
 * initial focus stays on Batal. */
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
    <EdgeShell title="Pindah slot Proton?">
      <p className="pt-2 text-ink2">
        {first} sedang memakai slot Proton lewat {activeConfig}. Mengaktifkan{" "}
        {newConfig} untuk {targetName} akan menghentikan tunnel {first} dan
        mempause sesinya. Character lain tidak berubah.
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
        <Primary onClick={onConfirm}>Pindah slot ke {targetName}</Primary>
        <Secondary onClick={onCancel} autoFocus>
          Batal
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
    <EdgeShell title="Buka tautan di luar Lobby?">
      <p className="pt-2 text-ink2">
        Tautan ini akan dibuka di browser sistem, di luar sesi dan jalur koneksi{" "}
        {characterName} di Lobby.
      </p>
      <p className="chrome-log mt-3 p-3 font-mono text-[11px] leading-5 break-all text-ink2">
        {url}
      </p>
      <div className="flex flex-wrap gap-2 pt-5">
        <Primary onClick={onOpen}>Buka di browser sistem</Primary>
        <Secondary onClick={onCopy}>Salin tautan</Secondary>
        <Secondary onClick={onCancel} autoFocus>
          Batal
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
      setError("Passphrase tidak boleh kosong.");
      return;
    }
    if (passphrase !== repeat) {
      setError("Passphrase dan ulangannya tidak cocok.");
      return;
    }
    onExport(passphrase);
  };
  return (
    <EdgeShell title="Ekspor vault">
      <p className="pt-2 text-ink2">
        File vault berisi Character dan config proxy kamu, terkunci passphrase
        yang kamu tetapkan di sini. Siapa pun yang punya file dan passphrase-nya
        bisa membuka isinya.
      </p>
      <div className="flex flex-col gap-2 pt-4">
        <label className="sr-only" htmlFor="vault-export-passphrase">
          Passphrase vault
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
          Ulangi passphrase vault
        </label>
        <input
          id="vault-export-repeat"
          type="password"
          value={repeat}
          onChange={(e) => setRepeat(e.target.value)}
          placeholder="Ulangi passphrase"
          aria-describedby={error ? "vault-export-error" : undefined}
          className="chrome-input max-w-[320px] px-3 py-2 text-ink1"
        />
      </div>
      {error ? (
        <p id="vault-export-error" role="alert" className="pt-2 text-crimson">
          {error}
        </p>
      ) : null}
      <div className="flex gap-2 pt-5">
        <Primary onClick={submit}>Ekspor vault</Primary>
        <Secondary onClick={onCancel} autoFocus>
          Batal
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
    <EdgeShell title="Impor vault ini?">
      <p className="pt-2 text-ink2">
        File ini berisi {characterCount} Character dan {configCount} config.
        Vault yang sekarang hanya diganti setelah impor berhasil penuh. Bila
        gagal, vault sekarang tidak berubah.
      </p>
      <div className="flex gap-2 pt-5">
        <Primary onClick={onConfirm}>Impor dan ganti</Primary>
        <Secondary onClick={onCancel} autoFocus>
          Batal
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
      ? "Leak-check gagal"
      : state === "passed"
        ? `Leak-check lulus${checkedAt ? ` · ${checkedAt}` : ""}`
        : "Belum terverifikasi";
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
          Jalur {path} terdeteksi di luar tunnel. Detail hanya ada di Logs yang
          dibuka eksplisit.
        </p>
      ) : null}
      <div className="flex flex-wrap gap-2 pt-3">
        <Secondary onClick={onRun}>Jalankan leak-check lagi</Secondary>
        <Secondary onClick={onPools}>Buka Proxy Pools</Secondary>
        {onSuspend ? (
          <Secondary onClick={onSuspend}>
            Suspend Character sampai beres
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
          <span className="text-ink2">Pembaruan Lobby</span>
          <Secondary onClick={onCheck}>Periksa pembaruan</Secondary>
        </div>
      ) : null}
      {state.kind === "available" ? (
        <div className="flex flex-wrap items-center gap-3">
          <span className="flex-1 text-ink1">
            Lobby {state.version} tersedia.
          </span>
          <Primary onClick={onDownload}>Unduh</Primary>
          <Secondary onClick={onLater}>Nanti</Secondary>
        </div>
      ) : null}
      {state.kind === "downloading" ? (
        <p className="text-ink2">
          Mengunduh Lobby {state.version}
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
            Update tidak terverifikasi — tidak dipasang.
          </span>
          <Secondary onClick={onRetry}>Coba lagi</Secondary>
          <Secondary onClick={onLog}>Lihat log</Secondary>
        </div>
      ) : null}
      {state.kind === "ready" ? (
        <div>
          <p className="text-ink1">
            Update siap. Restart Lobby untuk memasangnya.
          </p>
          {state.closing.length > 0 ? (
            <p className="pt-1 text-ink3">
              Character yang akan tertutup: {state.closing.join(", ")}.
            </p>
          ) : null}
          <div className="flex gap-2 pt-3">
            <Primary onClick={onRestart}>Restart sekarang</Primary>
            <Secondary onClick={onLater}>Nanti</Secondary>
          </div>
        </div>
      ) : null}
    </div>
  );
}
