# Simplify the Orch picker and keep routing events out of chat

Accepted: 2026-12-14

## Problem

The desktop composer shows a manual model's effort next to automatic routing. The user must open the manual model list to enable routing. Each sample appends route and usage diagnostics to the assistant turn, separating related tool calls and replies.

## Proposal

Use the existing composer menu and level transitions. When models are configured, the first level contains two rows in this order.

1. 调度器 uses a routing icon and enables Orch for the current session. Show a check for the active mode. Offer 去设置 when the policy is missing.
2. 模型选择 opens the provider-grouped model list. Show the current manual model when applicable. Keep 思考 and its Fast control available from that list in manual mode. Choosing a concrete model pins it and restores that model's controls.

In automatic mode the trigger shows the icon and 调度器. Hide the manual effort, Fast indicator and manual controls. Keep role-specific settings intact. Use the same name in desktop settings and the selection error.

In the chat reducer, use the actual parent route for usage attribution and keep routine route and settlement details out of the transcript. Preserve host reports, the usage header, genuine errors, tool calls, thinking and replies. Keep the existing IPC and runtime behavior.

## Alternatives

Collapsing diagnostics would still insert a control between calls. A third top-level effort row would compete with the two requested choices. The model list keeps manual settings available without adding another top-level item.

## Acceptance criteria

### Observable main path

Open the composer picker and select 调度器 in one action. The trigger and menu show the automatic selection without the last manual effort. Return through 模型选择 and pin a model. Change effort and Fast on supported manual models. Repeated route and usage events add zero chat rows.

### Boundary, failure, and compatibility matrix

- Missing providers keep the model setup action. Missing policy opens settings. A pending switch cannot start a duplicate activation.
- Child events and observation suggestions preserve the actual parent model. Genuine errors remain visible.
- Keyboard selection, return, Escape, outside clicks, long names and narrow windows remain usable.

### Verification layers and explicit gaps

Run the composer and event tests, frontend type check and formatting checks. Exercise the desktop components in Chrome with controlled IPC at light and dark widths. Live model requests are outside this display-only change.

## Risks

Hiding diagnostics could erase model attribution if the handler discards the whole event. Verify the next usage measurement still names the actual deployment's model.

## Checklist

- [x] Verify silent route and settlement handling with parent, child and observation events.
- [x] Verify the two-row menu, automatic trigger, setup path and manual model controls.
- [x] Verify browser interactions, update the desktop and host documentation and audit the proposal.

## Result

The composer has one button. The owner finalized the first level as 编排器 and 模型, both with icons. 模型 opens the original 模型与思考 summary with separate rows for choosing a model and adjusting effort. The menu grows from the compact root to the model view and expands for the slider. Long lists scroll inside the menu. Selecting a specific model restores manual operation. Automatic mode shows only the icon and 编排器 and uses each role's own effort.

Route and usage events stay out of the transcript. Only the parent's actual model sets usage attribution. Replies, tool activity, usage totals and errors remain visible. The setup entry targets the 编排器 settings tab.

The composer and chat hook tests passed. Chrome verified single and long lists, keyboard navigation, focus, width transitions, reduced motion, Fast, manual selection and long labels at 360 and 720 pixels. The desktop and host contracts describe the resulting behavior.
