# agent-coding

Coding contracts and tools assembled by Husk over `agent-kernel`.

## Turn policy

[`CodingPolicy`](src/policy.rs) implements the kernel's context-aware
`TurnPolicy`. Construct it with `CodingPolicy::from_ctx(&ctx)` after
`install_contract(&mut ctx)`. The host retains its architecture switch.

`before_dispatch` resolves the executing workspace and write tracker from the
current `ToolCtx`. Architecture baselines and touched files stay private to each
workspace/tracker pair. Action limits and follow-up counters belong to the policy
for the whole turn, including calls through multiple execution scopes.
`begin_turn` resets that turn state. A scoped call requires its own tracker and
an installed workspace.

`coding_policy_factory()` accepts the spawner's current parent and fresh child
contexts. It installs the child's own contract controllers, tracker and
observation ledger. The child's workspace and backend capabilities come from
its trusted context assembly. Creating a child leaves the parent's policy and
remaining budget intact.

This factory supplies the coding contract. Execution-specific sandbox services
and command-hook binding belong to the host's scope assembly.

## Blueprint edits

`blueprint_edit` finds and reads nodes through the executing context's
`WorkspaceIo`. Node paths remain workspace-relative, including when directory
enumeration uses private-view coordinates. Consecutive edits can update or delete
a node created in the same unpublished view. Staged writes retain their pinned
preimages for optimistic verification.

## Verification

From the workspace root:

```sh
CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 nice -n 10 cargo test --locked -p agent-coding
```
