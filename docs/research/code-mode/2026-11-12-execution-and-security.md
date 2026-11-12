# Code Mode: Execution and Security Investigation

Investigation date: 2026-11-12.

This report records source inspection, not successful runtime or cross-platform security tests. Runtime selection and executable prototypes are separate acceptance gates.

## Sources and Baseline

The source repositories were inspected locally. Their committed revisions match the Git dependencies in Husk's `Cargo.lock`:

- Husk: `2e98dd5c25eee7747ab1a9c4ae17b0d640da179d`.
- [korei](https://github.com/1Yie/korei/tree/c6f986d1043d2767d8bce14e28aa915fe896167c): `c6f986d1043d2767d8bce14e28aa915fe896167c`.
- [korei-ext](https://github.com/1Yie/korei-ext/tree/c4f2df6ac6d1f2e2c7d6748918662593d747430a): `c4f2df6ac6d1f2e2c7d6748918662593d747430a`.

`git status`, `git rev-parse HEAD`, the dependency manifests, and the lockfile established the baseline. Husk had seven pre-existing modified files; korei was clean; korei-ext had ten pre-existing modified files. Changes in the latter included sandbox capability validation and MCP process wrapping. Those changes were inspected separately and are not represented here as committed dependency behavior.

The investigation used source searches and targeted reads. Serena initialization was unavailable in the exposed tool set. No code was changed and no tests were run for this report.

## Actual Tool Execution Chain

The principal path is `agent-kernel::Engine`, in korei's `crates/agent-kernel/src/engine.rs`:

1. Resolve the current mode's registry and permitted plugin exports into the model request.
2. Assemble streamed tool-call fragments and record the assistant calls.
3. Emit queued and started events; parse JSON arguments.
4. Build a tool-specific review and invoke pre-execution hooks.
5. Prepare staged tools where applicable, evaluate permission rules, and request approval when required.
6. Handle approval refusal, timeout, cancellation, and permission rechecks.
7. Invoke `TurnPolicy::before_dispatch`.
8. Dispatch to the active registry or permitted plugin router, with cancellation handling.
9. Commit approved staged effects, apply output hooks, emit completion, and append the tool result to conversation history.

Relevant source regions at the recorded revision are `Engine` lines 1303–1913 and approval waiting at line 2283. The ordering matters: the current review is constructed before a hook may rewrite arguments. A shared invocation path must ensure that authorization and execution refer to the same final arguments.

`ToolRegistry::dispatch` at `crates/agent-kernel/src/tools/registry.rs:155` calls the registered execution closure. It does not perform the complete sequence above. Calling it directly from JavaScript would omit policy orchestration.

## Reusable Contracts

| Concern | Existing contract | Integration consequence |
| --- | --- | --- |
| Tool registration | `ToolRegistry`, `ToolSpec` | Discover from the active registry rather than creating a Code Mode tool database. |
| Current availability | `ModeEntry`, `Engine::active_registry`, `allow_plugins` | Discovery and dispatch must use the same current mode and permission scope. |
| Tool risk and effects | `Review`, `CallRisk`, tool class, `readonly`, `network`, `staged` | Reuse these contracts; the inspected flow does not expose the proposed universal `Intent` abstraction. |
| Product policy | `TurnPolicy::before_dispatch` | Preserve the hook in every invocation strategy. |
| External tools | `PluginRouter::exported_tools`, `dispatch_tool_call` | Registry-only discovery would omit MCP and other plugin exports. |
| Tool errors and results | `ToolError`, `ToolResult` | Preserve errors, staged effects, images, and cancellation behavior through the bridge. |
| Child agents | `PermissionGate::child_of`, restricted child registries and inherited services | Code Mode must operate within the child's narrower permissions and cancellation context. |
| Model protocol | `agent-llm`'s `rig_bridge::tool_defs` and history conversion | Provider adapters already translate neutral tool definitions and results; the kernel need not depend on provider-specific programmatic calling APIs. |
| UI transport | `agent-ipc::UiEvent` | Extend the existing event contract rather than adding a separate streaming transport. |

`ToolRegistry::request_schema` supplies schemas to the model. The inspected registry dispatch has no universal JSON Schema validation. Individual tools may validate through serde. Code Mode therefore needs an explicit, bounded schema-validation step, including plugin calls and any arguments rewritten by hooks.

The existing `batch_execute` is restricted to observation tools and directly invokes their closures. It does not provide the per-invocation permission gateway or plugin coverage required for Code Mode.

## Approval and CoW Findings

### Approval classifications differ

Shell review uses `CallRisk::RequiresApproval`; shell execution separately derives `RiskLevel::Critical` through command audit. These are separate classifications. In `PermissionGate::decide` at `crates/agent-kernel/src/permissions.rs:334`, an explicit tool allow rule can skip the ordinary `RequiresApproval` prompt.

A guarantee that every Critical operation receives explicit approval requires an agreed change to the existing permission semantics, with tests for allow rules, unattended agents, and child agents. Moving existing code into a bridge alone does not establish this guarantee.

The existing approval wait uses request IDs, rejects stale answers, responds to cancellation and timeout, and rechecks permissions before dispatch. Concurrent JS requests must not overwrite the shared approval receiver or slot. Parallel execution and serialized approval management need separate scheduling rules.

### Snapshot requirements are not snapshot implementation

The sandbox plan maps High risk to `SnapshotMode::Cow` and Critical risk to `SnapshotMode::Required`. The inspected built-in backends do not implement snapshots.

The pre-existing korei-ext working-tree changes add `SandboxCapabilities` and `validate_config`. They reject Cow/Required when the backend lacks snapshots. This is a useful refusal boundary, but it does not supply a writable snapshot, rollback, or commit mechanism.

Ordinary filesystem tools, shell commands, long-lived stdio MCP servers, remote HTTP MCP calls, and delegated agents have different effect boundaries. A process wrapper cannot provide transactional rollback of an arbitrary remote service. A complete design must state which effects are isolated and which calls must be refused because the required guarantee cannot be enforced.

### Platform capabilities differ

| Backend | Inspected boundary | Material limitation |
| --- | --- | --- |
| macOS Seatbelt | Filesystem rules, network policy, sanitized environment, timeout and process-group termination | No verified per-process memory or CPU quota in the inspected execution path; no snapshot implementation. |
| Linux bwrap | Read-only root, writable allowed paths, PID/network namespaces, virtual-memory and process limits | No snapshot implementation; CPU time and cancellation cleanup still need executable tests. |
| Linux Landlock | Filesystem allowlists and seccomp restrictions | Network denial is not implemented by this backend. |
| Windows Job | Process/resource control | Filesystem and network isolation are explicitly absent. |
| `none` | Environment preparation and process lifecycle | Host filesystem and network isolation are absent. |

Sources: korei-ext's `agent-sandbox` modules `traits`, `mac_sandbox_exec`, `linux_bwrap`, `linux_landlock`, `windows_job`, `none`, and `plan`.

The working-tree `wrap_spawn_sandboxed` rejects a backend without both filesystem and network isolation. That specific check does not establish the same refusal policy for every ordinary `run_command`.

## Context and Audit

Husk's `crates/agent-llm/src/rig_bridge.rs:2357` normalizes neutral tool schemas; its history conversion preserves provider-specific constraints outside the kernel.

`crates/husk-host/src/checkpoint.rs` treats nested calls differently from top-level model calls. The existing history path cannot be assumed to persist every nested call as an audit record. Code Mode needs correlated execution and invocation records whose persistence does not force raw intermediate tool output into model history.

`crates/agent-store/src/files.rs` derives visible tool rows from conversation messages. A compact aggregate result and a complete audit trace answer different questions and need explicit contracts.

## Proposed Integration Gates

These are implementation recommendations pending owner review, not claims of shipped behavior.

1. Define a shared kernel-owned invocation gateway. ReAct and Code Mode use the same validation, policy, approval, staged-effect, cancellation, plugin, and event sequence.
2. Select and prototype a JavaScript engine with explicit memory, stack, interrupt, and host-object restrictions. Separately decide the process and OS isolation boundary.
3. Define which capabilities satisfy the required security envelope. Resolve mandatory Critical approval and CoW enforcement before enabling mutating Code Mode calls.
4. Add a strategy entry point and neutral request/result contracts. Discover tools and schemas on demand from the existing active tool view.
5. Add bounded concurrency, call counts, result storage, cancellation, audit correlation, and explicit truncation with further-reading support.
6. Verify existing ReAct and child-agent behavior before enabling the strategy in Husk.

## Verification Targets

Existing kernel tests worth extending include `tool_queue`, `cancel_running_tool`, `delegate_approval`, and `approval_timeout`; plugin routing coverage exists in `agent-plugin::manager` tests.

New verification must exercise sequential and parallel calls, pagination, partial failure, unavailable tools, invalid arguments, forced approval despite allow rules, refusal without enforceable CoW, approval cancellation, runtime exhaustion, output limits, and persistent nested audit records.

Performance comparison must use the same tools and data, distinguish measured runtime overhead from simulated model latency, and report actual model/token measurements only when a real provider run supplies them.
