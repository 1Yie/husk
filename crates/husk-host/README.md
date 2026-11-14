# husk-host

Husk session assembly, persistence, plugin adapters and delegation.

## Context-aware kernel callbacks

[`SessionActor`](src/session.rs) retains the same `Arc<ToolCtx>` passed to its
engine and supplies it to `HookChain::observe`. Tool/state hook implementations
accept the executing context. Ordinary sessions retain their existing command
hook behavior.

[`CommandAgentHook`](src/plugins.rs) refuses a matching scoped tool hook while
its execution-specific sandbox/profile binding is unavailable. A matching scoped
state hook reports that missing binding and skips the command. This is a safety
gate; scoped command-hook execution and session-mirror suppression require the
host's execution-service integration. Input and response hooks remain session
lifecycle callbacks.

The installed `ScopeGrant` returns an owned boxed future. Its caller awaits
`ToolCtx::grant_scope(...)`; unsupported actions and link-hub errors remain
errors. The link hub retains grant validation, persistence and live linked-root
refresh; sandbox capability checks remain in tool dispatch.
The callback owns its captured handles and strings and holds no synchronous
mutex guard across an await.

The session installs the [coding policy factory](../agent-coding/README.md#turn-policy)
without a captured workspace root. Scoped delegation requires the kernel's
trusted scoped-child service factory; this package's ordinary session setup
does not supply execution-specific backends.

## Session execution views

[`SessionExecutionView`](src/execution_view.rs) owns a private snapshot of a
workspace and its prepared linked roots. Bound contexts retain their logical
workspace path and shared Host services; workspace file capabilities operate
on the private view. The storage root must exist and satisfy the sandbox's
private-directory requirements.

Every bound context and open file retains a lease. Sealing waits for all leases
to be released. `try_seal` distinguishes pending leases from validation errors.
`publication_blockers` reports the current view's persistent shell services,
background jobs and Serena server with explicit stop operations. Inspection
does not stop healthy services or start Serena; all remaining invocation and
file leases must still be released before sealing.

Views retained after an invocation failure require explicit user authorization
to publish. Later private edits keep that requirement in place. The Host passes
the publication approval source explicitly; user approval still requires current
write access and conflict checks. Failed publication retains the decision state.

After review, publication checks current write authorization
for the entire diff and rechecks it at publication cancellation checkpoints.
Concurrent original-workspace edits remain conflicts in the publication report.
Callers retain the report's recovery material whenever publication is partial.

The view is exercised by the [execution-view tests](tests/execution_view.rs).
On macOS, these include three real isolated services, blocker inspection,
explicit stops, confirmed cleanup and publication into the original workspace.
Production session assembly uses ordinary contexts and its existing process
backends.

## Verification

From the workspace root:

```sh
CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 nice -n 10 cargo test --locked -p husk-host
```

The suite includes scope grants, plugin hooks, delegation, approvals and
cancellation.
