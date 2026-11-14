# Code Mode Session Execution View

Accepted: 2026-11-13

## Problem

The [Code Mode execution strategy](../2026-11-12-code-mode/proposal.md) requires
workspace operations to use the prepared execution view. Background jobs,
persistent bash services, and Serena services retain real processes across
tool calls.

`agent_sandbox::WorkspaceSnapshot::seal` requires all execution leases to be
released. A service that keeps its execution lease therefore also keeps the
snapshot open. Ending every service at the end of a JavaScript execution
would change the supported cross-call behavior.

## Proposal

Give the session ownership of a shared execution view. Subsequent workspace
tool calls use that view while its associated services remain active.
Process owners retain the leases protecting their actual children until
process cleanup and waiting have completed.

A JavaScript invocation can return its result while workspace publication
remains pending. After the last associated service stops and capability
users have quiesced, the Host can seal the snapshot and enter the existing
publication and review flow. The original workspace receives the changes
at that boundary.

The owner accepted the additional session-level shared state and the
resulting delay in original-workspace updates. Background job control,
persistent shell interaction, and Serena's stdio protocol remain supported.
Host logs, screenshots, and attachment storage retain their Host ownership.

For newly authorized roots, safe disjoint additions may enter the existing
snapshot online. Before admission, the Host compares the new sources and
their aliases with every running service's effective OS grants.

The owner selected explicit service stopping for conflicts and view
regrouping: the Host reports the blocking services and their stop operations,
keeps them running, and continues after the user stops them and retries.
It does not stop services automatically to accommodate a root addition.
Cancellation and permission revocation retain their own lifecycle requirements.

## Implementation Boundaries

### Publication Decisions Accepted on 2026-11-14

The owner selected the existing per-tool approval boundary for successful
execution. Once all leases are released and current authorization and conflict
checks pass, publication does not require an additional whole-diff confirmation.

JavaScript errors, timeouts and user cancellation retain private changes for
an explicit user decision to publish or discard. Session-level services keep
their established lifecycle. A later successful invocation does not implicitly
authorize publication of changes that are awaiting that decision.

The owner also selected `serena_status` and `serena_stop` within the existing
`serena` meta-tool as the explicit server-control surface. Stop confirms process
and stdio cleanup before reporting completion.

### Integration Requirements

- Reuse the existing session registries and isolated process owners.
- Bind cached services to their execution view and authorization context.
- Preserve live workspace and linked-root authorization checks.
- Preserve the distinction between turn cancellation and session-level
  background cancellation.
- Keep publication subject to the existing policy and review requirements.
- Keep process handles and leases owned through actual cleanup completion.
- Retain each service's effective OS grant description alongside its real owner.
- Keep older leases restricted to their minted root range after online additions.

## Acceptance criteria

- Workspace calls in the same active session use the shared view, and
  independent sessions retain isolated execution state.
- Short commands, background jobs, persistent bash, Office, and Serena
  use the actual isolated process owner for workspace access.
- Background status and kill, persistent service interaction, and
  Serena stdio remain usable across calls.
- An active associated service keeps publication pending; stopping the
  last service permits sealing only after process and capability cleanup.
- Turn cancellation, session teardown, permission changes, and linked
  roots have regression coverage for ownership and authorization.
- Host state and model-facing results distinguish invocation completion
  from pending workspace publication.
- Safe root additions preserve running services and existing private edits.
  Conflicts report concrete blocking services; explicit stops and completed
  cleanup allow admission or view regrouping without losing prior changes.

## Risks

Long-lived services delay original-workspace updates and retain their
private execution resources. Shutdown and permission changes need a
reliable path to the real process owners; a stranded owner keeps
publication blocked. View identity must also keep a cached service from
being reused by a different execution view.

## Alternatives

### Bound Services to One JavaScript Invocation

This preserves a per-invocation publication boundary but ends cross-call
services. The owner selected the shared session view instead.

### Run Long-Lived Services Against the Original Workspace

This retains ambient process writes outside the prepared execution view
and conflicts with the accepted workspace isolation boundary.

### Publish Each Invocation While Keeping Its Services

This requires a safe handoff between a live process's view and subsequent
publication epochs. No such handoff contract was established for this
implementation; the accepted design retains one session-owned view until
the associated services stop.
