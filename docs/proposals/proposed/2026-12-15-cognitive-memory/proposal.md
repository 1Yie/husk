# Evidence and revision history for Husk memory

Proposed on 2026-12-15 · Architecture and implementation proposal · [Current implementation and limits](../../../../crates/agent-context/README.md)

**Keep the existing local redb database. Give each claim a history, require a verifiable
reason for using it, and check that reason again before sending it to a model.** A model
can suggest a claim. The host authenticates the source and the store decides whether
the claim qualifies for a particular use.

Start with one question a user can check. *Which command should I run to test this
workspace, and why did your answer change?* The same mechanism should handle a
preference that survives a model change, a procedure that stops working and a
question for which the available evidence is inconclusive.

| Design question | Detailed specification |
| --- | --- |
| How do we reproduce a past belief or correct part of it? | [Storage, evidence and revision rules](storage.md) |
| How does a turn read, verify and forget information? | [Host integration, retrieval and maintenance](runtime.md) |
| What must pass before rollout? | [Evaluation plan and local results](evaluation.md) · [Executable contract tests](checks/contract.rs) |

## Problem

Husk already has the right places to capture a turn and recall useful information.
Several current behaviors make corrections hard to trust.

| Current path | Consequence for this design |
| --- | --- |
| [MemoryStore](../../../../crates/agent-context/src/memory/store.rs) keeps facts, episodes and persona in schema 2. A close hash-vector match in `upsert_fact` adds confidence to the existing row, capped at one. | Repeating a model answer can strengthen a claim without another observation. Keep similarity for search and use independent evidence for verification. |
| [TurnDistiller](../../../../crates/agent-context/src/memory/distill.rs) can write model output into workspace persona. The [prompt template](../../../../crates/husk-host/assets/kernel-system-prompt.md) describes the stable block as user statements. | A plausible inference can acquire the apparent authority of a direct instruction. Record the actual speaker, purpose and proof for each assertion. |
| The [session actor](../../../../crates/husk-host/src/session.rs) persists hidden recall rows, tracks fact IDs and carries persona between turns. | Removing an index entry cannot retract a copy in a saved prompt. Recheck every rendered version, including on retries and model switches. |
| The [memory tools](../../../../crates/agent-coding/src/remember.rs), [commands](../../../../crates/husk-host/src/commands.rs) and [desktop IPC](../../../../crates/app-tauri/backend/ipc/sessions.rs) expose different write paths. | Put validation, scope checks, revision and erasure in one service below all three adapters. |

## Proposal

### One change seen at three different times

Use a synthetic repository with a single default test command on its main branch.
Days are UTC boundaries. Each source explicitly gives an effective date. The example
assumes successful checks and no intervening expiry.

| Commit | When learned | Evidence | Belief after the commit |
| --- | --- | --- | --- |
| 1 | Day 2 | E1, an approved project rule effective day 1 | `make test` from day 1 until changed |
| 2 | Day 12 | E2 reports a switch to `just test` on day 10 | `make test` on [1,10), `just test` from day 10 |
| 3 | Day 15 | E3 corrects the effective date in E2 to day 8, with the dated change record | `make test` on [1,8), `just test` from day 8 |

For **day 9 as known at commit 2**, answer `make test`. For **the same day as
known at commit 3**, answer `just test` and cite E3. On day 12 the system learned
about a change in the repository. On day 15 it corrected its account of that same
change. There was no third command and no change in the repository on day 15.

Now suppose another source recommends `cargo test`. A Windows-only rule can coexist
with a Linux-only rule. Two incompatible main-branch defaults with the same conditions
require a dispute. Withhold the affected command and any procedure relying solely on
it. A user can inspect both sources, resolve the dispute and see which procedures
were rechecked. Unrelated preferences remain available throughout.

### Ownership

```mermaid
flowchart LR
    U[User actions and authorized observations] --> H[Husk host]
    H -->|typed observation| M[Memory service in agent-context]
    H -->|allowed excerpts| L[Optional model]
    L -->|proposal with source spans| H
    M -->|one write transaction| D[(memory.db)]
    D -->|leased work| W[Host workers]
    W -->|checked results| M
    D --> I[Rebuildable search indexes]
    I -->|candidate IDs| M
    M -->|authorized claims and citations| H
    H -->|request-specific view| P[Selected provider]
```

| Boundary | Owns | Must preserve |
| --- | --- | --- |
| `agent-context::memory` | Source records, claims, policy evaluation, temporal queries, dependencies, jobs, scoped search | Deterministic decisions, one shared database handle, no provider dependency. Run blocking work off async workers. |
| `husk-host` | Authenticated scope, event identities, user intent, model calls, verification adapters, scheduling and final request construction | Actual execution permissions, cancellation, model settings, context window and usage reporting. |
| [SessionStore](../../../../crates/agent-store/README.md) | Session history, execution ownership, retained outputs and proposed delivery receipts | Independent durability. Only authorized references or allowed snapshots cross into memory. |
| `agent-coding` and desktop | Tool schemas, explicit edits, inspection, conflict review, deletion and status | Models can propose. Only trusted host actions can confirm personal instructions, widen scope or erase data. |
| Korei kernel | Normal tool loop, permission gateway, automatic and manual compression | A generic way to exclude temporary material and report surviving references. Keep Husk's taxonomy and policy outside the kernel. |

The foreground path stays usable without a model for extraction, a sentence encoder
or a running maintenance job. A missing prerequisite for a critical operation produces
a visible request for verification. Ordinary chat can continue with less memory.
A memory entry never authorizes a tool call.

### Alternatives and costs

- **Local redb and explicit indexes.** One writer gives a simple publication point for
  a revision and its jobs. Long transactions block all other writers. Bound each
  batch, measure contention and keep embedding, file reads and model calls outside
  transactions. Consider a relational store if interval joins and index maintenance
  dominate measured costs, or a service if several writers on different machines
  become a requirement.
- **Versioned timelines per predicate and context.** Copying a list of segment IDs
  simplifies historical reads and retroactive splits. Large, frequently edited
  timelines amplify writes. Measure bytes per revision before introducing interval
  trees or periodic checkpoints. Raw evidence is stored once per permitted origin.
- **Explicit verification.** Conservative admission lowers recall when sources are
  sparse. Natural-language equivalence, identity and entailment can remain ambiguous.
  A perfectly consistent history can still describe a mistaken source.
- **Local, request-time rendering.** Revalidation costs time and may reduce prompt
  cache reuse. It limits replay of invalid data. Previously transmitted text and
  independent human copies remain outside local control.

## Phased implementation and acceptance criteria

Ship behind a versioned workspace setting. Enable each stage only after the previous
gate passes. The [evaluation plan](evaluation.md) defines the fixtures and measures.

| Stage | Work and observable exit condition | Failure or rollback |
| --- | --- | --- |
| 0 · Baseline | Replay existing recall, toggle and compression tests. Establish scoped fixtures, clocks, competing writers and deletion canaries. | Keep schema 2 untouched. |
| 1 · Record | Add schema 3, source capture, timelines, revision queries, deletion barriers and durable jobs. Import into isolated tables with no prompt exposure. Compare replay to a frozen reference history. | Stop capture and resume from the last committed cursor. Preserve deletion barriers across every recovery. |
| 2 · Verify | Add support groups, dependency traversal, disputes, verification adapters and review UI. Run in shadow on authorized fixtures. Prove immediate suppression during worker downtime. | Pause workers, retain pending jobs and exclude unverified rows. |
| 3 · Serve | Route all tools, commands and IPC through the service. Enable hybrid retrieval, disposable request views and both compression paths together. Pass isolation, erasure and provider-switch gates before exposing data. | Disable memory injection and automatic writes. Keep inspection and erasure available. Never fall through to a stale legacy reader. |
| 4 · Maintain | Enable bounded consolidation, reflection, procedure validation and tier changes. Compare task quality, latency and cost to stage 3 over long replays. | Disable individual producers. Rebuild projections from authorized records and review their prior outputs by producer version. |

### Migration and compatibility

On first upgrade, take the shared writer, check the format **before** schema 2 opens
its migration and purge paths, and create versioned tables plus a per-partition
migration cursor. Quiesce legacy writers during the import or queue new operations
in the new service. Import batches with stable keys derived from the legacy table,
partition and row ID. Commit each cursor with its batch. Reopening resumes the same
import. Verify counts, partition ownership and a sample of round trips before
atomically switching the reader. Quarantine undecodable rows and ambiguous workspace
mappings for inspection. The global partition migrates once per owner.

A legacy row proves only that an older build stored those bytes. Preserve its
recorded metadata, mark missing source and valid time unknown and offer review.
Import old episodes as historical descriptions. Keep legacy facts and persona as
unverified candidates until the user confirms them or an independent check succeeds.
Do not assign a user speaker to a generated preference. Rebuild embeddings from
eligible rows. Keep legacy material covered by erasure until retired.

A pre-upgrade binary may ignore a new format marker. Use a versioned database path
at cutover if older binaries can still open the original file. Retire the old read
path, account for both files during cleanup and block unsupported downgrade in the
launcher. A restore must apply the latest deletion records before any reader starts.
If that cannot be established, quarantine the restore.

## Checklist

- [ ] Record and explain both kinds of revision in a reopened workspace.
- [ ] Demonstrate conflict, repair, bounded propagation and deletion across all surfaces.
- [ ] Verify the actual outgoing requests through compaction, fallback and model changes.
- [ ] Meet the release gates on held-out traces and publish limits and costs.
