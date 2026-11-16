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
without a captured workspace root. The installed scoped-child service factory
reads the current invocation's trusted private-view marker and builds an
independent Code Mode handler. Ordinary unscoped delegation uses ReAct.

## Session execution views

[`SessionExecutionView`](src/execution_view.rs) owns a private snapshot of a
workspace and its prepared linked roots. A later pure addition is admitted
through the sandbox's checked root batch before the next owned execution.
Rejection leaves the existing snapshot and its leases unchanged. Revocation
still takes effect through the shared grant list. Bound contexts retain their
logical workspace path and shared Host services; workspace file capabilities
operate on the private view. The storage root must exist and satisfy the
sandbox's private-directory requirements.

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
Production sessions default to ReAct. The optional runtime installation and
publication control are described below.

## Code Mode runtime

[`HostCodeModeHandler`](src/code_mode.rs) launches `husk-code-mode-worker` through
`WorkerScope`, `spawn_isolated` and `ManagedChild`. Its trusted configuration
supplies the executable, runtime grants, private storage and resource limits.
It requires an actual durable session database. Linux additionally requires an
explicit trusted launcher and delegated cgroup parent.

Filesystem and process work inside a program uses the native `fs.readDir`,
`fs.readText`, `fs.writeText` and `process.run` APIs. Those calls share the
prepared private view, admission queue, budget, cancellation and execution
audit. `tools.list`, `tools.describe` and `tools.call` remain for external
services, interaction and specialized capabilities that have no native
equivalent. Basic file and process tools are not offered there. `bash` is
available only with `persistent` set, because a managed shell outlives one
call. `service` and `bg_run` stay available.

The handler borrows the Engine's scoped invocation gateway. Admitted calls are
polled independently of guest waiters and drained before terminal audit.
Durable audit barriers precede effects; raw program inputs and capability outputs
stay in bounded execution artifacts rather than outer history. Successful
programs publish only after actual leases release and permission/conflict checks
pass. Failure retains the user-decision requirement across later invocations.

Delegated Code Mode children borrow the parent's prepared workspace lease and
share its user-decision flag. Each child has its own worker, handler and execution
audit identity. Its gateway retains the kernel's child scope, permissions and
policy; child cleanup drains its admitted calls without closing the parent scope.
The parent alone seals and publishes the view. Child failure, timeout or
cancellation retains the decision flag even when the parent program succeeds.
The marker weakly references the lease; the factory retains no program context.
Each child's tool begin, pre-effect and finish records belong to that child's
execution audit. Cancellation stops admission, drains admitted calls and awaits
worker cleanup before terminal audit. Unconfirmed cleanup remains pending.

`SessionActor::install_code_mode` installs this handler without choosing a
strategy by itself. A programming session (anything other than `office`) uses
Code Mode once that runtime is installed, including when its agent mode
changes; an office session stays on ReAct. A missing runtime leaves the
session on ReAct instead of failing startup. `execution_strategy` still
records `react` or `code_mode`. Matching command hooks keep their scoped
fail-closed behavior.

Tauri's `code_mode_state`, `execution_strategy_set` and `code_mode_resolve`
address an idle actor by root/session and await its actual result. Publication
decisions also match the view identity and revision. Host-only command messages
have no deserializable `UiCommand` representation. `code_mode.publication`
and `execution_strategy.changed` carry Host state independently of program
`code_mode.finished`.
Resolve results include the full publication report in `resolution`; status
exposes the durable `publication_report` and control phase. Applied paths,
conflicts, cancellation and native recovery locations remain available after
handler restart. Recovery-required publication keeps its effects and recovery
material until host reconciliation.

`cargo tauri dev` compiles `husk-code-mode-worker` beside `husk`. Startup
copies that file under the app data directory before installing the runtime,
so a dev build inside an open workspace is not used as the isolated
executable. Linux still has no trusted launcher or delegated cgroup, so Code
Mode stays unavailable there.

The session view control and immutable manifests live in
[`agent-store`](../agent-store/README.md#session-execution-views). Dropping an
unresolved handler retains the private directory by container and root identity.
The next handler reopens that directory when every identity still matches. A
mismatch is recovery required and is not deleted. Before an isolated worker
starts, its execution is recorded. After it exits, a read-only process-table
query must show that the recorded identity is gone. An unprovable result,
including another platform or a changed boot session, stays a recovery record
and is not signalled. Orphaned directories are not deleted automatically.
Retained manifests include the original file identities and permissions.
Manifests without that inventory require recovery. User publish/discard actions
use the store's user-decision authority and close the durable control before a
new view can take ownership. A sealed conflict or permission refusal permits a
new user decision; an interrupted publication remains recovery required.

The [runtime tests](tests/code_mode_runtime.rs) exercise real macOS isolation,
Engine gateway dispatch, successful publication, failure retention, real human
refusal and cancellation audit, exact actor controls and explicit service stops.
The same suite can exercise a prepared app sidecar:

```sh
node crates/app-tauri/prepare-code-mode-worker.mjs
HUSK_TEST_CODE_MODE_WORKER=/absolute/path/to/husk-code-mode-worker \
  CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=2 nice -n 10 \
  cargo test --locked -p husk-host --test code_mode_runtime
```

## Verification

From the workspace root:

```sh
CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 nice -n 10 cargo test --locked -p husk-host
```

The suite includes scope grants, plugin hooks, delegation, approvals and
cancellation.
