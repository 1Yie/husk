# Preserve the selected extension and subagent configuration

Accepted: 2026-12-14

## Problem

Settings discover multiple sources but edit and delete by name. Saving a workspace agent removes a same-named global file. Rebuilding a connector manifest loses properties and argument boundaries.

## Proposal

1. Carry the selected source through settings IPC, validate it against discovery on the host and fail closed when stale. Distinguish creation, editing and explicit scope moves. Reject occupied destinations. Keep imported subagent directories read-only.
2. Edit the original MCP file by merging only the fields managed by the form. Preserve mixed capabilities, extra entry fields and exact argument boundaries. Keep new installs in the normal global MCP directory.

## Alternatives

Picking the first match conflates files. Regenerating from a typed subset discards fields the UI does not own.

## Acceptance criteria

### Observable main path

Editing and deleting a selected row touches only its file. Editing one of two same-named subagents preserves its sibling. A move into a free scope retains custom fields.

### Boundary, failure, and compatibility matrix

Cover duplicate IDs, stale selections, imported manifests, existing move targets, empty and spaced arguments and a mixed plugin with hooks. Preserve the previous file on validation errors.

### Verification layers and explicit gaps

Run host and desktop Rust tests, settings Vitest, type checking and the settings interaction checks.

## Risks

A workspace change can make an old selection stale. Resolve identifiers against the current workspace before mutation.

## Checklist

- [x] Bind settings actions to discovered sources and verify scope moves.
- [x] Verify lossless connector editing and frontend submissions.

## Result

Settings send the selected path with each mutation. Husk checks discovery
again and writes edits in place. Scope moves use exclusive destination creation.
Host tests covered duplicate and stale sources, occupied targets, imported
files and mixed manifests. The settings suite and both TypeScript checks passed.
Chrome exercised editing, deletion and reconnect with simulated IPC. Native
desktop interaction was not exercised.
