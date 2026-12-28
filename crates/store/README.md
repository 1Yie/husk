# husk-store

File-based session persistence, workspace preferences, migration, and bounded
execution audit. The crate persists wire data. The host controls tool policy
and execution.

Debug and release clients and the default ACP adapter share one Core process.
Core stores session journals and workspace preferences in the same
[profile data directory](../../apps/core/README.md#资料目录).

## Session identity and deletion

Session IDs are positive and local to a workspace. `SessionStore::next_id`
returns an I/O error if it cannot reserve a number. Callers that change the
selection use `meta_checked` and `load_history_checked` to distinguish a
missing record from a read failure.

`remove` checks unresolved execution views before recording a tombstone.
Cleanup can fail after the tombstone is durable. `is_deleted_checked` lets
the caller distinguish that case from a rejected deletion without treating
an unreadable index as proof of deletion.

## Request receipts

[Receipts](src/files/requests.rs) are scoped to a workspace, session, client
namespace and request ID. A retry with the same operation and input can read
the recorded turn and state. A changed payload must be rejected by the host.
Admission records retain the input for recovery. A queue edit and its
`queued` receipt share a commit. A history update and its terminal receipt
also share a commit. The index can be reconstructed from the journal.

`admit_request` registers a `RequestLease` in the shared `SessionDatabase`
before publishing `accepted`. The channel and actor keep it until settlement.
If the executor disappears or a save fails, reads recheck the journal after
the lease expires. An unresolved admission then appears as `interrupted`,
even while the original Core process is still running. Its input stays
available for review. Acknowledgement checks the exact turn under the write
lock and rejects active, stale or previously acknowledged requests.

Only cancellation before execution and delivery of a live steering instruction
can be recorded separately. A `dispatched` receipt cannot confirm consumption
by a later model round. Audit evidence for external actions has separate
durability boundaries. A queued task holds a file lock while running. Its
claim can only be acknowledged after the worker releases that lock.

Index recovery reads to a fixed journal length. Each pass keeps the locations
replaced or truncated since the last commit. A torn append restores those
locations in reverse order and drops uncommitted messages. Metadata, deletion
and receipts take effect only on a complete commit line. Cache repair
rechecks under the session lock and skips a busy writer so inspection and
cancellation can proceed while an admission waits on disk.

## Usage identity

`SessionMeta.usage` stores the last measured parent request. Its optional
`provider` and `model` identify the deployment independently of the current
session selection. Legacy rows without either field retain their token counts.

## Automatic session titles

`SessionStore::commit_turn_checked_with_title` returns the committed revision
and, for an automatically named session, a `TitleSource` captured under the
same write lock. It includes the session ID, current title and history
generation. Even a retry with identical messages advances that generation.

Pass the source to `set_generated_title` on the originating workspace store.
The write lock protects the check for an existing session, an unchanged
automatic title, the same history generation and the absence of a live
recovery snapshot. A successful write changes only the title. A blank rename
allows a subsequent turn to generate a title again.

## Execution audit

`SessionStore` owns the execution APIs exported by
[`src/files/executions.rs`](src/files/executions.rs). `ExecutionScope` carries
the trusted session ID, agent ID, and host-created execution ID. The host builds
this scope from its tool context rather than guest arguments. Every operation
checks the stored owner under the existing session transaction lock. An
execution ID is unique within its session.

The session must already have persistent history or metadata. Execution IDs and
agent IDs follow `validate_identifier`; the filesystem uses a hex-encoded
execution ID. Output references contain an opaque generated ID, byte size, and
media type. Filesystem paths stay inside the store.

The host must supply the `AuditSink` adapter and trusted scope. Its call order is:

1. Call `begin_execution(scope, limits)` before scheduling guest execution.
2. Before allowing an effect, persist the host's intent/authorization event with
   `append_execution_event`. Continue only after the durable sequence returns.
3. Retain a full result with `retain_execution_output`, then append the opaque
   reference as part of the host's result event. Oversize artifacts return a
   typed limit with the actual and allowed sizes; the host still owns the input.
4. Call `finish_execution` with the outcome and an optional bounded JSON event.
   The terminal record uses reserved audit capacity. The host must keep error
   details within that capacity.
5. On recovery, inspect `execution_info` and `execution_events`. After confirming
   the former process has ended, explicitly call `mark_execution_interrupted`
   for a healthy running execution. Reads preserve a running execution's state.

`ExecutionEventKind::Event` stores generic `serde_json::Value` without interpreting
tool fields. Sequence zero is the typed start record; every append and terminal
record advances the sequence by one. Finished executions reject further events
and output. Repeating the same terminal status and JSON event is idempotent;
a different terminal record returns `ExecutionError::Terminal`.

`execution_events` accepts an inclusive sequence, event count, and byte budget.
Pages contain a contiguous prefix, an exact encoded-byte count, a next sequence,
and a completion flag. A first record that cannot fit reports its required size.
`execution_output` takes a byte offset and budget and returns exact bytes, the
actual next offset, the total byte size, and a completion flag. Empty output and
an offset at EOF are supported. UTF-8 characters may span pages; decoding and
model-facing truncation belong to the host.

## Session execution views

`SessionStore` persists one view-control record and immutable manifests under
the session state directory. The record shape, compare-and-swap rules and
native-path encoding are in
[`src/files/execution_views.rs`](src/files/execution_views.rs). Snapshot bytes,
identity checks and process-exit proof stay with the sandbox and host. The
store does not delete a retained directory, and a session tombstone still
rejects a late writer.

## Bounds and retention

`ExecutionLimits::default` is the canonical finite default configuration;
`ExecutionLimits::validate` defines the hard ceilings and consistency checks.
Both are in [`src/files/executions.rs`](src/files/executions.rs).
The first execution freezes the configuration for its session. A subsequent
begin with different limits returns `LimitsMismatch`, except that a session
matching either previous default configuration is atomically upgraded to the
current defaults of 256 executions and 2048 artifacts per session. The byte
limits are unchanged. Customized limits remain frozen. The migration is implemented
with `ExecutionLimits` in [`src/files/executions.rs`](src/files/executions.rs).

Audit byte and event budgets apply per execution and session. Running executions
charge a reserved terminal frame and one terminal event against both budgets.
Artifact budgets count the complete raw payload bytes and artifact count at both
scopes. Page bytes also bound each event frame, so every accepted event can be
paged. Frame headers count toward audit and page bytes. Fixed-size, bounded
metadata and filesystem allocation overhead are separate from payload budgets.
Execution count bounds the number of retained execution directories. The
configuration reserves enough capacity for start and finish even at the smallest
accepted limits.

All quota decisions and writes share the session lock. Limits are checked before
publishing an execution, event, or artifact. There is no machine-wide disk quota.
Retention is the session lifetime: the existing session deletion removes the
entire state directory, and its tombstone rejects late writers. Quotas reject new
work rather than deleting old audit data. There is no background collector.

## Durability and physical boundaries

Storage lives under the session's state directory in `executions-v1`.
The configuration is atomic JSON. Each execution has a length/checksum-framed
audit log and immutable artifact directories containing bounded JSON metadata
and a raw `data` file. Append success follows file `sync_all`; creation success
also follows directory synchronization at publication boundaries. Temporary
files use `tempfile`, consistent with the session store's atomic JSON writer.
New Unix directories and files are private. Artifact publication never replaces
an existing output.

Reads validate bounded metadata, frame lengths, sequences, checksums, stored
identity, and declared output lengths before returning data. Output reads verify
the full payload checksum using a fixed-size buffer before returning a bounded
chunk. Symlinks, Windows reparse points, non-regular files, and Unix hard-linked
files in the owned storage tree are rejected. The host-provided database root
and its ancestor path remain trusted; the private storage tree is not an
operating-system sandbox against another process with the same user's authority.

Incomplete tails, damaged metadata, unexpected staging entries, and corrupt
frames return `ExecutionError::Corrupt` and preserve the evidence. This API
performs no automatic repair or truncation. The host must resolve damaged
evidence separately before resuming effects. Interruption validates the audit
and artifact metadata and lengths; raw payload checksums are verified by
`execution_output`.

I/O and synchronization errors are returned to the caller. A synchronization
error after a complete write can have an indeterminate commit outcome; the host
stops effects and reconciles the execution and sequence before proceeding.
An error grants no effect authorization, and retry requires that reconciliation.
Publication and appends have individual durability boundaries; updates across
configuration, audit, and artifact files are not an atomic disk transaction.

### Windows storage

Execution audit and raw output writes require local NTFS storage. This applies
to the execution data location owned by `SessionStore`, independently of the
executed workspace's filesystem, snapshot, or copy support. Existing evidence
reads retain their validation without requiring the write preflight.

The write preflight in `windows_storage` in
[`src/files/executions.rs`](src/files/executions.rs) runs inside the session
transaction before begin, append, output retention, and terminal writes,
including explicit interruption. It opens the nearest existing execution
storage directory and resolves its actual volume identity through the handle.
Volume GUID roots and drive classification establish locality; filesystem
information comes from the same directory handle. Unsupported filesystems,
remote storage (including SMB that reports NTFS), and unverified capabilities
are rejected before execution configuration, audit, or artifact publication.
The implementation is the source for accepted drive classes and bounds.

Directory handles request write access and are flushed during preflight and
publication. Open, identity-query, and synchronization errors propagate; a
complete write followed by a failed synchronization keeps the indeterminate
outcome described above. No unsupported-filesystem or flush-error fallback is
provided.

Official contracts:

- [`FlushFileBuffers`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers)
  requires `GENERIC_WRITE`.
- [`GetFinalPathNameByHandleW`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfinalpathnamebyhandlew)
  resolves the opened object; network shares have no volume GUID paths.
- [`GetDriveTypeW`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getdrivetypew)
  distinguishes local media, remote drives, and unknown drive types.
- [`GetVolumeInformationByHandleW`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getvolumeinformationbyhandlew)
  identifies the filesystem through an open handle.
- [MS-FSA §2.1.5.7](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fsa/0de7dc40-9627-437e-a4df-c4696cdc3d02)
  specifies directory metadata flushing; its
  [product note 80](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fsa/4e3695bd-7574-4f24-a223-b4679c065b63#Appendix_A_80)
  limits that implementation to NTFS and documents success without action on
  other filesystems.

## Verification

Run focused execution tests and the complete crate suite with the repository's
bounded Rust build configuration:

```sh
nice -n 10 cargo test -p husk-store files::executions::tests
nice -n 10 cargo test -p husk-store
```

The execution tests cover cold reads, status transitions, owner/session isolation,
deletion races, binary and multibyte pagination, byte/count quotas, concurrent
writes, frame and metadata corruption, explicit interruption, failed writes, and
physical link boundaries. Existing tests cover session journals, indexes,
recovery, metadata, preferences, and migration.

Pure Windows storage-policy and volume-identity validation tests also run on
non-Windows hosts. The Windows-only test exercises real directory preflight,
durable lifecycle, and original OS error propagation; it requires local NTFS
temporary storage. Cross-target checks compile that test; running it on Windows
and power-loss validation require a Windows test environment.
