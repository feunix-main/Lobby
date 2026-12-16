# Security

## Branch protection

The `main` branch is protected by the `protect-main` repository ruleset.

- Changes land through a pull request. Direct pushes to `main` are not
  the normal flow.
- Required status checks must pass before merging (7):
  `ubuntu` and `windows` from the `ci` workflow, `spike-windows`
  from the Spike 01 workflow, and `analyze (actions)`,
  `analyze (go)`, `analyze (javascript-typescript)`, and
  `analyze (rust)` from the CodeQL workflow.
- No approving review is required. Lobby has a single maintainer, so a
  required approval would deadlock merges; the pull request itself is
  the reviewable record.
- Force pushes to `main` and deletion of `main` are blocked.
- The repository admin role can bypass the ruleset for emergency fixes
  only. Normal work, including maintainer work, goes through a branch
  and a pull request with green required checks.

The `ci` and `spike01-windows` workflows run on every pull request
(no path filter), so their checks can be ruleset-required without
deadlocking documentation-only pull requests.

## Content Security Policy

The Lobby shell runs under a strict CSP (`app.security.csp` in
`src-tauri/tauri.conf.json`): `default-src 'none'`, scripts and
fonts from the bundle only, images from the bundle plus `data:`
(the grain veil), styles from the bundle plus inline style
attributes, and connections only to the Tauri IPC endpoints
(`ipc:` and `http://ipc.localhost`). Account panels are separate
child webviews loading their own pages; the shell CSP neither
restricts nor protects them. A looser `devCsp` exists only for
the Vite dev server.

## Dependencies

Dependabot alerts and security updates are enabled. Major-version
Dependabot pull requests are reviewed and merged deliberately, never
auto-merged, because some upgrades must move atomically with related
crates.
