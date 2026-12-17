/**
 * External-link confirmation guard (P1 TOCTOU fix).
 *
 * A page can request new windows at any moment, including while
 * another full-area dialog is already shown. The dialog the user
 * is looking at must never be silently swapped for a different
 * one: a second request while any edge dialog is open is dropped,
 * and only http(s) links ever reach the confirmation. The open
 * action is bound to the exact URL that was rendered, captured
 * at render time, so what the user read is what opens.
 */

export function isHttpUrl(url: string): boolean {
  try {
    const parsed = new URL(url);
    return (
      (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      parsed.hostname !== ""
    );
  } catch {
    return false;
  }
}

/**
 * Decide the next edge dialog for an incoming external-link
 * request. An already-open dialog (any kind) always wins; a
 * non-http(s) request never opens a dialog at all.
 */
export function externalLinkEdge<T>(
  current: T | null,
  incoming: T & { url: string },
): T | null {
  if (current !== null) return current;
  if (!isHttpUrl(incoming.url)) return null;
  return incoming;
}
