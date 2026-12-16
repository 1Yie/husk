# Give models and the scheduler dedicated settings tabs

Accepted: 2026-12-14

## Problem

The model page places the fallback chain and a scheduler launcher ahead of the providers. The scheduler dialog hides the assignments and gives every limit the same visual weight as model selection. The manual effort control is difficult to find once model selection and automatic routing share a picker.

## Proposal

Keep the existing settings navigation and desktop controls. Inside 模型 use the shared tabs for 模型 and 调度器. Keep the same neutral typography, icons, surfaces and controls as adjacent settings. Screen layouts below show the initial design.

```text
[模型]   调度器
模型提供商                           添加 API
  Provider     协议 · 2 个模型            编辑
    Model name              能力          编辑
    Model name              能力          编辑
    添加模型
模型降级链                           备用顺序

 模型   [调度器]                     保存
角色分配                              3 / 5
  浏览      Provider / Model             ›
  推理      Provider / Model             ›
  执行      未配置                       ›
  调度      未配置                       ›
  审查      Provider / Model             ›
全局设置
  选模策略 · 上下文策略 · 终止策略
  任务限制 · 共享与恢复 · 独立委派

[模型名]  [思考强度]          [分支图标  调度器]
```

- The model tab leads with provider and model actions. Align model names, details and controls, keep long names manageable and put fallback order after the providers. Preserve credential masking, model editing, capability fields and config validation.
- The scheduler tab shows all five assignments. Expand a role in place to edit its target, effort, permissions and fallbacks. Group limits separately. Keep global settings on that tab and allow the user to apply a model to unassigned roles. Keep one explicit save for this configuration and retain edits when switching between the two tabs. Preserve load errors, validation and clearing the configuration. Open this tab from the unconfigured scheduler entry.
- In the composer, give manual effort a direct button beside the model name. Keep the two-choice model menu and the manual effort entry in model selection. Both effort entry points use the same slider and Fast control. Automatic mode displays the scheduler icon and name only. Keep role-specific effort in settings.
- This is a frontend change. Preserve IPC, routing, role defaults, permission and billing behavior.

## Alternatives

Keeping a modal launcher would still hide role assignments. Adding a separate sidebar page would split closely related model settings. A third top-level picker row would dilute the requested two choices.

## Acceptance criteria

### Observable main path

Open the two settings tabs, edit a provider or model, expand a role, assign it, fill the remaining roles, change global settings and save. Reopen and verify the assignments. Change manual effort directly, activate the scheduler, then pin a specific model and verify manual controls return.

### Boundary, failure, and compatibility matrix

- Verify no providers, missing roles, unsupported limits, restricted capabilities, long labels, pending or failed saves, unsaved edits across tabs and preserved manual settings.
- Verify keyboard tab navigation, menu focus, Escape and outside click behavior. Check light and dark layouts at desktop and narrow widths.

### Verification layers and explicit gaps

Run the settings, composer and chat tests, TypeScript checks, frontend build, formatting checks and browser checks with controlled IPC. Inspect real screenshots and measured overflow. Live provider calls are unnecessary for this UI change.

## Risks

Stale drafts could overwrite newer provider settings. Save against the current provider list and revalidate role references. Keep automatic routing independent of manual effort and Fast. Reuse the application's existing tabs, settings fields and menu primitives.

## Checklist

- [x] Verify direct manual effort access and automatic-mode isolation.
- [x] Verify both settings tabs, provider actions, scheduler editing and the direct setup path.
- [x] Verify layout and interactions in Chrome, run affected suites, update current documentation and audit both proposals.

## Result

The owner finalized the tabs as 模型 and 编排器 and kept model selection and effort on a single composer button. The manual effort control is reached through 模型 → 模型与思考 → 思考. Automatic operation keeps role effort separate.

模型 lists providers and models before the fallback chain. The editor preserves existing model prices without showing price controls or quotes. 编排器 expands roles inline, keeps the assignment and global settings in one draft, and validates current targets. Role descriptions were removed and list descriptions omit trailing full stops. The draft and the saved configuration follow provider and model renames.

The affected frontend suites passed 299 tests. The final naming check passed 57 related tests. With controlled IPC, Chrome verified direct entry, empty settings, drafts across tabs, model and provider renames, restricted effort, failed and pending saves, reload, and clearing the configuration. Settings at 360, 420, 920 and 1040 pixels had no horizontal overflow. Both TypeScript projects, the production build and formatting of the affected files passed.
