# Repair the opening tool-call item a Responses gateway sends without `arguments`

Accepted: 2026-12-15

## Problem

A Responses-compatible gateway opened a tool call with a `response.output_item.added` frame whose `item` carried `call_id`, `name`, `type` and `status` but no `arguments`:

```json
{"type":"response.output_item.added","output_index":1,
 "item":{"call_id":"call_00_...","name":"shell","type":"function_call",
         "id":"84c9...","status":"in_progress"},
 "sequence_number":12}
```

Rig's `OutputFunctionCall` requires that field, so the frame failed both arms of the untagged `StreamingCompletionChunk`, surfaced as `CompletionError::JsonError` (`data did not match any variant of untagged enum StreamingCompletionChunk`), was mapped to `provider protocol error: …` and classified `fatal:` — the turn ended with no output and no retry. Only turns whose model actually called a tool were affected; text-only streams from the same endpoint decoded because their frames never carry an item. The argument payload itself was intact on the following `response.function_call_arguments.delta/done` frames and on `response.completed`.

## Proposal

Extend the inbound SSE repair that already injects a missing `response.created_at` (`rig_bridge::patch_sse_line`). In a `response.output_item.added` frame whose `item.type` is `function_call` and that carries no `arguments`, insert `"arguments": ""` — the wire spelling of "arguments not started yet", which rig parses as `{}`. Every other line stays byte-identical, `response.output_item.done` keeps its own payload untouched, and other item types are never given the field. Retry classification, partial-output retention and the protocol-error mapping stay as they are.

## Alternatives

Fixing only the gateway leaves every other non-conforming upstream and every replayed fixture broken, and the repair is one branch inside a function that already does this for `created_at`. Patching or vendoring `rig-core` makes one optional field on one wire cost a crate fork. Serving this provider over chat completions drops the reasoning replay the Responses wire exists for. Treating the decode failure as retryable replays a request whose partial output is already visible.

## Acceptance criteria

### Observable main path

- The captured frame, replayed through the repair, decodes as `StreamingCompletionChunk`; the unpatched frame does not.
- A `function_call` item that already spells out `arguments`, another item type, a non-object `item`, and every unrelated line pass through byte-identical.
- The existing `created_at` repair and the split-line stream reassembly behave as before.

### Boundary, failure, and compatibility matrix

Check a frame with `item: null`, a frame split across transport chunks, an unterminated tail, `[DONE]`, and a non-`data:` line. Keep the four wires' retry, partial-output, keepalive and Codex replay behavior unchanged.

### Verification layers and explicit gaps

Unit tests cover the frame repair and the decode it unblocks. A live turn against the gateway covers the end-to-end path; a gateway that omits other required fields, or a different model family on the same wire, stays outside these checks.

## Risks

Injecting a field the provider did not send could mask a genuinely truncated call. The repair is limited to the opening item of a client-executed call, where an empty argument list is the wire's own initial state, and the real arguments still arrive on the deltas.

## Checklist

- [x] Wave 1. Repair the opening tool-call item in `rig_bridge::patch_sse_line`.
- [x] Wave 2. Cover the repair and its pass-through cases with unit tests.

## Result

`rig_bridge::patch_sse_line` now fills a missing `arguments` on the opening `function_call` item next to the existing `created_at` repair. `patch_sse_line_fills_missing_function_call_arguments` replays the captured frame and asserts it decodes as `StreamingCompletionChunk` only after the repair; `patch_sse_line_leaves_conformant_frames_alone` covers a spelled-out `arguments`, a reasoning item, a `done`-frame message item, `item: null`-free unrelated lines, `[DONE]` and non-`data:` lines.
