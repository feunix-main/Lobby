# Security

## Branch protection

The `main` branch is protected by the `protect-main` repository ruleset.

- Changes land through a pull request. Direct pushes to `main` are not
  the normal flow.
- Required status checks must pass before merging:
  `analyze (actions)`, `analyze (go)`, `analyze (javascript-typescript)`,
  and `analyze (rust)` from the CodeQL workflow.
- No approving review is required. Lobby has a single maintainer, so a
  required approval would deadlock merges; the pull request itself is
  the reviewable record.
- Force pushes to `main` and deletion of `main` are blocked.
- The repository admin role can bypass the ruleset for emergency fixes
  only. Normal work, including maintainer work, goes through a branch
  and a pull request with green required checks.

The product `ci` and `spike01-windows` workflows are path-filtered and
run on branch pushes. Their results are visible on the pull request
head commit, but they are not ruleset-required checks, because a
documentation-only pull request does not trigger them and would never
become mergeable. Adding them as required checks needs those workflows
to run on every pull request first.

## Dependencies

Dependabot alerts and security updates are enabled. Major-version
Dependabot pull requests are reviewed and merged deliberately, never
auto-merged, because some upgrades must move atomically with related
crates.
