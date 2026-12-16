# Keep plugin and connector state current for each workspace

Accepted: 2026-12-14

## Problem

After switching workspaces, new actors share the boot workspace's router and hooks. Empty boot can leave the router absent. The reconnect button probes a disposable client. The stdio reader waits on its own response when a server changes its tools.

## Proposal

1. Keep the plugin handle and hook chain with their workspace when actors park or resume. Initialize the first workspace after empty boot. Keep updates ordered and scope reloads to the affected runtime.
2. Publish a fresh live connection on explicit reconnect. Derive the settings status from that runtime. Keep unrelated healthy connections.
3. Let stdio responses drain while a tool list refresh is in flight. Publish a coherent tool listing and dispatch mapping in Korei-ext.

## Alternatives

A single global router mutates parked sessions. A successful probe only proves a separate client connected.

## Acceptance criteria

### Observable main path

A, B and restored A see their own commands, tools and hooks. A reconnected service accepts calls. Dynamic tool additions can be called and removals disappear.

### Boundary, failure, and compatibility matrix

Include empty boot, disconnected services, failed refresh, notifications during an RPC, disabled entries, and reloads with no entries. Respect existing loading policy.

### Verification layers and explicit gaps

Run Husk plugin and hook tests, Korei-ext agent-plugin tests with local stdio fixtures, and the desktop connector interaction tests.

## Risks

Concurrent reloads may publish stale information. Keep slow I/O outside the session manager lock and test real dispatch after refresh.

## Checklist

- [x] Bind plugin and hook state to the owning workspace.
- [x] Reconnect the selected service and verify status.
- [x] Verify dynamic tool updates on a real local transport.

## Result

The workspace runtime owns its router, hook chain and reload lock. A local
stdio fixture verified empty boot, workspace switching and restoration, failed
startup, reconnect with a new process, source-specific toggles and empty reload.
Korei-ext tests exercised list changes during calls, failed refresh, removal
and reader shutdown. Verification used local checkouts and local transports.
