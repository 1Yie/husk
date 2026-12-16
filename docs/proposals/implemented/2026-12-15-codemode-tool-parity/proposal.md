# Match Code Mode tool calls to the active Agent session

Accepted: 2026-12-15

## Problem

The optional `codemode` script tool and direct calls share an invocation gateway. Concurrent questions can overwrite the active answer slot. Waiting for an approval or tool consumes the entire 30-second script deadline. A 70 KB read fails before JavaScript can filter it, and only one image handle reaches a script for a two-image tool response. Discovery can expose a tool denied by the active role, successful script calls can miss routing feedback, and `batch_execute` advertises different argument shapes.

## Proposal

Keep the current session, tool registry, plugin router, policy, hooks, cancellation and workspace effects. Apply these changes to the optional script path in Husk and the local Korei dependencies selected by the workspace.

1. Serialize questions at the shared question channel, with one visible request at a time. Take an answer only for its matching ID, release the slot on cancellation and let the next question proceed. Keep independent reads parallel.
2. Give the tools-only worker a cumulative JavaScript execution budget. Exclude time spent waiting for actual host tool calls. Keep the gateway's user, tool and parent limits, cancellation, worker supervision and the legacy program deadline. A running JavaScript loop must remain interruptible during concurrent work.
3. Return large text to JavaScript through bounded transport, splitting it when needed. Preserve VM memory limits, bounded model output and explicit limit failures. Keep a single image usable as `image(result)`, expose every handle for a multi-image result with its note, and support emitting the group or individual images. Keep attachment references host-owned and reject excess output explicitly. Update the model-facing tool description and the corresponding section of the host system prompt to describe the contract.
4. Apply the active role's visibility to discovery and description as well as invocation. Send successful script calls through the same routing feedback as direct calls, once per operation. Advertise the normal public argument schema while keeping dispatch validation and per-item batch isolation.

## Alternatives

A longer fixed wall clock still expires during valid user waits. An unbounded bridge removes resource controls. A second script-only registry can drift from the session and its role. Use the existing question, gateway and worker boundaries instead.

## Acceptance criteria

### Observable main path

- Answer two concurrent questions in order. A stale or duplicate reply completes promptly and leaves the active question answerable.
- Let a question, approval or host operation take longer than a short test script budget and finish the script successfully. A busy loop still expires. Parent cancellation still stops outstanding work.
- Read and filter the complete 70 KB fixture and a result larger than a normal frame. A two-image result can deliver both images, while a single image remains usable.
- Compare visible tools and public schemas to a direct request, including a plugin and `batch_execute`. A role-restricted tool is absent and rejected. Successful reads and actions reach routing exactly once.

### Boundary, failure, and compatibility matrix

Check cancellation and refusal, timed-out questions, repeated IDs, long or malformed responses, memory and output limits, failed calls, nested batches, role changes and disabled plugins. Maintain the current mode and worker availability rules, direct tool calls, legacy execution and publication behavior.

### Verification layers and explicit gaps

Use the existing kernel question and invocation tests, extension runtime tests, and `husk-host` integration tests with the real macOS worker. Exercise the session event path with scripted model inputs and local plugin fixtures. Check relevant formatting, documentation links and proposal lifecycle. External providers and live user accounts are outside these checks.

## Risks

Long waits must stay cancellable. Separate VM execution time from host tool waits and retain the parent bound. Keep data bounded in transit and during reassembly. Use the existing request identity to prevent stale responses from affecting a later card. Keep role checks at dispatch even when discovery has already filtered a tool.

## Checklist

- [x] Wave 1. Verify kernel question delivery, public tool discovery and routing feedback.
- [x] Wave 2. Verify tools-only execution timing and bounded large response transfer.
- [x] Wave 3. Integrate the host script, image results and model instructions, then verify all seven cases and update the current package contracts.

## Result

Implemented in the local Husk, Korei and Korei extensions workspaces on 2026-12-15.
The optional script tool shares the Agent's tool selection, public schemas,
authorization and routing feedback. Questions queue at the shared channel.
The tools-only worker pauses the execution budget for blocked tool waits and
receives bounded large responses. Scripts can select individual images or
emit the whole group. The native worker keeps its original protocol.

The macOS checks used a scripted provider, a local stdio MCP server and a
plugin fixture that returns images. The chat checks exercised components and
event handlers. Live third-party services and a packaged desktop session were
outside this run.

- Korei passed 71 question, approval, gateway and execution strategy tests.
- Korei extensions passed 52 runtime, protocol, process, VM and documentation tests.
- Husk passed 57 host tests, including 33 runtime integration tests with the macOS worker.
- The chat event, composer and tool row suites passed all 111 tests.
- Formatting passed on the 14 affected Rust files.

The [host contract](../../../../crates/husk-host/README.md#code-mode-runtime)
describes the current script interface and limits.
