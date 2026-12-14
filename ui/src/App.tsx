import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";

/**
 * PR1 shell: fixed 272px sidebar, v31 concentric cutout/moat,
 * Paper B frame, permanent 32px info-bar reserve strip, square
 * HWND airspace inset, Frosted Smoked Stone-Glass material.
 * Placeholder rail content is PR1-only: roster/tier (PR2) and
 * chrome views (PR3) replace it; routing (PR4), edge states (PR5).
 * No keyboard shortcuts; native Tab/Enter/Escape only.
 */
export function App() {
  const paperBRef = useRef<HTMLDivElement>(null);
  const [chromeView, setChromeView] = useState(false);

  useEffect(() => {
    const el = paperBRef.current;
    if (!el) return;
    const report = () => {
      const r = el.getBoundingClientRect();
      void invoke("set_airspace", {
        paperB: { x: r.x, y: r.y, width: r.width, height: r.height },
        visible: !chromeView,
      }).catch(() => {
        // Browser-only preview (no Tauri host): shell still renders.
      });
    };
    report();
    const observer = new ResizeObserver(report);
    observer.observe(el);
    window.addEventListener("resize", report);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", report);
    };
  }, [chromeView]);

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
        {/* Roster scroll region only; the dock below stays fixed
            and never scrolls with the roster. */}
        <nav
          className="scroll-sidebar min-h-0 flex-1 overflow-y-auto px-3 py-1"
          aria-label="Characters"
        >
          <p className="px-1 py-2 text-ink3">No characters yet</p>
        </nav>
        <div className="hairline-tapered mx-3" aria-hidden="true" />
        <div className="flex shrink-0 flex-col gap-1 p-3">
          <button
            type="button"
            className="pressable border border-transparent px-3 py-2 text-left text-ink2 transition-colors duration-150 hover:bg-hover hover:text-ink1"
            style={{ borderRadius: "var(--r-md)" }}
            onClick={() => setChromeView((v) => !v)}
          >
            {chromeView ? "Back to account" : "Settings"}
          </button>
          <p className="px-3 pt-1 font-mono text-[11px] text-ink4">1A / 2W</p>
        </div>
      </aside>

      {/* v31 outer breathing: 10px top/right/bottom, 0 left. */}
      <main className="min-w-0 flex-1" style={{ padding: "10px 10px 10px 0" }}>
        {/* Concentric cutout: radius 11px, moat Layer 0, 5px all
            sides; Paper B radius 6px inside (11 = 6 + 5). */}
        <div
          className="h-full"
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
            {/* Permanent info-bar reserve strip: always 32px, empty
                state blends into the Paper B frame. WebView2 bounds
                never change when an alert appears. */}
            <div
              className="flex items-center px-4"
              style={{ height: "var(--infobar-h)" }}
              aria-live="polite"
            />
            {chromeView ? (
              <section className="scroll-paper mx-auto h-[calc(100%-var(--infobar-h))] max-w-[var(--content-max-w)] overflow-y-auto px-6 py-4">
                <h1 className="heading-shadow text-[15px] font-semibold tracking-[-0.014em]">
                  Settings
                </h1>
                <p className="pt-2 text-ink3">
                  Full-area chrome view. The account webview is hidden, not
                  resized.
                </p>
              </section>
            ) : null}
          </div>
        </div>
      </main>
    </div>
  );
}
