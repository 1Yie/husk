# Storage, evidence and revision rules

Part of the [Husk memory proposal](proposal.md). All names below describe proposed
schema 3 records. The [runtime contract](runtime.md) defines who may write or read them.

## What is persisted

The five layers distinguish what a record can establish. They share one database.
An evidence item can support several claims. A paragraph, episode or model answer
may contain several distinct claims that need independent correction.

| Layer | Unit and example | Admission rule |
| --- | --- | --- |
| L0 · Evidence | An exact permitted user instruction, document revision, tool result, system event or external observation. Include the source revision and byte range. | Capture through an authenticated adapter. Preserve original allowed bytes or an immutable versioned reference. Mark redaction, truncation and reference-only captures explicitly. |
| L1 · Episode | A task, conditions, decision, attempted steps, outcome, failures, corrections and resolution, with a time range and ordered source IDs. | Persist the occurrence even when the task failed. A successful tool exit proves the observed exit, with no general guarantee about the method. |
| L2 · Assertion | One typed subject, predicate, object and polarity. For example, workspace W has default test command `just test` on main. Preferences, relationships and environmental facts use different predicates. | Every asserted value needs a complete justification down to accessible L0 evidence. A candidate with missing proof stays out of factual recall. |
| L3 · Procedure | Prerequisites, steps, expected checks, failure conditions, recovery and validation runs. For example, generate fixtures before running integration tests. | Pin specific episodes and prerequisite assertions. Require successful validation in matching conditions. Reevaluate on counterexamples and prerequisite changes. |
| L4 · Knowledge assessment | A gap, unresolved identity, competing values, reason for doubt or verification obligation with a target and next check. | Derive from an explicit check, conflict or lack of coverage. A missing result establishes a gap in coverage only. |

Keep three independent fields. **Basis** is observed, explicitly stated, inferred or
unknown. **Assessment** is known within the stated conditions, uncertain, disputed,
unknown or needs verification. **Lifecycle** determines permitted operations.
An inferred procedure can be active and still be labelled inferred. A direct record
that the user said something can be known while the proposition they described
remains uncertain. A stronger basis requires a new evidence-backed revision.

## Physical layout

Use redb typed composite keys or length-prefixed components with order-preserving
big-endian integers. Store versioned serde records. Reject unknown critical fields,
unsupported schema versions, invalid UTF-8 spans, nonfinite numbers, unbounded
inputs and dangling references at the write boundary. Use per-record limits
before decoding nested collections. All tables below carry a leading partition
`P = (owner_id, workspace_id | global)` unless explicitly database-wide. Bind an
opaque workspace ID to a verified native root identity. A path hash is a lookup
hint. Verify the root mapping on access and require a confirmed rebind after moves.

| Table and key after P | Value or invariant |
| --- | --- |
| `meta`, `commit[tx]` (database-wide) | Schema and policy versions, next sequence, observed UTC clock, operation class, actor type, reason code. Allocate a strictly increasing `tx` in the same write as the data. Scope access to audit details and cursors. |
| `receipt[producer, operation_id]` | Canonical request digest, result IDs, commit. Same input returns the original authorized receipt. Different content under the same ID is an error. Keep erased IDs blocked. |
| `source[source_id, revision]`, `evidence[eid]` | Origin family, channel, source locator/version, observed time with precision, capture transaction, media type, integrity digest, permitted bytes or immutable handle, sensitivity, authority class, allowed uses, retention deadline. Each new observation gets an immutable identity. |
| `source_event[source_id, revision, tx]` | Change, disappearance, reliability downgrade, restored access or expiry. Include affected valid range, evidence and whether the event concerns a live property or the historical record. |
| `episode[id, tx]`, `procedure[id, tx]`, `assessment[id, tx]` | Typed L1/L3/L4 bodies, source and parent versions, gap or validation history. Exposed conclusions use the same lifecycle and proofs as L2. |
| `entity[id]`, `alias[name, id, tx]`, `predicate[id, version]` | Stable entity and scoped aliases, type, cardinality, exclusivity, unit normalization, allowed conditions, applicable authority and verification policy. Alias merges are reviewable revisions. |
| `slot[id]`, `lookup[subject, predicate, condition_key, member]` | A slot groups comparable alternatives. Use one member for a single-valued property and one per independent member for a set. Keep the full normalized conditions to check key equality. |
| `segment[sid]` | Immutable assertion version, described below. `sid` is never reused. |
| `head[slot]`, `timeline[slot, tx]` | Latest transaction for compare-and-swap and immutable sorted list of segment IDs representing the slot as understood at that commit. Share unchanged IDs. A removal can produce an empty list. |
| `revision[slot, tx]`, `verification[sid, tx, check_id]` | Predecessors and replacements, effective range, change vs correction, actor, reasons, supporting and opposing IDs. Each check records method/version, observed input revision, outcome, time, next due time and evidence. |
| `input[child_version, group, parent_version, role]`, `dependent[parent_version, child_version, group, role]` | Both directions of every dependency. Roles include support, counterevidence, validation, derivation, quotation and summary membership. Register every input consumed by a derived artifact, including material subsequently omitted. |
| `by_source[source_id, revision, eid]`, `by_property[subject, predicate, slot]`, `due[when, sid]` | Exact indexes for targeted traversal, competing contexts and scheduled checks. Maintain synchronously with records. |
| `job[kind, target, generation]`, `ready[time, job_id]` | Transactional queue, attempts, lease and fencing token, input versions, retry deadline, cursor and last error class. |
| `policy`, `deny[opaque_origin_or_id]`, `erase[request_id]` | Admission and disclosure epochs, non-content deletion barriers, propagation cursor and sink acknowledgements. Maintain a database-level restore watermark. |
| `posting[term, sid]`, `vector[encoder_id, sid]`, `neighbors[entity, sid]`, `projection[id]`, `usage[sid]` | Disposable indexes, summaries with input manifests, last delivery and storage tier. Tag by partition, policy epoch, build version and commit watermark. |

A segment stores `sid, assertion_id, slot, tx, subject, predicate, typed_object,
polarity, conditions, valid_from, valid_to, basis, assessment, state, importance,
volatility, confidence_band, policy_version, proof_id, last_check_id`. The stable
assertion ID follows the same proposition across splits and validations. A new
object gets its own identity in the slot. Source references, authority and dissent
come from the exact proof edges. Confidence records the rule and evidence families
used to assign the band. Relevance and applicability depend on the query.

For example, a human-readable export of a segment from the
[day 8 correction](proposal.md) might contain the following fields.

```json
{
  "sid": "s5", "assertion_id": "a2", "slot": "main-test", "tx": 3,
  "subject": "workspace-W", "predicate": "default_test_command",
  "typed_object": {"type": "command_text", "value": "just test"},
  "polarity": "positive", "conditions": {"branch": "main"},
  "valid_from": {"at": "2026-01-08T00:00:00Z"}, "valid_to": "until_changed",
  "basis": "observed", "assessment": "known", "state": "active",
  "importance": "high", "volatility": "on_project_change",
  "confidence_band": "verified", "policy_version": 1,
  "proof_id": "p5", "last_check_id": "v3"
}
```

Here `p5` depends on E3's dated rule and `v3` checks the rule at that revision.
The command is inert data. Its presence grants no execution rights.

### Deterministic admission

Version a small decision table per predicate. For a personal preference, require
the user's explicit action on that value and scope. For a default test command,
accept a checked project declaration for the applicable branch. A successful test
run establishes that the command worked in that environment, without establishing
that it was the default. For an unfamiliar predicate, require review.

Compute a confidence band for **each** proof group from its weakest required
premise and the rule that connects the premises to the conclusion. Take the
strongest complete permitted group. Apply the following bands in descending order.

| Band | Required evidence | Use |
| --- | --- | --- |
| Verified | A direct, predicate-authorized statement or independent check of the property and conditions | Eligible for current use after all other checks |
| Supported | An approved inference rule applied to complete admissible inputs, with any required independent validation | Label as inferred. Exclude where direct verification is mandatory. |
| Tentative | An unreviewed interpretation or incomplete proof | Review only |
| Unknown | No usable witness | Report a gap |

Recompute on changed premises. A dispute overrides automatic use even when both
values have strong witnesses. These are ordinal classifications, with no implied
numerical probability. Importance controls attention. Volatility controls checking.

## Two clocks

Represent validity with half-open intervals `[from,to)`, an explicit point
observation or a partially known interval. Distinguish a declared unbounded start,
an explicit `until_changed` policy and an **unknown** boundary. Preserve source
precision and time zone. A date with unknown zone cannot establish a precise instant
near midnight. A file seen today proves its observed state at capture. Extend it to
a live recommendation only under a recorded current-state policy with a matching
fresh check. A durable instruction explicitly taking effect now can use the trusted
action time. Never substitute ingest time for a missing world date.

Interval membership returns `yes`, `no` or `unknown`. A known excluding bound is
enough for `no`. Otherwise any necessary unknown bound yields `unknown` unless
a point observation independently establishes the requested instant. A fresh check
can support current use without retroactively filling the gap. Unknown applicability
is visible to inspection and excluded from automatic factual answers.

Transaction time is the first commit in which a timeline appears, up to the next
commit **for that slot**. Keep commit sequence independent of the machine clock.
Record UTC time for display. Resolve wall-clock questions to a commit only where
the clock history supports an unambiguous cutoff. Report uncertainty or a sequence
range for coarse timestamps and clock reversals. Verification age also becomes
unknown on an unsafe clock jump.

```text
view(slot, valid_at V, known_at T, caller):
    authorize caller now and check live erasure barriers
    S = last timeline for slot with tx <= T in one read snapshot
    for each sid in S:
        require permitted scope, conditions and interval membership at V
        evaluate status, conflicts, source events and proof at (V,T)
        return the eligible segment with its revision reason and witness IDs
```

An empty timeline or a date before the first observation yields a gap. Resolve
dependency timelines, source status, assessments and verification records at the
same cutoff. Historical inspection can show a previously held, now refuted belief
with both labels. Current use always takes the latest snapshot and current policy.
Current access and deletion override **every** historical cutoff. A replay of what
a particular provider actually received additionally needs the delivery receipt.

### Writing a revision

1. Authenticate, validate spans and normalize conditions. Split a compound proposal
   into atomic claims. Reject contradictory units, impossible intervals and invalid
   authority. Treat identity or temporal uncertainty as an unresolved candidate.
2. In one write transaction recheck policy, suppression and operation identity, then
   compare all touched heads, source revisions and dependency versions to the read
   set. Re-read the predicate's possible competitors under the writer lock, including
   new slots created since extraction. Abort on a changed premise.
3. For each affected slot, intersect the supplied range with the previous timeline.
   Keep unaffected segment IDs. Split a crossing segment into left, overlapping and
   right pieces, omitting empty pieces. Carry proofs forward only where they cover
   the new piece. For a change use the supported effective boundary. For a correction
   replace exactly the erroneous range. A bounded correction restores the untouched
   right piece. Unknown bounds require review before making a destructive split.
4. Create fresh IDs for changed pieces and attach proof, counterevidence, checks and
   predecessor links. Keep competing values on disputed pieces. Record retirement
   of replaced versions in the revision. Earlier snapshots still refer to the
   original immutable records.
5. Atomically append timelines, update heads, both edge directions, indexes required
   for correctness, invalidation jobs and the operation receipt. Publish cache
   generation changes with that commit. A failed transaction exposes none of them.

### Lifecycle and conflict rules

```text
candidate -> active | disputed | retracted | archived
active    -> stale | disputed | superseded | retracted | archived
stale     -> active | disputed | superseded | retracted | archived
disputed  -> active | stale | superseded | retracted | archived
archived  -> candidate
```

Each arrow appends a decision. Activation requires complete evidence, satisfied
verification obligations and resolved conflicts. Superseded and retracted versions
are terminal. A new justified assertion may refer back to them. Archiving removes
routine use while preserving history. A valid former rule can remain active **for
its past interval** in a cold tier. Erasure follows a separate privacy protocol.

| Observation | Action |
| --- | --- |
| Same entity, value, units, polarity and conditions | Share the assertion. Record additional independent proof. Duplicate origin, paraphrase, repeated sampling or delivery adds no weight. |
| Different contexts, disjoint intervals or compatible set members | Preserve both. For a workspace exception to a global preference require an explicit override rule for that predicate. A mere scope difference supplies no general precedence. |
| Conflicting values with a documented transition | Split at the effective time. Keep the former value available for the earlier period. |
| Authoritative correction of an earlier error | Append a correction naming the old version, affected period and decisive evidence. A user can correct their own preference. A statement about a build environment still needs the relevant environment check. |
| Two applicable incompatible values with adequate evidence | Mark both disputed only on the overlap. Store opposing edges and a resolution task. Read the complete conflict set even if retrieval found one side. |
| Ambiguous entity, uncertain overlap or unrecognized predicate semantics | Preserve the alternatives and the missing discriminator in L4. Withhold any unsafe single answer. Seek identity, time, branch or version evidence. |
| Unsupported model guess or untrusted text contradicts a confirmed rule | Keep it as a bounded review signal. It cannot demote a trusted instruction, establish a fact or force unbounded verification work. |

Conditions use a typed conjunction over registered dimensions such as branch,
platform and tool version. Compute overlap by intersecting each domain. Free text
can suggest a condition but cannot satisfy it. Predicate policy declares exclusivity
and authorized source classes. Resolve disputes by validating decisive evidence,
closing the affected interval or separating identities, then rechecking dependents.
Arrival order, model confidence and number of repetitions never decide the winner.

## Dependency maintenance

A justification is a disjunction of complete support groups. All inputs **within**
a group are required. Distinct groups offer alternatives. For a procedure that
requires a test command and working fixtures, the proof might be
`(rule E3 OR checked manifest E4) AND fixtures F1`. Losing E3 still leaves a
witness through E4 and F1. Losing F1 invalidates both paths. Store shared subproofs
as pinned version IDs to avoid expanding every combination.

- An input edge identifies the exact evidence revision or parent assertion version,
  role, rule version, required authority and the coverage it needs. A historical
  observation may be pinned to the event time. A live prerequisite must hold at
  the requested valid time. An episode cannot validate a procedure in another
  environment just because its title matches.
- Require the output's allowed audience and uses to be a subset of every input's.
  Initially prohibit persistent cross-partition dependencies. Combine authorized
  global preferences and workspace claims only at read time. Track both sets of
  inputs on temporary renderings for erasure.
- Require supporting versions to precede their consumers in commit order or an
  explicit topological order within the batch. Reject cycles and proofs with no
  source leaves. Entity links and opposing edges can be cyclic. They cannot
  justify a claim. Detect corrupt cycles while reading and suppress the result.
- Group sources by original observation family. A document, its quotation and two
  summaries are one origin. Unknown independence earns no corroboration. A model
  output can evidence what the model said. Its propositions need separate support.

### Immediate consistency and deferred repair

```text
on source event:
    commit new source status, generation and work item together
    invalidate any proof cache tagged with an older generation

eligible(version, V, T):
    check current authorization and erasure for the version and its inputs
    require timeline membership, applicable conditions and usable state at V,T
    reject blocking opposition, missing checks and overdue mandatory verification
    for each permitted support group in stable order:
        if every input is valid at its required time and cutoff:
            return a witness with the group's required citations
    return needs_verification

repair(event, cursor):
    expand by_source and dependent edges for the affected interval in bounded pages
    for each affected version in parent-before-child order:
        check original versions and reevaluate all authorized support groups
        append any changed decision and enqueue its affected consumers
        schedule verification for lost or weakened support
    commit decisions, follow-up work and next cursor atomically
```

A read evaluates the proof against the database snapshot even if a worker has yet
to label the row stale. A source leaf checks recorded status, integrity, validity,
authority and live-access policy. An expired or revoked proof cannot be rescued by
a high rank. Memoize by version, times, purpose, conditions and policy/source
generations for the request. Bound traversal by nodes, depth and elapsed time.
On budget exhaustion withhold the dependent result and schedule a targeted check.
A changed generation invalidates cache use without forcing a full database scan.

The worker starts with the immediate dependents. Deduplicate by event, version and
affected interval, accounting for all changed parents before finalizing a diamond.
Follow support and validation edges for trust changes, counterevidence for disputes,
and derivation edges for projection rebuilds. Stop when the required proof and
coverage are unchanged. If publication replaces a pinned parent ID, re-evaluate
and rebind children even when its displayed value stayed the same. A surviving
independent witness permits continued use if the authority and freshness requirements
still pass. Otherwise append `stale`, or `disputed` for substantiated opposition.
A restored source triggers a fresh check and a new version. Never reactivate a
retracted version or use a deleted input.

**Illustrative verification policy.** These starting values require calibration.
Store the policy revision with each decision. Event-driven invalidation takes
precedence over any positive freshness interval.

| Kind | Trigger and allowed check | If the source cannot be checked |
| --- | --- | --- |
| Explicit personal instruction | Authenticated edit, revocation, scope or condition change. No age expiry. | Keep the explicit scope. If authority or applicability is unclear, abstain. |
| Repository convention | Write, rename, branch or revision change. Match the relevant blob and source span. Refresh at session start if change events were missed. | Mark stale for live use. Keep what was observed at the old revision. |
| Volatile environment | Runtime change, new host or failed observation. Start with a 15-minute fallback and require a live check before consequential use. | Request an authorized read or report unknown. |
| Historical event | Source correction, integrity failure, access or retention change. File drift alone leaves the historical event intact. | Preserve the dated record with its verification limits. |
| Procedure | Failed run, changed prerequisite or 30 days without a matching validation. | Offer a labelled past example only in inspection. Require fresh evidence before recommendation. |

A verifier compares the pinned source, recorded conditions and expected property
using a versioned adapter. Return `confirmed`, `changed`, `contradicted`, `unavailable`
or `forbidden`, with evidence and effective time when established. Rereading a file
path verifies existence at most. Verify a claim about its contents against those
contents. Network and tool checks still pass through host policy. A timeout, access
denial or missing file establishes no general negation.
