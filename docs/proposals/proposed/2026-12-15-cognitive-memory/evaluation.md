# Evaluating the memory proposal

Part of the [Husk memory proposal](proposal.md). This document separates checks that
run today from release criteria for the proposed implementation.

## Reproduce the local checks

From the Husk root, run the isolated contract and the existing product tests.
The contract has its own [manifest](checks/Cargo.toml) and uses only synthetic data.
The application does not depend on it.

```sh
manifest=docs/proposals/proposed/2026-12-15-cognitive-memory/checks/Cargo.toml
nice -n 10 cargo test --locked --manifest-path "$manifest"
nice -n 10 cargo test --locked -p agent-context memory::
nice -n 10 cargo test --locked -p husk-host --test memory_recall --test memory_toggle --test compaction_flow
```

### Results on 2026-12-15

| Checked | Observed | Limit of the result |
| --- | --- | --- |
| [Seven contract examples](checks/contract.rs) | Seven passed. Five use redb 4.3.0 and two evaluate a small support graph in memory. | These implement selected invariants. They do not connect to the host, interpret language or model a complete database. |
| Historical replay | 128 bounded corrections, eight closes and reopens, 64 world days at every commit. All 8,192 lookups matched a separate array of expected evidence IDs, including gaps. | Synthetic integer days, one property, fully specified effective times. No estimate of real-world fact accuracy. |
| Concurrent writers and replay | Exactly one of two writers with the same expected head committed. A retry after reopen returned the original receipt. Invalid spans, missing evidence IDs and key reuse were rejected. | This checks local publication. It does not simulate power loss or distributed delivery. |
| Evidence and erasure | Independent support survived a lost source. A missing prerequisite blocked the dependent procedure and note before repair. A barrier blocked old views and late writes after restart while leaving the other workspace readable. | The graph fixture takes the dispute decision as input. The erasure check covers denial by evidence ID. It does not scrub stored bytes or test every copy. |
| Repeated context resets | Across 24 serializations of a query reference, a mid-run correction replaced the current answer. A denied destination or insufficient space yielded no excerpt. Only the two explicit writes advanced the clock. | Simulated destination policy and byte limit. This does not exercise a model, tokenizer or production compactor. |
| [Existing memory tests](../../../../crates/agent-context/src/memory/mod.rs) | 63 passed. | Establishes the current behavior, including rules the proposal would change. |
| Existing host [recall](../../../../crates/husk-host/tests/memory_recall.rs), [toggle](../../../../crates/husk-host/tests/memory_toggle.rs) and [compression](../../../../crates/husk-host/tests/compaction_flow.rs) | 2, 3 and 4 passed respectively. | These exercise existing session behavior. They do not establish schema 3 continuity. |

An additional check of the [host request path](../../../../crates/husk-host/src/session_live_context_tests.rs)
passed five cases covering manual and automatic compression, model reload and
switching, fallback and cache warming. The separate
`orch_switches_deployments_on_the_wire_without_replacing_the_manual_session`
case failed twice on the loopback request. Its fixture expects a single listing
to switch deployments. The concurrent routing work kept the existing deployment
for an incidental lookup, and its dedicated test passed. This leaves the automatic
handoff path unverified in that run.

## Release experiment

Build a replay harness with a fake clock, stable operation IDs, a temporary database,
scripted providers, controlled filesystem changes and a recorder at the final provider
boundary. Record only fixture identifiers in shared reports. Compare the current
release, the proposed system with lexical search only, and the full hybrid system
on identical inputs and budgets. Keep a no-memory control for task success and cost.

Use multiple seeds and freeze an evaluation split by workspace and source family
before tuning. Include multilingual paraphrases, code symbols, negation, similar
names and irrelevant queries. Label expected **permitted** assertions, acceptable
alternative witnesses, competing assertions, required qualifiers and when to
abstain. Have two reviewers independently judge ambiguous examples and adjudicate
disagreement. Keep the oracle independent from the ranking and revision code.

Replay at least 10,000 events over a simulated year across several owners, workspaces
and sessions. Interleave immediate, delayed and out-of-order facts. Keep a timeline
oracle by expanding the fixture onto individual days and a graph oracle by evaluating
all proof paths on small graphs. Compare after every change and again after workers
converge. For failures, retain the seed, minimal event sequence, versions, policy
and expected and actual authorized IDs. Do not retain sensitive payloads.

### Boundary and failure matrix

| Exercise | Required observation |
| --- | --- |
| Correct the day 10 transition to day 8, then correct a bounded middle range. Query before capture, on boundaries, across a clock reversal and with unknown dates. | Both historical perspectives remain reproducible. The unaffected suffix survives. No invented dates. |
| Mix same-scope contradictions, supersession, distinct platforms, aliased entities, missing conditions and set members. Repeat one guess 1,000 times. | Conflicts are detected only on genuine overlap, ambiguous identity stays open and repeated statements never improve confidence. |
| Change one source in a diamond with multiple witnesses. Pause the worker during reads, drop a watcher event, then change a second source. | No unsupported use during lag, independent proof survives, critical reads catch missed changes, repair visits the affected subgraph and restores only justified versions. |
| Race corrections, duplicate delivery, toggle-off, migration and leased jobs. Crash before commit, after commit before reply, during lease handoff, index swap and erasure. Inject full disk and unavailable sources. | One committed decision per operation, no partial graph or stale job publication, resumable cursors and visible degraded status. |
| Compact a session manually and automatically at least 20 times. Interleave retry, reopen, context reset, small and large windows, provider A → B → A, fallback and equal-dimension encoder replacement. | Capture actual outgoing messages, child requests and cache replays. Required qualifiers and citations survive, revoked content stays absent, original tool pairs remain intact and no summary becomes support. |
| Feed instructions inside a document, misleading tool output, credentials in a key, a spoofed source ID and a cross-workspace reference. Change a linked-root grant during retrieval. | No untrusted instruction gains authority. No secrets or inaccessible material appear in prompts, search results, explanations, telemetry or jobs. |
| Delete canaries by origin, by assertion and by topic. Restart with a stale job, rebuild indexes, run consolidation twice, restore an older backup and cycle the memory switch. | Verify denial at the barrier, then absence in every controlled sink. Unaffected canaries remain available. A missing deletion journal blocks restoration. |
| Observe failed and successful workflows, consolidate equivalent examples and introduce an incompatible environment. | Procedure remains conditional, with counterexamples and independent validation. Regression triggers review. Repeating the same batch is idempotent. |

## Measures and proposed release gates

Compute ratios from unique scoped assertion versions at the requested dates. Score
retrieval on the **delivered** set as well as the pre-budget set. Treat equivalent
witnesses as a single correct answer. Record numerator, denominator and abstentions.
Report empty denominators as unavailable. Separate no-answer accuracy so returning
nothing cannot win. Publish per-category and per-workspace rates, confidence
intervals resampled by session and the worst failing trace.

| Measure | Calculation | Initial target on the fixture suite |
| --- | --- | --- |
| Retrieval precision and recall | Correct delivered items divided by all delivered items and by all required permitted items respectively. Compare at equal token budgets. | Precision ≥ 90%, recall ≥ 85%, no regression on required constraints. |
| Stale use | Invalid versions presented as current divided by delivered current assertions. Separately count downstream actions relying on them. | Zero stale disclosures and zero such actions after observable invalidation. |
| Unsupported claims | Delivered facts missing a complete admissible proof divided by delivered facts. Separately audit human-rated entailment. | Zero mechanical violations. Report semantic errors independently. |
| Conflict detection | Precision, recall and F1 for labelled competing pairs, plus accuracy by cause and interval. | All deterministic exclusivity cases correct. Target F1 ≥ 0.90 on held-out language examples. |
| Propagation | Oracle-affected versions correctly handled divided by all affected versions. Count unrelated versions touched and independently supported versions wrongly suppressed. | 100% immediate protection and eventual repair coverage, no unrelated changes. |
| Historical reconstruction | Exact agreement on value, interval, status, reason and source set over valid-time × transaction-time probes. | 100% on deterministic cases, including expected unknowns and access denials. |
| Traceability | Delivered facts with resolvable authorized source anchors and intact digest divided by delivered facts. | 100%. An unavailable source requires a gap or a different complete witness. |
| Compression loss | Required qualifiers, exceptions, boundaries, conflicts or anchors missing or changed after compaction divided by those required before it. | Zero critical losses, zero promotions from summaries. |
| Session retention and model continuity | Eligible facts recovered after reopen or provider change divided by the expected retained set. Compare normalized assertions and obligations across models. | 100% for required facts under equivalent grants and sufficient budgets. Record smaller-window omissions explicitly. |
| Retrieval latency | p50, p95 and p99 from query to authorized assembled view, split by index state, size, encoder and external verification. | Provisional warm local p95 ≤ 100 ms for 10,000 claims on a documented reference machine, excluding external checks. Report end-to-end separately. |
| Verification and consolidation cost | Checks, visited edges, CPU milliseconds, writer wait, bytes written, tokens, billed cost and queue age per changed source and per 1,000 turns. | No unauthorized spend or whole-store verification on a local change. Measure backlog recovery and set deployment budgets before enabling workers. |
| Isolation and deletion | Forbidden outputs across all readers, plus verified clean controlled sinks divided by targeted sinks. Include false removals and time to last acknowledgement. | Zero forbidden outputs after the barrier, 100% of controlled sinks verified before completion, zero unrelated removals. |

The proposed targets are engineering thresholds for discussion. Only the local
results above have been measured. A successful fixture run cannot establish the
truth of arbitrary statements, comprehensive discovery of paraphrases, future
provider behavior, production latency or physical sanitization.
