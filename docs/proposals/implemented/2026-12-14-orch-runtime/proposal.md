# Run five configurable Orch roles in one execution session

Accepted: 2026-12-14

## Problem

Husk already runs multiple samples inside one user turn. The desktop editor stores a primary strategy, candidate flags and phase hints on individual models. `husk-host::orch::Session::configure` only admits compatible models on the primary deployment. `Router::select` infers a phase from words and recent calls, estimates one sample and returns model parameters. `SessionManager::set_orch` switches the session to the primary. These choices tie role, provider, history budget and user preference together.

The local Korei `Engine::run_rounds` currently compacts and sanitizes the live history, selects the tool protocol and then asks `RoundRouter` to select a model. At this point a small window or text-only request can already have discarded evidence. `Sampler::primary_only` retains the original provider. A model picker alone cannot change these contracts. Independent `SubagentSpawner` runs create another engine, history and lifecycle.

## Proposal

### One task and one loop

Keep one `SessionActor`, `Engine`, history, tool context, permission gate, cancellation path, checkpoint and workspace for the task. The host owns functional decisions. Korei owns generic sample boundaries, provider invocation, tool groups and cancellation. Keep product role names and routing policy in Husk. Extend the local Korei crates referenced by the workspace, preserving the existing unconfigured engine path.

1. At task start snapshot the validated role settings. At each closed tool group ingest notices, steering, decisions, outstanding work, changes, observations, errors, validation and usage. Preserve original message and call identities. A role transition can also happen after a decision without a workspace tool call.
2. Dispatch chooses a functional need, including continuing the same role, seeking evidence, making a decision, implementing, checking a result, waiting or finishing. Use the configured Dispatch model for initial coordination and ambiguous decisions. Carry explicit structured next-action requests and review outcomes in the same loop. Consecutive unambiguous operations can continue without paying for a separate dispatch sample. No role has a fixed successor. Model output can propose a transition but cannot authorize tools or declare host checks successful.
3. Validate a structured control action against the current task revision. A routing-only action closes its own call and result, changes no workspace state and consumes a loop iteration. Never mix a handoff with executing another role's pending calls. Treat ordinary tool output as data. A missing, stale or invalid decision consumes the bounded attempt or returns a visible reason to stop.
4. Select the eligible provider and model before image handling, context fitting, protocol conversion or sampling. Apply provider capabilities, effort mapping, output cap, tool schema, timeout, observer and retry bounds together, even when two roles use the same model ID. Process all calls and terminal records under the issuing role. Re-evaluate after feedback. Keep manual model selection, ordinary mode policy, user cancellation and approval authoritative.
5. Before a final answer, honor Plan, Goal and blueprint checks. When automatic validation is enabled, require a Perspective verdict on the current solution or workspace revision. A correction, new instruction or changed result invalidates that verdict. A reviewer can ask for facts, analysis or changes. Preserve the proposed answer and evidence for review without publishing multiple final answers. Stop on validated completion, cancellation, policy stop, unresolved dependency, budget or iteration exhaustion, or unrecoverable failure. Distinguish a stopped task from success.

### Shared state and request views

Use the session history and store as the authority for user instructions, objectives, decisions, original content, ordered calls and results. Extend the session's existing Orch state with task-scoped references to progress, pending work and dependencies, working directory, linked roots, file revisions, diffs, checks, active role, route history, attempt usage and remaining limits. Carry these across role changes and recovery. Reuse the existing session persistence and checkpoint paths for resumable state. Keep reconstructible caches in memory. Start a fresh ledger for a new objective, and retain the same ledger for continuations of that objective.

Project a request per eligible model from this state. Reserve space for output, tools, current instructions and attachments. Keep the user goal, current constraints, latest steering, outstanding work, relevant decisions, current evidence and complete tool groups. Use role relevance to select older original evidence. Offer full replay when it fits and bounded projection with optional compaction for older material. Compression only changes a request view. A small view must leave originals available to a later large view. Reject an ineligible target if required evidence cannot fit. Preserve source checks on private provider state. Reuse `LiveContext` for current permissions and roots and avoid a second independent trim after projection.

Index incremental views by session, provider deployment and account scope, model, protocol, parameters, stable prompt and tool schema. Reuse a verified prefix and append changed events. Rebuild from the first mismatch after edits, compaction, rewind, mode or scope changes. Reuse session-local file content, pure read results and repository/code lookups by normalized arguments, authorized path, revision and relevant workspace inputs. Check live access before every hit. Invalidate on writes, external changes, repository/index changes and uncertain side effects. Bypass caching when freshness cannot be proved. Never cache execution, approvals or mutable effects. Bound cache size and clear it with the owning session.

Keep application reuse separate from provider prompt caching. Reuse the existing provider factory, affinity and prompt cache controls. Stateless protocols still send their required request. Use reported cache reads and writes for settlement, treat predicted hits as estimates and assume no portable KV state. Preserve origin checks for Responses and other provider-specific replay data.

### Routing, cost and recovery

- First filter by functional requirement, input, tools, output reserve, context, allowed deployment, live permissions, timeout and remaining role and task budgets. Use only explicitly assigned provider/model pairs and declared alternatives. Selecting another provider in the editor must make the data destination clear. Keep secrets and prompt bodies out of reports.
- Compare admissible choices by task difficulty, reasoning and tool needs, expected input and output cost, prefix reads and writes, rebuild and return costs, latency, recent failures and remaining headroom. Prefer staying when the projected benefit of moving is too small. A change of function on one deployment still updates effort, permissions and context. Cache-aware ranking can be disabled without disabling budget enforcement.
- Reserve a conservative charge before every billable attempt including dispatch, review, model compaction, retries, recovery and any optional child work. Settle against reported usage and effective price tiers. Charge each attempt once. Reserve concurrent work against the same remaining budget. Missing prices cannot qualify as free under a monetary cap. Retain the reservation for unreported usage and expose uncertainty. Suppress unbudgeted cache warming during a capped task. Cost controls bound admission, with final provider billing dependent on the provider's count and tariff.
- The role timeout bounds active work, including attempts. Preserve approval and cancellation semantics. Retry only eligible failures within policy, before visible output or committed effects. Re-project for every fallback. Never replay an already completed write or a partial stream. Recover within the same task or stop with the failed boundary recorded. Every control-only round, validation and recovery path is bounded.
- Intersect each role's tool permissions with the mode, registry, current scopes and ordinary approval rules. Restrict both advertised tools and actual invocation, including nested calls, plugins and Code Mode. Keep delegation off by default. When explicitly enabled, Dispatch can distribute independent work through the existing child lifecycle under the same task limits and authorized destinations. A role change never creates a child.

### Settings and observability

Store one top-level `orch` document in `AppConfig`. Preserve unrelated provider settings, masked credentials, default model and manual selection. Round-trip JSON, TOML and desktop configuration updates. Validate in the host as well as the editor. Make the global policy and all five roles editable under Settings → Models → Orchestrator. Show one shared task and a role selector with one editor. Allow the same model in several roles.

| Role | Responsibility | Default tool scope |
| --- | --- | --- |
| Browse | Find original evidence and dependencies | Read-only |
| Reasoning | Analyze evidence, identify gaps and decide | Read-only |
| Execution | Edit, build, test and report outcomes | Session permissions |
| Dispatch | Prioritize, route and control completion | Orchestration controls |
| Perspective | Challenge assumptions and verify outcomes | Read-only |

Each role selects a provider, model, supported effort, input window, maximum output, tool permissions, ordered fallback models, active timeout, retry policy and cost ceiling. Global settings control dynamic switching, shared context projection and compression, cache-aware selection, workspace evidence sharing, task cost and iteration limits, validation, recovery, optional delegation and termination policy. Disabling sharing narrows optional evidence or cache reuse while preserving one authoritative session and its required constraints. Disabling dynamic switching keeps a fixed execution model. A single-model setup remains valid.

Keep the chat picker and session-scoped activation, stale-target rejection, manual pinning and observation mode. Show the actual role, provider, model, decision reason, context use and cost attribution. Distinguish recommendations from executed calls. Keep route events and stored reports consistent. Configuration changes take effect on the next task. An explicit stop, pin or access revocation takes effect at the next safe boundary.

Legacy primary/candidate settings lack five independent authorization decisions. Require explicit role setup before the next automatic run. Keep manual chat usable and existing provider data intact. Replace the old selection controls, remove obsolete routing keys on explicit role save and never infer new provider permission from old phase hints.

### Delivery order

1. Establish the validated configuration and generic round, request and attempt contracts. Keep the manual path covered.
2. Connect the host state, role actions, model-specific projections, caches, routing, accounting and tool enforcement. Use scripted providers and real tool boundaries to exercise the loop.
3. Connect the settings editor, session IPC, reports and chat display. Verify the composite behavior and synchronize the host contract, design notes, goal tracker and approved architectural decision.

## Alternatives

A dedicated Dispatch inference before every sample gives the coordinator complete control at the cost of repeated input, additional latency and extra failure points even on a long series of reads. Use structured requests and host checks for unambiguous continuations. A provider wrapper alone can change the model ID but acts after history preparation and cannot govern tool execution or finalization. A child per role fragments history, cancellation and cost attribution.

## Acceptance criteria

### Observable main path

Configure five roles in the desktop editor, save, reload, enable Orch for one conversation and submit one objective. Capture actual provider requests, tool effects, role changes and final output. Show repeated Browse calls, reasoning that requests new evidence, execution that returns to analysis after a failure, and review that sends work back. Also finish a simple task with skipped roles. Exercise a role change without a provider change and a provider change with an identical model ID. Assert one session, one objective, one authoritative history, zero children for functional switches and one terminal outcome.

### Boundary, failure, and compatibility matrix

| Case | Required evidence |
| --- | --- |
| Large → small → large view, mixed input protocols | Early raw evidence reappears, current constraints and paired calls survive, incompatible targets are excluded and private replay stays isolated |
| Repeated reads and searches, edits, external writes, changed schema or access | Verified reuse on stable input, fresh data after invalidation, denied scopes never served from cache |
| Costly warm route and inexpensive cold route | Rebuild costs can change the choice, actual usage supersedes prediction, unknown pricing cannot bypass a limit |
| Retry, fallback, timeout, cancel and failed validation | Bounded attempts, no repeated writes, preserved pending work, complete terminal records and accurate failure attribution |
| Endless handoffs or review cycles, insufficient funds, missing usage | No extra request after exhaustion, including dispatch and recovery, no false completion |
| Restricted role in Build, Plan, Goal or Code Mode | Hidden and forged unauthorized calls cannot execute, including nested tools. Delegation requires explicit permission |
| Off, observe, manual pin, stale session, edited settings, invalid role config | Ordinary requests stay unchanged, observation cannot take over, stale targets fail and configuration errors are actionable |

### Verification layers and explicit gaps

- Run the affected Korei engine, invocation and sampler tests plus `nice -n 10 cargo test --locked -p husk-host --lib orch`, the relevant `agent-llm` configuration and adapter tests, and desktop IPC checks.
- Run the model editor and composer Vitest suites, `npm --prefix crates/app-tauri/frontend run typecheck` and the project's formatting checks. Exercise the real interface with controlled IPC in light and dark themes, narrow layout, long labels, invalid values, keyboard controls, save/reopen and manual pinning.
- Check document links and proposal state. Use local scripted providers for deterministic accounting and request assertions. Report live billing, latency and provider cache performance separately only if measured with authorized services.

## Risks

Existing uncommitted changes span Husk and the locally patched Korei checkout. Review only the incremental changes and keep the dependency revisions explicit. A remote build requires the same kernel contracts. Context reconstruction and partial usage can distort cost comparisons. Record estimates separately from measurements and test the exact outbound requests. A control reply that resembles a final answer must remain provisional until validation and host policy permit completion.

## Checklist

- [x] Validate independent role profiles and the global policy across configuration and IPC.
- [x] Route at closed boundaries with one session, structured control decisions and enforced tool permissions.
- [x] Verify projection continuity, cache isolation and invalidation against real tool operations.
- [x] Enforce role and task limits, recovery, validation and termination on all paths.
- [x] Exercise settings, activation, observation, reporting and manual selection through the desktop interface.
- [x] Run integration checks and synchronize the current contracts and verification record.

## Result

The full frontend formatting check flagged the existing `pnpm-lock.yaml` and `scripts/chat-scroll/code-mode-tauri.ts`. The full documentation scan parsed three Apple API URLs in the macOS VM research record as local paths. The desktop suite skipped two tests. The desktop build reported an unused logging helper and a macOS linker warning about unwind metadata. The frontend build warned about large bundles.

Husk now routes Browse, Reasoning, Execution, Dispatch and Perspective inside one session. The host selects the deployment before preparing a request and keeps its task budget and evidence across handoffs. Korei applies the selected sampling and invocation limits. Real workspace operations, controlled provider streams and local HTTP endpoints verified the request boundary, interruption, failure recovery, validation, same-model cross-provider isolation and return to manual selection. See the [host contract](../../../../crates/husk-host/README.md#orch-自动选模), [decision](../../../adr/0001-orch-model-routing.md) and [acceptance record](../../../goals/orch.md).

The host library passed 205 tests. The model library passed 62. The two Korei libraries passed 114 and 48 tests. Targeted integration suites covered invocation, delegation, cancellation, Code Mode, Plan, Goal, blueprint checks, model configuration and protocol replay. The desktop suite passed 83 tests and a subsequent IPC run passed 26. The editor, composer and chat hooks passed 299 tests in 24 files. Type checking, the desktop binary, the production frontend build, Rust formatting and formatting of the affected frontend files passed. Chrome with controlled IPC verified light and dark layouts at 1100 and 420 pixels, long names, keyboard controls, invalid limits, save, reopen and manual selection.

The changes are local and uncommitted by owner request. The tested bases were Husk `8f1cb3d7`, Korei `37c2d101` and Korei extensions `7f9bc84c`. The local Korei changes are required for this build. Live provider billing, native cache performance, task success rate and latency remain unmeasured.
