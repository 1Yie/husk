# Host integration, retrieval and maintenance

Part of the [Husk memory proposal](proposal.md). The [storage rules](storage.md)
define the records, admissible proofs and transitions referenced here.

## API contract

Give the host a scoped service handle built from the live session. Bind the
authenticated principal, canonical workspace, allowed global access, child grants,
purpose, destination provider, feature switches and policy generation. Derive
these from the host on every use. Tool JSON cannot supply them. A linked directory
grant permits the specified file operations. Reading that workspace's memory
requires its own grant.

The following signatures are proposed operations on that handle. Each write carries
a stable operation ID and an expected policy epoch. Each revision carries a read set
of expected heads and source versions. IDs crossing JavaScript boundaries are opaque
strings. Use explicit schema versions on persistent records and wire objects.

| Caller and operation | Required input | Success and limits |
| --- | --- | --- |
| Host `observe` | Producer, stable event ID, kind, source revision, permitted snapshot or reference, observed time, retention and allowed uses | Evidence IDs, capture commit and queued extraction job. Refused data never enters the extractor. |
| Extractor or tool `propose` | Typed atom or procedure, cited spans and version IDs, conditions, proposed temporal bounds, polarity and uncertainty | Candidate ID or per-item validation error. The response says `pending` until a separate policy decision activates it. |
| Host `decide` | Expected heads, candidate ID, action, reason, evidence, effective range and authenticated decision origin | Commit, affected versions, changed coverage and verification tasks. Supported actions include confirm, change, correct, dispute, retract and archive. |
| Worker `record_check` | Leased job, fencing token, expected versions, check result and evidence | New decision or stale-job rejection. A check cannot expand access. |
| Host or tool `recall` | Query, optional typed entity filters, `valid_at`, `known_at`, purpose, budget and context constraints | Authorized hits, citations, separate quality fields, coverage gaps, pending verification and view generation. Default is current use. Historical inspection requires separate permission. |
| Inspector `explain` / `changes` | Version or slot, optional cutoff, page limit and opaque cursor | Scoped proof tree, dissent, recorded reason, effective dates, verification history and authorized changes since cursor. Never expose hidden sources through counts or links. |
| User `erase` / `erase_status` | Explicit target and scope or receipt ID | Immediate barrier receipt, then sink-level completion or an actionable partial failure. Repeated submission returns the same receipt. |

For example, the host may pass a model this allowed excerpt and receive the
following proposal. Offsets are half-open byte offsets into `just test` in E3.
The source dates and authority still have to be established separately.

```json
{
  "schema": 1, "subject": "workspace-W", "predicate": "default_test_command",
  "object": {"type": "command_text", "value": "just test"},
  "polarity": "positive", "conditions": {"branch": "main"},
  "valid_from": "unknown", "valid_to": "unknown",
  "support": [{"evidence": "E3", "bytes": [0, 9]}]
}
```

After an authenticated check and correction, an abbreviated `recall` result for day 9
at commit 3 might look like this.

```json
{
  "schema": 1, "valid_at": "2026-01-09T00:00:00Z", "known_at": "3",
  "hits": [{
    "version": "s5", "value": "just test", "conditions": {"branch": "main"},
    "basis": "observed", "assessment": "known", "state": "active",
    "valid_from": "2026-01-08T00:00:00Z", "valid_to": "until_changed",
    "citations": [{"evidence": "E3", "check": "v3"}],
    "quality": {"relevance": "exact", "confidence": "verified", "freshness": "checked",
      "importance": "high", "volatility": "on_project_change",
      "authority": "project_rule", "applicability": "matched"}
  }],
  "gaps": [], "pending": []
}
```

Return `Unavailable` for inaccessible or nonexistent objects on public surfaces.
`Disabled` blocks automatic reads and writes. `InvalidInput` and `IdempotencyConflict`
require a corrected request. On `HeadChanged` reload the inputs and reconsider the
decision. Do not automatically reapply a user correction to a different value.
`VerificationRequired` names only permitted checks. On `BudgetExceeded` drop optional
material or report the missing requirement. On `StoreUnavailable` show the failure
to the user for explicit operations and omit automatic recall. Never report a
failed write as remembered.

### Existing surfaces

- [`remember` and `memory_search`](../../../../crates/agent-coding/src/remember.rs)
  keep their familiar arguments. Model-originated `remember` becomes a proposal.
  A host-authenticated user action must confirm the actual preference and any
  global scope. Change the tool description and success text with that behavior.
  Search returns scoped, labelled results. It follows the same eligibility checks
  as automatic recall and can request historical inspection when authorized.
- [`/remember`, `/memory` and `/forget`](../../../../crates/husk-host/src/commands.rs)
  retain explicit global notes, scoped listing and removal of the matching global
  and current-workspace keys. Allocate and return the actual key inside the write.
  A scoped desktop deletion targets only its named partition. Display the effective
  target of a bulk clear, including any global data, before submitting it.
- [Desktop memory IPC](../../../../crates/app-tauri/backend/ipc/sessions.rs)
  adds version and scope to editing, explanation, review and deletion. Use a
  versioned compatibility adapter for older requests. Check the stored partition
  before acting on an ID. An old client unable to express an ambiguous target
  must refresh. The user can inspect and erase local data with automatic memory off.
- Keep `memory_enabled`, `memory_distill` and `semantic_recall` independent.
  On disable, advance the live policy generation, detach handles including children,
  cancel extraction, drop rendered memory and reject late publication. Disabling
  extraction stops model calls while permitted deterministic recording remains.
  Disabling the encoder leaves lexical search available. Privacy cleanup continues.

## Awake mode

1. At the host's authorized event boundary, issue a stable event ID before retry.
   Distinguish user intent, quoted documents, trusted tool metadata, untrusted
   output and assistant responses. Capture only chosen, permitted records. Scan
   labels, values, paths, attachments, excerpts and emitted diagnostics for secrets
   before persistence or transmission. Unknown sensitivity defaults to local review.
2. Write accepted observations and queued work before acknowledging durable memory.
   Capture the successful or failed episode with the same turn identity. A failed
   attempt can inform a failure pattern. A denial, interruption or steering message
   alone establishes no durable preference. Exclude hidden recall, wake notices,
   summaries and private model traces from extraction.
3. The host supplies the optional model through the existing
   [distiller boundary](../../../../crates/agent-context/src/memory/distill.rs).
   Pass only authorized evidence slices and a bounded schema. Validate source IDs
   against that batch, check byte ranges, types, sensitivity, predicate policy and
   condition overlap. The host independently parses structured facts or requests
   explicit review for ambiguous interpretations. Source citation alone does not
   establish entailment. Malformed output leaves the episode available.
4. Run deterministic validation and conflict checks before publishing a decision.
   Handle direct edits synchronously. Defer uncertain proposals for verification.
   Before each relevant action, resolve any mandatory check through an authorized
   read-only adapter. If it cannot complete in time, omit the claim and explain
   the unresolved condition when it matters to the task.

## Hybrid retrieval and context assembly

Use a single service for automatic recall, search and evidence inspection. A query
specifies the current task, exact filters, valid and transaction times, audience
and a token allowance. The caller may narrow the host's scope.

1. **Authorize first.** Open only allowed owner and workspace partitions and
   eligible global rows. Enforce purpose, sensitivity, child, provider and
   confidentiality restrictions before computing snippets, scores or aggregates.
   Partition indexes by visibility. For finer restrictions build an allowed ID
   set from trusted metadata and score only that set. Never send private queries
   to a remote encoder by default.
2. **Generate candidate IDs.** Union exact entity and predicate matches, matching
   temporal timelines, source and reverse-dependency lookups, one-hop permitted
   relations, BM25 postings over normalized terms and optional semantic neighbors.
   Preserve path tokens, CJK bigrams, numbers and negations. Keep exact identifiers
   and required instructions outside the approximate top-k cap. For historical
   search use the as-of timelines, including cold records. A current-only index
   cannot answer a historical query.
3. **Reconcile and verify.** Resolve IDs against one redb snapshot. Check time,
   conditions, lifecycle, complete conflict sets and witnesses using the
   [dependency rules](storage.md). Search and verify additional versions in the
   same slot even when absent from the ranked list. Reopen the snapshot after
   external checks and reject changed inputs. Omit stale and disputed claims
   from ordinary facts. An authorized inspection may show labelled disagreement
   as a unit or a gap with a next check.
4. **Rank eligible claims.** Compute relevance using reciprocal rank fusion,
   `sum(1 / (60 + rank_in_channel))` over the matching channels, with ranks
   starting at one. Tune the relevance floor against held-out tasks. Apply
   deterministic tie breaking by exact match, verified authority, confidence
   band, freshness, importance and stable ID. Record volatility separately for
   check policy and applicability as a hard gate. Never count frequency of use
   as evidence. A popular match cannot bypass a failed check.
5. **Choose evidence and fit.** Deduplicate exact proposition, scope, polarity,
   interval and basis. Keep conflicts and exceptions together. For each selected
   item choose the smallest complete permitted witness, preferring direct sources
   with stable anchors. Include version, scope, qualifiers, dates, evidence IDs
   and any obligation. Reserve the current task, tool pairs, policy, required
   constraints and response space first. Greedily add items covering an unmet
   task facet by relevance per estimated token. Stop when covered or out of room.
   If a required unit cannot fit, return an explicit gap and request a narrower
   context. Never truncate a condition or suppress a conflict to fit one answer.

Start with exact filtered scans for small partitions. Use the existing
[semantic backend](../../../../crates/agent-context/src/memory/semantic.rs) when ready.
Stamp vectors with encoder, preprocessing version, source digest and dimensions.
Recompute missing vectors on the blocking pool in bounded batches. Use only compatible
vectors. Query changes since an index's watermark via an exact delta scan. On index
failure use scoped exact search or return a labelled partial result if the scan
budget runs out. A partial search cannot establish absence. Index generation swaps
require unchanged eligibility and deletion generations.

### Compression, replay and model replacement

Generate a disposable request view in [host context assembly](../../../../crates/husk-host/src/live_context.rs).
Keep the stable prompt limited to trusted policy. Encode recalled content as escaped,
length-bounded data with provenance. Never concatenate a retrieved string into
trusted system instructions. A separate host-controlled preference representation
may express a confirmed preference within the user's authority. Preserve normal
permission and approval checks independently of model text.

- Keep a **manifest** of IDs and versions for each temporary recall block, topic
  summary and tool result containing memory. Carry input ancestry through rewrites.
  The authoritative session history can store an opaque reference or a paired
  placeholder for the memory result. Resolve it only for the permitted request.
  Keep the original user task and complete tool pairs in order.
- Recheck the manifest at final dispatch, including fallback, child calls, resumed
  sessions and cache warming. Serialize the final generation check and handoff
  against invalidation and erasure. Abort and rebuild an obsolete request. Bind
  cached views to destination, scope, versions, policy and budget. A change in
  model or encoder cannot change the assertion history.
- Track the versions actually delivered in the surviving request, including
  `(scope, key, version)` for persona. Reuse an eligible block once within a request.
  On retry, truncation, failed dispatch, context shrink or deletion, recompute the
  surviving set. A dropped item remains eligible for future inclusion. A provider's
  cache hit or previous delivery alone cannot establish that a fact is still present.
- Manual and automatic compaction must exclude temporary recall bytes from
  summarization. Have Korei's compaction boundary report the replaced range and
  surviving references. Rebuild topic summaries from authorized original spans and
  validated versions. Keep a deterministic list of constraints, exceptions, ranges,
  gaps, dissent and citations beside any lossy prose. Recheck this list after every
  splice. If original sources are missing, mark incomplete coverage and omit the
  affected material. Never promote a compacted note or summarize one again as proof.
- Before replaying old sessions, remove old memory blocks from the request copy
  and invalidate affected summaries. If old mixed prose has no trustworthy lineage,
  quarantine that history for review or resume with a clean context. Preserve
  explicit user-authored tasks under their own retention rules. Never assume a
  string prefix proves the speaker's identity.

Use the selected deployment's tokenizer when available and the kernel estimator
with measured headroom otherwise. Refit the final serialized request, including
wrappers. A conservative estimate still cannot promise an exact provider count.
On a context rejection retry with fewer optional units without replaying a tool.

## Dreaming and reflection

Use one recoverable work queue and two schedules. Both run off the foreground
loop under explicit resource, token and provider permissions.

| Mode | Trigger and inputs | Allowed output |
| --- | --- | --- |
| Dreaming | Idle after a bounded batch of new episodes, model-index change or explicit rebuild. Group by normalized task, context and independent outcome IDs. | Deduplicate exact representations. Propose aliases, equivalent claims and entity links with provenance. Rebuild indexes and topic views. Emit procedure candidates and unresolved conflicts. |
| Reflection | A correction, failed procedure, change event, overdue check or periodic pass over high-importance beliefs. Visit due records using a persistent cursor, with some capacity reserved for low-priority items. | Reassess evidence quality and dependencies, record gaps and counterexamples, enqueue a specific check, or append a justified status change. No speculative historical edits. |

For example, two distinct CI episodes that failed before fixture generation and
passed after it can suggest a procedure for that environment. Record both failures
and successes, the pinned dependency versions, steps and expected exit checks.
Require a separate matching validation or authorized review before recommending it.
A failed validation blocks recommendation and triggers reflection. This threshold
is a starting heuristic. Repetition alone cannot establish causation.

Bound queue concurrency and work per pass. Start with one maintenance worker, 64
records per page and no paid background model calls without opt-in. Suspend optional
work under foreground load. Reserve progress for erasure and invalidation. Keep
cursors and report interruption, queue age, attempts, blocked verifications, bytes,
CPU time, model tokens and spend by operation class, without source text.

## Recovery and concurrency

Use the existing shared database handle and short redb write transactions. For
each queued operation, claim the due row with an incrementing fencing token and
lease deadline. Perform slow work outside the writer. Publish only if the lease,
token, read set, source revision, authorization and erasure epochs still match.
Commit the effect, receipt and job completion together. An expired worker cannot
overwrite its replacement. Reclaim expired leases at startup. Use bounded
exponential backoff and a review queue for exhausted or permanent failures.
An interrupted erasure keeps its deny barrier until completion.

| Failure point | Recovery and observation |
| --- | --- |
| Session event persists but memory ingest fails | Include a stable event ID and pending capture intent with the authorized session event. Retry the intent after restart, subject to current consent and retention. If source capture is impossible, record a gap. No cross-database atomicity claim. |
| Memory commits before the host sees the reply | Retry the same ID and canonical input. Resolve the receipt with current access controls. Never generate extra supporting evidence on retry. |
| Extraction or verification finishes after a correction | Reject the stale result at publication. Requeue against fresh inputs only if still allowed. Do not repeat effectful tools automatically. |
| Crash during model work | A lease may cause another model call. Use provider idempotency when available, account for both attempts and pause ambiguous paid retries for review. Only the local commit is idempotent. |
| Lost change notification, corrupt index or clock anomaly | Check source versions on access for critical claims, reconcile due checks and rebuild disposable indexes from a permitted snapshot. Fail closed on missing or corrupt proof. |
| Disk full or primary database corruption | Stop serving unverified state. Surface the failure, recover a consistent backup plus current deletion journal, validate references, then replay pending intents. Without both, keep memory disabled. |

## Retention and erasure

Hot, warm and cold are access tiers independent of truth. Pin applicable instructions
and current tasks in a revocable memory cache. Keep established claims and approved
procedures in warm indexed storage. Move ended periods, superseded versions and
inactive episodes to cold indexed-by-ID history. Store originals in the evidence
archive, accessible by explicit authorized lookup. Cooling changes cache residency
and search priority only. Rehydrate cold entries through the same checks.

Set retention on capture. A conservative initial policy keeps confirmed preferences
until revoked or erased, snapshots of approved project rules under project retention,
and optional raw tool excerpts for at most 30 days. Keep only a versioned reference
when content retention is prohibited and references are allowed. Otherwise decline
capture. These are proposed defaults, subject to stricter owner or source rules.
Treat a retention deadline as an erasure trigger. Enforce it on reads even if the
worker is offline. A verification deadline only affects eligibility.

### Deleting a source, assertion or topic

1. Resolve authorized targets and the requested coverage, including whether the
   user means one record, a preference across scopes, an origin or all representations
   of a topic. Distinguish retracting an incorrect claim from erasing its history.
   Identify matching legacy rows and all inputs that contain the targeted content.
   If a shared source cannot be safely separated, quarantine it and disclose the
   broader effect. A new redacted source requires an explicit permitted basis.
2. Atomically record non-content suppression markers, advance the partition's
   deletion epoch and queue cleanup. Gate reads, producers, historical queries and
   outgoing requests immediately. Where the dependency closure is still unknown,
   block affected partitions and derived views conservatively. Revoke queued and
   in-flight work and signal other sessions, children and warmers. A late worker
   must fail its generation check.
3. Walk **all** reverse lineage, including prior versions, citations, counterevidence,
   aliases, validation records, summaries, lexical postings, vectors, cached requests,
   job payloads, receipts, session projections and migration inputs. Remove or
   irreversibly redact affected content. For a source-only deletion, a separately
   evidenced assertion can survive only after clean reconstruction under its own
   permitted proof. A request to forget the assertion itself blocks reconstruction
   even from another source. Keep unrelated records intact.
4. Fence future ingestion with opaque origin IDs and scoped, keyed fingerprints of
   blocked normalized propositions or topic IDs. Keep the minimum permitted deletion
   metadata outside ordinary backup rollback. Prevent old imports, snapshots and
   consolidation jobs from recreating suppressed content. If retaining even a
   suppression key is prohibited, disable the relevant replay source or partition.
   Relearning after an explicit opt-in requires fresh evidence and a new grant.
5. Require per-sink acknowledgements and test denial on direct lookup, historical
   inspection, model requests, restore, index rebuild and replay. Return `pending`
   until cleanup is verified. Record only opaque receipt IDs, status and safe counts.
   A failed sink remains blocked and retryable. Independent session history, audit
   artifacts and backups need their owning store's redaction or expiry acknowledgement.

A local delete cannot recall a request already sent, identify every paraphrase in
untracked text or guarantee physical overwrite of old database pages, SSD cells
and external backups. Use restricted file permissions, encrypted storage and
separately managed keys for sensitive deployments. Where physical erasure is
required, design key separation and backup expiry before accepting data. State
uncontrolled copies and remaining deadlines in the receipt. Prompt isolation,
secret scanning and provenance limit poisoning risk, but a model can still be
misled by plausible content. Enforce all permissions outside the model.
