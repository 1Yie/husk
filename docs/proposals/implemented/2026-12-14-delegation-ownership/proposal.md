# Keep child control and handoffs with the parent session

Accepted: 2026-12-14

## Problem

Two live workspaces can each own session 1. The kernel's process-wide child tables currently treat their children as siblings. A separate completion path can wake wait_child before the parent's notice arrives.

## Proposal

1. Match child control and observation to the owning parent across registry lookups, foreground and parked workspaces. Keep numeric transcript and child identifiers stable. Update the Korei contract and the Husk callers together.
2. Let the consumer that forwards the outcome release the wait. Cover cancellation, missing delivery, questions and completion before the wait.

## Alternatives

Reassigning stored session numbers requires a history migration. Polling for a report can delay the parent and still race the sender.

## Acceptance criteria

### Observable main path

Two live session 1 instances list, steer, answer and stop only their own children. A resumed parent sees the child report once.

### Boundary, failure, and compatibility matrix

Exercise switching back, waiting before and after completion, blocked delivery, cancellation and interrupted children. Verify existing saved transcripts still resolve.

### Verification layers and explicit gaps

Run the Korei delegate suites and Husk active_children, delegate_children, delegate_dispatch and delegate_wait tests. Use a gated notifier to check ordering.

## Risks

A second finisher could race the notification. Exercise that interleaving and keep cancellation terminal.

## Checklist

- [x] Scope the child control contract and its callers.
- [x] Order wait completion after notification and verify parent turns.

## Result

Korei assigns each installed spawner a live owner. Husk uses the owner for
child control across foreground and parked sessions. Stored session and
transcript numbers stay unchanged. The background consumer publishes completion
after the parent queue accepts the notice. The delegate suites exercised gated
and rejected delivery, questions, cancellation and same-numbered sessions.
