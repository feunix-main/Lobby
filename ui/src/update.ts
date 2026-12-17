/** Updater states (EDGE-STATES section 6). Checking and
 * up-to-date are Settings-surface feedback only; the top Page A
 * band carries available/downloading/ready/failed so one
 * surface speaks at a time. A check failure is not a
 * verification failure and never claims either. */
export type UpdateState =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "upToDate"; version: string }
  | { kind: "checkFailed" }
  | { kind: "available"; version: string }
  | { kind: "downloading"; version: string; percent: number | null }
  | { kind: "failed" }
  | { kind: "ready"; version: string; closing: string[] };

export interface UpdateCheckResult {
  version: string | null;
  current_version: string;
}

/** Outcome of one finished check: a newer version, already
 * current, or the check itself failed (null). */
export function updateCheckOutcome(
  result: UpdateCheckResult | null,
): UpdateState {
  if (result === null) return { kind: "checkFailed" };
  if (result.version) return { kind: "available", version: result.version };
  return { kind: "upToDate", version: result.current_version };
}

/** States that may speak in the top Page A band. */
export function isTopBandUpdate(state: UpdateState): boolean {
  return (
    state.kind === "available" ||
    state.kind === "downloading" ||
    state.kind === "ready" ||
    state.kind === "failed"
  );
}
