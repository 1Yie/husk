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

## Verification

From the workspace root:

```sh
CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 nice -n 10 cargo test --locked -p husk-host
```

The suite includes scope grants, plugin hooks, delegation, approvals and
cancellation.
