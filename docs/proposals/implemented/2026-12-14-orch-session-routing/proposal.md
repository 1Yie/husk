# Let the normal session finish work while Orch selects the model

Accepted: 2026-12-14

## Problem

A normal turn can call tools, receive results, react to new input and answer through the existing session policy. Orch adds a second set of completion rules. It can fail an otherwise valid turn before that policy sees the answer. A recorded handoff had revision 6 on request 5. A separate response was rejected because the model had not resubmitted an empty private work list. Neither incident was an execution failure.

Price estimates currently affect model ranking even in balanced mode. An independent spending reservation, iteration limit, role deadline and termination policy can end the task. The owner wants the most suitable model for the work and less redundant token consumption. Savings are a possible outcome.

## Proposal

### One execution loop

- Retain the same session actor, engine loop, authoritative history, tool registry, permissions, approvals, cancellation, checkpoint and normal final-answer policy. The same Plan, Goal and project checks apply in either mode.
- Limit Orch to selecting a deployment for the next provider request and preparing its view of that history. No mandatory dispatch round, final review round, second task ledger, candidate approval, or required model-authored handoff. Remove the model-facing `orch_next` protocol, including revision and pending fields. The host already owns ordering and supersession.
- Use actual session state at the initial request and after complete tool groups. A direct request can answer immediately. With no specific routing evidence, use the configured execution deployment. Use four capabilities for matching work. Browse gathers information, reasoning analyzes evidence and failures, execution acts on changes and checks them, and dispatch coordinates actual dependencies. Retire the perspective role entirely. The normal session owns verification. No mandatory order or minimum number of roles. Select before the next normal sample, with no separate classification request. Avoid switching on isolated words in user or tool text.
- Keep tool groups paired and never replay a side effect. Reject obsolete work when a user steers. A stale control call from prior context has no authority. Handle it as an unavailable tool through the ordinary result path and let the active turn continue. A failed tool is evidence for the model, as in manual mode. A real provider failure, cancellation, permission decision, or unsatisfied host contract retains its normal handling.
- Preserve capability checks, role restrictions and the user's authorized providers. Read-only deployments cannot gain write privileges. Give actionable work to an eligible execution model. Never silently widen role or workspace permissions. No implicit delegation. Separately authorized independent work stays under the normal delegation controls.
- Use configured role preference and required capabilities first. Keep the current compatible deployment and reuse its valid prefix when the work is equally well served. Minimize repeated input and preserve access to original evidence, complete tool groups, attachments and private-state isolation across providers. Do not pay for a model call just to decide whether to switch. Reuse the existing session recovery path and the configured backup targets for real failures before output, with no added retries.

### Configuration and existing sessions

- The composer still offers 编排器 and 模型 on one button. Settings keep four inline role assignments, per-role model and reasoning choices, authorized tool scope and backup models. Remove the global strategy panel and the role-only running limits. Use the normal session and model defaults for context handling, generation limits, timeout and recovery. Ordinary capability limits still apply.
- Use a single enabled state. Retire economic, balanced, quality and observation selectors, dollar thresholds, special termination rules, model-specific iteration counters, forced review and scheduling toggles. No prices, unknown rates, account currency, predicted spend or invoice fields participate in admission, ranking, retry or completion. Keep token usage and cache counts. Remove dollar accounting from Orch reports. Leave the independent application usage system alone.
- Read existing assignments without requiring the user to recreate them. Discard the retired perspective assignment. Preserve manual model selection, credentials, provider settings and tool restrictions for active roles. Keep disabled sessions off. Previously observation-only sessions retain manual execution until explicitly enabled. Migrate existing active strategies to enabled. Retired orchestrator-specific spending and execution limits stop applying on the next task. Saving writes the simplified configuration. Do not replay old tasks, change live permissions or enable a new provider as a side effect of migration.
- Update the desktop, IPC, config, host, kernel and current docs together. Supersede ADR 0001 with a record of the session boundary. Historical proposals remain unchanged.

## Alternatives

- Relabeling or hiding the controls leaves the extra stop paths and price ranking active.
- Retrying a malformed control instruction leaves a protocol dependency and consumes another request. A separate routing model would add a request even when execution already has enough information.

## Acceptance criteria

### Observable main path

- A one-answer request takes one ordinary sample and emits one answer. A multi-step request can read, modify, verify, react to a failed check and finish across multiple deployments in the original history. No extra work is required to mark the answer complete.
- The settings tab exposes four role assignments without review, global policy or price forms. Long labels, narrow windows, keyboard selection, save, reload, and manual selection work.

### Boundary, failure, and compatibility matrix

- A stale revision, old nonempty pending list, or old unapproved candidate cannot stop a turn or grant a tool call. No other user's work is resumed. A previous tool failure and an old one-iteration limit cannot prevent subsequent valid tool calls.
- Swap prices, erase prices or set a legacy budget below one request. With equal work and capabilities, deployments and completion are unchanged. Verify legitimate provider limits, unavailable capabilities, permission denials, manual cancellation, Plan, Goal and input supersession separately.
- Cross-provider private traces stay isolated. Context tests cover a smaller window followed by restoration, cache invalidation, tool pairing and no repeated writes. No pricing data is required for setup.

### Verification layers and explicit gaps

- Run affected Husk and Korei tests, including scripted provider traces and local HTTP requests, IPC configuration tests and the frontend suites. Verify formatting, TypeScript, the build and actual Chrome interactions with controlled IPC. Compare request counts and repeated input on matched fixtures. Record live provider metrics only if measured.
- Check affected documentation links and proposal status. Keep all changes local and uncommitted.

## Checklist

- [x] Replace secondary task control with request selection and normal completion. Exercise the two reported failures.
- [x] Remove price-based decisions and extra termination limits. Verify old sessions, configuration, roles and ordinary session safeguards.
- [x] Simplify desktop controls, verify both modes and update the live contracts and decision record.

## Result

The session runs one tool loop and streams the answer through its ordinary completion checks. Browse, Reasoning, Execution and Dispatch select deployments for actual requests. The two reported interruptions are covered by regressions for an outstanding internal task and a stale handoff revision. The original session history, live tool permissions, input supersession, cancellation, Plan, Goal and project checks remain authoritative.

The desktop uses a session switch and four role assignments. Legacy settings retain the approved targets, reasoning levels and tool access. The compatibility tests cover retired fields, clearing the configuration, masked credentials and waking a session with obsolete task state. [ADR 0002](../../../adr/0002-orch-session-routing.md) records the decision. The [host guide](../../../../crates/husk-host/README.md#编排器) describes current behavior.

Husk host, model, local HTTP and protocol tests, Korei kernel and sampler tests, gateway and delegation tests, and desktop IPC tests passed. The desktop backend suite passed 83 tests and skipped its two opt-in audio and network tests. The desktop binary built. The 299 affected frontend checks, type checks and production build passed. Chrome exercised the picker and settings with controlled IPC, keyboard input, long labels, both themes, narrow windows, failed saves and reloads.

A direct answer took one request. On the matched three-read fixture both modes made four requests and retained three source results. The repeated evidence appeared six times across manual inputs and three times across routed inputs. The [measurement record](../../../goals/orch.md) separates those counts from live provider Token usage, cache hits, latency and task success, which were not measured.
