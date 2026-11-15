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

`SessionActor::install_code_mode` installs this handler without changing the
default strategy. `SessionManager::configure_code_mode_runtime` supplies trusted
configuration for newly created actors. `spawn_with_code_mode_runtime` installs
that configuration before the first actor is resumed or created.
`execution_strategy` uses `react` or `code_mode`; session metadata overrides the global default, and old data uses
ReAct. Matching command hooks keep their scoped fail-closed behavior.

Tauri's `code_mode_state`, `execution_strategy_set` and `code_mode_resolve`
address an idle actor by root/session and await its actual result. Publication
decisions also match the view identity and revision. Host-only command messages
have no deserializable `UiCommand` representation. `code_mode.publication`
and `execution_strategy.changed` carry Host state independently of program
`code_mode.finished`.

The Tauri [native build entry points](../app-tauri/package.json) prepare the
worker with [the sidecar build script](../app-tauri/prepare-code-mode-worker.mjs).
The [bundle configuration](../app-tauri/tauri.conf.json) ships it as an external
binary; [application startup](../app-tauri/backend/kernel.rs) locates it beside
the app executable and supplies explicit runtime grants and private storage.
Worker launches clear the inherited environment. Linux startup reports the
missing trusted launcher and delegated cgroup and leaves Code Mode unavailable.

The persistent view control/CAS and immutable-manifest store APIs are prepared,
including a pre-tombstone deletion guard and lossless native-path encoding.
Snapshot retain/checkpoint/reopen and restart exit-proof integration remain
pending dependencies. An unresolved view is retained by container and root identity when its handler
is dropped, and the next handler reopens that directory when the identity still
matches. A mismatch is recorded as recovery required and is not deleted.
Before the isolated worker starts, its execution is recorded. After it exits, a
read-only process-table query must show that the recorded identity is gone.
Anything unprovable, including another platform or a changed boot session, stays
a recovery record and is not signalled. Orphaned directories are not deleted
automatically.
Its manifest still requires snapshot identity, integrity and snapshot-budget
integration.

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
