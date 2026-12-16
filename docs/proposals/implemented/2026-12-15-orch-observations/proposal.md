# Select the next model from completed work

Accepted: 2026-12-15

## Problem

A directory listing, search or batch currently selects Browse on its own. A real turn inspected project structure, ran two listings with two file reads, then read four different files. Both batches succeeded, yet both selected Browse. Grouping direct reads in a batch also loses the existing multi-source reasoning signal.

## Proposal

Apply [ADR 0002](../../../adr/0002-orch-session-routing.md) at the next ordinary sampling boundary. Korei's invocation gateway already knows the authorized calls and outcomes, including batch items. Pass those facts through the existing round router. In Husk, keep only the short-lived information needed to distinguish independent reads, distinct discovery queries, failures and active work. Clear group data on consumption and isolate new instructions and child work. Keep tool output, protocol messages and saved session state unchanged.

- Treat one lookup and a batch wrapper as insufficient grounds to select Browse. Prefer continuity for incidental lookups. Preserve the execution surface for changes and follow-up checks. Retain real failure recovery, dependency handling, permission checks and Plan or Goal requirements.
- In an investigation, combine successful reads of distinct files as evidence for Reasoning, including mixed and batched observations. Multiple independent discovery queries without source material can support Browse. Repeating the same query or reading another range of one file does not add another source. Use the same evidence regardless of call order and packaging.
- Keep the existing request count, history, role configuration and normal completion. Do not introduce a classifier request, control prompt, user keyword rules or another task ledger.

## Alternatives

Inspecting batch arguments alone would count rejected or rewritten calls. Parsing the displayed tool output would let arbitrary file text masquerade as routing data. An additional model call would duplicate context and delay the next action.

## Acceptance criteria

### Observable main path

- Replay the observed sequence with temporary files and distinct role deployments. The final multi-file result reaches Reasoning with the evidence intact. A direct equivalent produces the same choice. No extra request or child is created.
- A single incidental lookup keeps the current work actionable. Independent discovery can still reach an authorized Browse model. Follow-up validation can use the execution tools.

### Boundary, failure, and compatibility matrix

- Repeated paths, failed or denied child calls and mixed operations do not manufacture evidence. Do not reuse the previous objective's routing signals. Preserve tool eligibility, provider compatibility, actual permission denials, cancellation, and retry handling.
- The public configuration, UI, session storage and provider wire format remain unchanged.

### Verification layers and explicit gaps

- Exercise the Husk host orchestration tests, including actual gateway calls and local HTTP requests. Check the affected Korei kernel and invocation gateway, formatting, document links and proposal state. Use deterministic fixtures without sending conversations to a live provider.

## Risks

Heuristics cannot know the next action with certainty. Prefer the existing work when the evidence is weak. Limit routing inputs to actual calls within the current task and keep all authorization decisions at the gateway.

## Checklist

- [x] Reproduce the incorrect selection and use actual tool outcomes for direct and batched work.
- [x] Verify role continuity, multi-source analysis, eligibility, ordinary session behavior and local documentation.

## Result

The original routing selected Browse after both successful batches in a four-request investigation. It also selected Browse after a single incidental lookup and a verification search. Follow-up tests exposed duplicate path aliases, premature loss of the execution tools during verification, and reuse of an already analyzed source. Each case now passes.

The invocation gateway reports authorized successes, including batch items, after hooks and audit completion. The host compares resolved file paths and distinct queries within the current work. It consumes the evidence used for each choice, keeps execution available during checks and clears the temporary comparison on a new instruction. The [host guide](../../../../crates/husk-host/README.md#如何选择下一次请求的模型) describes the current behavior.

The [sanitized replay](../../../../crates/husk-host/src/orch_tests.rs) selected Execution, Execution, Reasoning and Reasoning with four requests, six source files and no child. Direct, batched and successive reads reached the same analysis choice. A local HTTP test verified a separate Browse deployment after two independent listings. No live provider received the conversation.

Husk passed 213 host library tests and 28 integration tests. Korei passed 114 kernel unit tests and 47 integration tests. The local desktop debug build succeeded with the existing unused function and linker warnings. Changes remain local and uncommitted at the owner's request.
