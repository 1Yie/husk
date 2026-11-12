# Code Mode Execution Strategy

Accepted: 2026-11-12

## Problem

Husk needs deterministic JavaScript orchestration of authorized tools, with fewer model round trips and smaller model-facing results. The current registry dispatch is not a complete policy gateway: the ReAct engine coordinates authorization, approval, cancellation, staged effects, plugins, events, and history.

The requested security guarantees also exceed the inspected sandbox implementations. Built-in backends have no snapshot implementation; Windows Job has no filesystem/network isolation; remote MCP effects cannot be rolled back by a local filesystem snapshot. Existing explicit tool grants can suppress ordinary approval prompts.

Evidence is recorded in the `code-mode` research topic, specifically `2026-11-12-execution-and-security` and `2026-11-12-javascript-runtime`. Neither report represents successful runtime testing.

## Proposal

Introduce a vendor-neutral execution strategy with a kernel-owned invocation gateway and a separately contained JavaScript worker. The owner selected full implementation of the security foundations described below and accepted dependency evaluation through executable prototypes.

### Ownership and Dependencies

| Component | Proposed owner | Responsibility |
| --- | --- | --- |
| Shared invocation gateway and strategy contracts | korei `agent-kernel` / `agent-tool` | Current tool view, validation, policy, approval, cancellation, invocation lifecycle |
| Code execution and invocation events | korei `agent-ipc` | Extend existing event transport with correlation, progress, completion, and failure |
| Restricted runtime and worker protocol | New `agent-code-mode` package in korei-ext | rquickjs VM, bounded JSON IPC, worker lifetime and runtime limits |
| OS launch and effect isolation | korei-ext `agent-sandbox` and capabilities | Existing backend reuse, capability negotiation, required isolation and CoW enforcement |
| Registration, settings, result/audit persistence | Husk `husk-host` and `agent-store` | Product wiring, bounded retained results, session ownership and audit retrieval |
| Desktop worker packaging | Husk Tauri application | Ship the worker without enabling Node.js globals |

No independent tool database or permission store is introduced. The new dependencies proposed for evaluation are `rquickjs` and a maintained JSON Schema validator such as `jsonschema`; remote schema resolution is disabled. Exact feature selection is a prototype result.

Local development must resolve all shared korei packages to one source. A temporary local dependency override may be used for verification; delivery uses the publication and revision-pinning policy below.

On 2026-11-12 the owner authorized adopting the existing sandbox changes as a separately verified foundation and publishing accepted korei/korei-ext commits to `origin` branches named `task/code-mode-*`. This grant excludes pushing `main`, opening PRs, and merging. Husk pins published immutable revisions instead of committing machine-local dependency paths.

### Kernel Gateway

Both ReAct and Code Mode enter one complete invocation path. Inputs include the immutable invocation identity, execution origin, current agent/session scope, capability name, arguments, cancellation, and tracing context.

The gateway:

1. Resolves against the current active registry and allowed plugin exports.
2. Validates bounded JSON arguments against the selected schema.
3. Applies existing hooks and revalidates/reviews the final arguments.
4. Evaluates mode, task policy, capability permissions, risk, and sandbox requirements.
5. Serializes approval management where needed without blocking unrelated safe calls.
6. Prepares and executes through existing capability implementations.
7. Commits staged effects only with valid authorization and a live execution context.
8. Emits correlated terminal events and records the outcome, including refusal and cancellation.

External authorization is never inferred from a successful VM execution or from a worker-supplied tool descriptor.

### Worker and JavaScript API

The proposed discovery surface is:

```javascript
const page = await tools.list({ cursor: null });
const description = await tools.describe("registered_tool_name");
const result = await tools.call(description.name, { /* schema-defined arguments */ });
return result;
```

Names come from the existing registry/plugin exports. Discovery lists compact metadata; `describe` loads the schema on demand. No namespace proxy is required for the first implementation.

The worker receives source and bounded execution configuration. It exposes only bridge functions, bounded `console.log`/`console.error`, and language intrinsics. No filesystem, network, environment, arbitrary module loading, or internal Rust objects are exposed.

Each execution gets a fresh VM and worker lifetime. The kernel enforces limits independently of JavaScript: source bytes, deadline, memory configuration, total calls, outstanding requests, concurrent dispatches, IPC frame size, console bytes, and result bytes. Excess work gets a structured limit error. Timeouts include time spent waiting for approval unless a later approved policy explicitly says otherwise.

The parent invalidates the execution before terminating the worker. Late replies cannot trigger more calls. Pending tool operations receive the existing cancellation signal; staged writes are discarded according to their supported transaction contract. Already committed external effects remain explicit in the audit.

The controller uses a process endpoint consisting of asynchronous stdio, process identity, termination, and wait operations. Unix can supply a Tokio child; Windows supplies an owned native AppContainer/Job child through an adapter. This keeps the stable Rust toolchain and avoids an additional privileged launcher. Tokio 1.53.3's custom spawn path requires `tokio_unstable`, so a concrete Tokio child is not the portable boundary.

On 2026-11-12 the owner approved a hard JavaScript VM memory limit plus RSS monitoring and termination on macOS. RSS enforcement is reported as software monitoring, with possible transient overshoot; it is not reported as an OS hard quota. Linux and Windows report their actual native enforcement mechanism. A caller that explicitly requires an OS hard limit receives an unsupported-capability error where that guarantee is unavailable. File, network, and tool-permission boundaries remain strict.

### Internal Protocol and Lifecycle

Exact Rust names remain an implementation detail, but the contract carries:

- Request: source plus kernel-clamped limits.
- Execution context: execution/agent/session IDs, workspace scope, authorized tool view, cancellation, deadline, and trace identity.
- Worker requests: discovery, description, invocation; every message has a bounded sequence/correlation ID.
- Response: return value, bounded stdout/stderr, outcome/error, duration, call summaries, and retained-result references.
- Events: start, call queued/started, approval wait, progress, call result, and exactly one execution terminal outcome.

The internal execution strategy is independent of the model transport. A model-visible control tool can carry its request over existing provider protocols, but the actual runtime, policy gateway, and audit lifecycle live outside the ordinary tool closure.

OpenAI Responses and Anthropic adapters continue to map neutral tool calls and results. Intermediate raw results stay out of conversation history unless the program returns them.

### Results and Audit

Store complete bounded invocation metadata separately from the compact model-facing aggregate. Correlate execution, call, parent call, agent, session, and trace identities.

Large results use retained, access-controlled artifacts with byte counts, explicit truncation metadata, bounded retention, and paginated reading. Truncation cannot silently change data into an apparently complete result. Audit failures must not silently permit unaudited side effects; the implementation must define the durable pre-dispatch and terminal-record behavior.

The precise artifact layout, quotas, retention, and crash-recovery semantics are a design gate before changing the store.

### Security-Foundation Decision

The owner selected option 1:

1. **Full requested scope:** include the missing security foundations in this effort. Implement enforceable local CoW and the required platform isolation, define mandatory Critical approval semantics in the shared path, and explicitly classify remote/MCP effect boundaries. This requires further bounded design/prototypes before enabling mutating capabilities.
2. **Staged scope:** deliver the Code Mode architecture and only capabilities whose required isolation can already be enforced. Refuse unsupported CoW/platform/effect combinations. Real CoW, Windows isolation, and unsupported remote effects remain explicit later work; this is a partial delivery against the original request.

The first option preserves the original complete-delivery target. Neither option permits silently falling back to an unsandboxed worker, bypassing approval, or describing staged file writes as universal CoW.

### Portable Snapshot Semantics

On 2026-11-12 the owner selected native CoW where available, with a private full-copy snapshot on filesystems without native CoW. Native cloning and full copying are reported distinctly. Both modes keep execution writes out of the original workspace and publish changes through the same conflict-aware, audited commit path.

This choice avoids introducing a privileged storage helper. Windows native block cloning requires the source and destination to be on the same ReFS volume; attaching a virtual disk requires `SE_MANAGE_VOLUME_PRIVILEGE`. See Microsoft's [block cloning documentation](https://learn.microsoft.com/en-us/windows-server/storage/refs/block-cloning) and [AttachVirtualDisk contract](https://learn.microsoft.com/en-us/windows/win32/api/virtdisk/nf-virtdisk-attachvirtualdisk), read on 2026-11-12.

The native macOS `clonefile` mechanism was exercised with a 1 MiB binary fixture: writes to the original and clone remained isolated. This probe does not establish workspace transaction, conflict handling, or platform-wide runtime acceptance.

## Alternatives

- **An `execute_code` tool calling Registry directly:** omits engine-owned policy, approval, lifecycle, and plugin behavior.
- **A second Code Mode registry/gateway:** duplicates tool availability and creates divergent permission semantics.
- **In-process QuickJS alone:** has fewer packaging costs, but cannot contain native engine crashes or process-wide aborts.
- **Boa:** attractive for pure-Rust builds; the investigated default loader and unproven hard heap limit require additional containment.
- **deno_core:** supplies a richer async host, but default core ops, host globals, native artifacts, and minimization cost exceed this environment's needs.
- **Serializing every tool call:** simplifies approval and state access but fails the requested independent-call concurrency.
- **Trusting declared read-only metadata alone:** cannot enforce filesystem, network, or remote-service boundaries.

## Acceptance Criteria

- Every inner call resolves through the current authorized registry/plugin view and shared kernel gateway.
- JSON schema, current task policy, Critical approval policy, Sandbox, and required CoW are checked before effects.
- Sequential, parallel, paginated, branching, aggregated, and partially failing programs execute with bounded resources.
- Cancellation terminates the worker and propagates to pending tool work; no late call or staged commit escapes cancellation.
- Existing ReAct and subagent tests retain their supported behavior, except explicitly approved permission changes.
- Existing streaming carries execution progress and nested-call events; audit records persist without dumping raw intermediates into model history.
- Large outputs report their limits and remain readable through scoped bounded retrieval.
- Unit, integration, adversarial security, and target build checks run with their actual outcomes recorded.
- Equal-task benchmarks report tool calls, model requests, token measurements where available, runtime overhead, latency, RSS, and concurrency without assuming improvement.
- Current module documentation, API examples, developer instructions, and the proposal lifecycle are completed with the implementation.

## Risks

- Missing CoW and platform isolation materially expand the work needed for full delivery.
- Hooks, approval slots, mutable turn state, and staged commits constrain safe parallel dispatch.
- MCP servers may perform irreversible remote effects; local snapshots cannot supply remote transactions.
- A VM memory limit excludes parent allocations and IPC buffers; both sides need independent bounds.
- Worker packaging and native builds require platform-specific checks.
- The available host can cross-compile some code but cannot establish Windows/Linux runtime isolation by compilation alone.
- Existing uncommitted security changes require careful integration and a separately authorized delivery path.

## Checklist

- [x] Owner accepts architecture, dependency evaluation, and security-foundation scope.
- [ ] Runtime prototype passes async, interruption, memory, and host-surface checks.
- [ ] Shared gateway preserves the complete ReAct/child-agent execution contract.
- [ ] Security foundations selected above are implemented and adversarially checked.
- [ ] Agent strategy, protocol mapping, cancellation, streaming, and durable audit are integrated.
- [ ] Performance, cross-platform checks, examples, and current documentation are complete.
