# Keep linked workspace choices, effective access and the menu in sync

Accepted: 2026-12-14

## Problem

An explicit folder selection can become its enclosing project. The menu
prefers the workspace row even if a session grant is wider. Separate writes
can leave disk and live sessions inconsistent. Late responses overwrite the
current list, vanished folders cannot be removed, and a failed optimistic
edit can survive a failed reload.

## Proposal

### Wave 1: selection and storage

- Keep an explicitly selected directory at that exact canonical path.
  Preserve project suggestions for file-based requests. Revalidate before
  saving and on use. A missing picker target is an error, not a parent grant.
- Keep the workspace and session layers in their existing files. Have the
  host provide the effective access and both sources to the desktop; merge
  equal paths by wider access and keep distinct nested roots. Preserve the
  existing semantics of changing or removing both matching grants.
- Coordinate edits touching both layers in SessionStore with the existing
  locks in a fixed order. Read both before writing; avoid rewriting untouched
  rows. If the second write fails, restore the first while still locked and
  report any restoration failure. Serialize publication of fresh snapshots
  to live handles, including after a partial failure. No new journal or disk
  format. This addresses operation failures, not a process crash between
  independent file replacements.

### Wave 2: menu state and recovery

- Key the menu by its current root and positive session id, ignore stale
  responses across reads and mutations, and continue to reload on open.
  Never apply a previous session's row to the current session.
- Include invalid stored paths as clearly unavailable, removable rows only.
  They grant nothing and have no access toggle. Keep validation and effective
  lists separate from management data. A stale path can be removed even
  while missing and does not reappear if later restored.
- Show the effective access and the contributing scopes. Keep the last
  confirmed state on error, including when reconciliation fails; communicate
  list and mutation errors. Preserve the existing menu and control styles.

## Alternatives

Taking the first returned row duplicates policy and hides session-specific
changes. Suppressing stale rows entirely leaves no way to remove them.
Refreshing only on success leaves live sessions out of step with partial
writes. A new database or durable transaction log exceeds the requested fix.

## Acceptance criteria

### Observable main path

Selecting a subdirectory keeps that path. Identical paths in both scopes
display once, with both sources and the host's effective value. Edits and
removal reach affected live sessions; unrelated paths remain intact.

### Boundary, failure, and compatibility matrix

- Exercise both access orderings, nested roots, session-only and workspace-only
  links, missing paths, a failed second-layer operation and unchanged siblings.
- A late read cannot overwrite a newer result. Failed mutations and failed
  reloads leave no fabricated success. Reopening reflects external changes.
- Keep ordinary file-based suggestions, session isolation, existing stored
  records and per-session tool context behavior.

### Verification layers and explicit gaps

Run targeted agent-store, husk-host and Tauri tests, including linked_workspaces
and scope_grant, hook and composer Vitest tests, frontend typecheck and a browser
smoke of the open menu with mocked IPC. Run formatting and documentation
checks. Report any unverified native behavior.

## Risks

Storage errors can prevent restoration; propagate the failure and recompute
from the stored state. Keep invalid metadata out of runtime access lists and
avoid granting a parent when the selected folder disappears.

## Checklist

- [x] Reproduce and fix exact selection, effective access and partial writes.
- [x] Reproduce and fix stale results, unavailable rows and failed mutations.
- [x] Verify the menu and host together, update current contracts and record results.

## Result

Explicit folder picks keep the selected directory. The host reports the
effective access and contributing scopes once per path. Unavailable paths
remain removable without granting access. Edits coordinate both files and
publish the stored state to live sessions. The menu keeps confirmed rows
through failures and discards responses from superseded operations.

The combined checks passed 35 targeted Rust tests, 163 frontend tests
(including five menu regressions) and TypeScript checking. Chromium with the
real App and simulated IPC covered both scopes, unavailable paths, delayed
reads, failed edits and removals, reopening, keyboard focus and a narrow
dark window. Native desktop interaction was not exercised.
