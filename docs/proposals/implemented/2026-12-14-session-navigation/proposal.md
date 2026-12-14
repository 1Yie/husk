# Keep desktop navigation and message delivery on the same session

Accepted: 2026-12-14

## Problem

Opening B:70 from A:2 changes the foreground id before the workspace switch
succeeds. If the switch fails, the composer points at A:70 but the host still
accepts prompts for A:2. Overlapping clicks can also finish in reverse order.
The current command envelope supplies no expected recipient.

## Proposal

- Keep the selected project and conversation together as (canonical root, id).
  In App and the session hook, order overlapping navigation operations, suppress
  superseded results and loading callbacks, and make the last selection win.
  Keep navigation state local to the current App, including the in-flight
  operation. Preserve background streams and the existing paged sidebar.
- Open a named conversation in its intended workspace, not whichever project
  happens to be current later. Retain the confirmed selection on early failure.
  If the host changed selection before a later failure, reconcile to its actual
  selection or block submission until identity is known. Surface the failure.
- Pass the expected root and session id with desktop prompt, steering and queue
  submissions. Check the pair against the selected actor under the existing
  manager lock before dispatch. Reject missing, stale or mismatched targets;
  preserve unsent input on failure. Keep unrelated command shapes unchanged.
- Limit changes to Tauri, the session manager if needed, tests and current
  contracts. No external kernel protocol, new persisted navigation state,
  dependency, or redesign.

## Alternatives

Discarding old React responses alone cannot undo a completed host switch.
Disabling the sidebar throughout loading would discard intentional later clicks.
Relying only on the active actor at send time cannot detect a stale composer.

## Acceptance criteria

### Observable main path

Opening a conversation from a different project, including one with the same
numeric id, selects the requested pair. Its stream, composer, linked roots
and submitted prompts agree. Only the final destination is actionable.

### Boundary, failure, and compatibility matrix

- Cover rejected switches, rapid A → B → A, and delayed reads or history loads.
  A failed activation must never combine one project's root with another's id.
- A command submitted for a different root or id never reaches the active actor
  or its queue. A rejected submission leaves the draft recoverable.
- Preserve the startup, empty workspace, new session, archive navigation and
  background view behavior exercised by existing tests.

### Verification layers and explicit gaps

Run the App lifecycle, IPC transport and affected composer Vitest tests, the
affected Tauri Rust tests, frontend typecheck and a browser smoke with controlled
IPC delays and failures. Report where Tauri is simulated rather than native.

## Risks

A delayed successful callback can reselect an old project even after a newer
click. Check ownership through async completion, including workspace metadata,
and check the actual recipient again at dispatch.

## Checklist

- [x] Reproduce failed and overlapping cross-project opens and stale delivery.
- [x] Bind navigation and message delivery to the same session; verify affected tests.
- [x] Update desktop contracts and record verification.

## Result

Desktop navigation serializes host selection and publishes the confirmed
(root, id) together. Desktop submissions carry their recipient and the
manager checks it before dispatch. The focused frontend suite passed 145
tests and the Rust recipient test passed. A Chromium run with the real App
and simulated IPC verified a rejected switch, overlapping clicks, and the
target of a submitted message. Native desktop interaction was not exercised.
