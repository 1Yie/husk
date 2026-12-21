# Initial onboarding for Husk desktop

Accepted: 2026-12-21

## Problem

A fresh Husk installation opens into an empty welcome view with no model configured (`model_info.configured == false`). Users only discover that a provider is required after creating a workspace and inspecting the composer's model picker, where adding an API opens a full low-level provider dialog with no vendor presets, no connectivity verification, and no introduction to Husk's modes, permission levels, or sandbox boundaries.

## Proposal

Add a 3-step initial onboarding overlay for fresh desktop installs, backed by host-level state in `husk-host` and a real-wire provider connectivity probe in `agent-llm`, reusing Husk's existing settings shell, cards, form controls, theme previews, permission options, and config persistence path.

### User flow

- **Trigger (`get_onboarding_state`)**: Auto-open only when onboarding status is `pending`, no model is configured, no `config.toml`/`config.json` exists with providers or parse errors, and no recent or known workspaces exist. Existing installs upgrading never see the overlay automatically.
- **Stage 0 — 全屏欢迎页 (`GradientASCII`)**: Render React Bits' WebGL2 `GradientASCII` full-screen edge-to-edge (synced to `.dark` and `prefers-reduced-motion`) behind a minimal `motion/react`-animated welcome hero (icon + `Husk` + `欢迎使用` + `开始配置`), with no header title bar or sidebar.
- **Step 1 → 3 — 具体配置**: Clicking「开始配置」unmounts the full-screen welcome layer and `GradientASCII`, revealing Husk's standard `.settings-layout` framed glass shell, 240px sidebar rail, and a unified pinned bottom navigation bar across three clean steps:
  - **Step 1 — 外观主题**: Reuse the appearance pane's live `ThemePreview` + `SettingsCards` for `system` / `light` / `dark`.
  - **Step 2 — 配置模型**: Share provider presets (`OpenAI`, `Anthropic`, `Google Gemini`, `自定义 / 兼容端点`) with `ModelPane`, scoping protocol choices to each preset's compatible endpoints. Reuse `ApiKeyInput`, `SettingSelect`, `Field`, `Input`, and `save_app_config`. Add an optional non-blocking「测试连接」action backed by `test_provider_config`. If providers already exist (e.g. when re-opened manually), show current status and allow keeping existing config or adding another provider. If `config.toml` has a `load_error`, display the error and disable writes.
  - **Step 3 — 安全与开始**: Reuse `SettingsCards` + `availableModes` for the full list of supported permission modes, reuse `SettingRow` + `Switch` + `getSandboxInfo` for sandbox status, and finish into either「打开项目文件夹」(existing `CreateWorkspaceDialog`),「进入工作模式」(`office_root`), or returning to the main view.
- **Skip, fallback, and re-entry**:
  - Skipping at any point records `status = "skipped"` and never auto-opens again.
  - When `!model_info.configured`, `WorkspaceWelcome` shows a compact card linking directly to onboarding Step 2 or model settings, disappearing automatically once a model is saved.
  - `设置 → 关于` adds a「初始引导」row to reopen the overlay manually without overwriting existing configuration.

### Architecture and boundaries

- `husk-host::prefs`: Store `OnboardingState { status, version }` in a dedicated global row (`"onboarding"`) separate from `DefaultPreferences`. Compute `should_auto_show_onboarding` from persisted state plus existing install signals.
- `agent-llm::probe`: Add `probe_provider(&ProviderConfig, model_id, timeout)` using `RigProvider` with a dedicated short-timeout `reqwest::Client` (`connect_timeout = 8s`, `timeout = 15s`), sending a minimal prompt (`max_tokens = 32`, no tools, no observer) and stopping on the first valid stream chunk or terminal completion. Redact resolved secrets from all returned error messages.
- `app-tauri` backend (`ipc/sessions.rs`): Add `get_onboarding_state`, `set_onboarding_state`, and `test_provider_config`. Run `test_provider_config` asynchronously off the `SessionManager` mutex and unmask stored keys when testing a saved masked provider.
- `app-tauri` frontend: Reuse `.settings-layout`, `framedShell`, `WindowControls`, `SidebarScroll`, `SettingsSection`, `SettingsCards`, `KvList`, `SettingRow`, `ItemRow`, `ItemIcon`, `Field`, `ApiKeyInput`, and shared `ThemePreview` / `presets.ts` / `sandbox-status.ts`. Include `onboardingOpen` in `ChatPage`'s `workspaceCovered` and defer `useStartupUpdateCheck` while onboarding is open.

## Alternatives

- **Embedded checklist only in `WorkspaceWelcome`**: Zero interruption, but leaves no room for guided provider presets/testing and disappears as soon as a user enters a workspace.
- **Full-screen mandatory wizard**: Forces model entry before exploring the UI and blocks offline users or users inspecting Husk first.

## Acceptance criteria

### Observable main path

- On a clean install (no config, no workspaces, pending state), onboarding opens automatically after boot settles; theme changes apply immediately; selecting a preset fills `kind`/`base_url`, testing connection displays latency or sanitized error, saving writes `config.toml`, sets active model, reloads `SessionManager`, and completes Step 3 into workspace creation or office mode.
- Skipping records `skipped`; reopening never auto-shows the overlay, and `WorkspaceWelcome` displays the unconfigured-model prompt until a model is added.
- Re-opening from `设置 → 关于` works without clearing or overwriting existing providers or preferences.

### Boundary, failure, and compatibility matrix

- Existing installs with any `config.toml`/`config.json` or existing workspace never auto-open onboarding.
- Malformed `config.toml` (`load_error`) disables saving in Step 2 and surfaces the parse error.
- Re-opening onboarding and adding a provider with an existing name avoids case-insensitive collision and preserves existing providers, `fallback_chain`, and `orch`.
- Switching presets or editing fields cancels/ignores in-flight connection probes; error responses never expose resolved API keys.
- Overlay respects macOS `framedShell` / glass (`data-sidebar-glass`), hides native browser subviews (`workspaceCovered`), suppresses global chat shortcuts, works in light/dark themes, and passes `check:colors`.

## Risks

- Hard-coding stale model lists in presets could mislead users; keep model ID free-text with optional editable suggestions rather than a closed select.
- Holding the kernel mutex during network probes would freeze event forwarding; `test_provider_config` must stay strictly off-lock.

## Checklist

- [x] Add `OnboardingState` persistence and `should_show` logic with unit tests in `husk-host`.
- [x] Add `probe_provider` with mock HTTP server tests and secret-redaction checks in `agent-llm`.
- [x] Add `get_onboarding_state`, `set_onboarding_state`, and `test_provider_config` IPC ops + tests in `app-tauri`.
- [x] Extract shared `ThemePreview`, provider `presets.ts`, and `sandbox-status.ts`, and implement onboarding overlay + `WorkspaceWelcome` banner + `AboutSettings` re-entry reusing existing components.
- [x] Run Rust tests, frontend typecheck + tests + build + `check:colors` + `format:check`, and update docs.

## Result

Implemented the 3-step onboarding overlay (`features/onboarding/`), shared appearance/model/sandbox UI modules, host onboarding state (`husk-host::prefs`), real-wire provider probe (`agent-llm::probe`), and Tauri IPC (`get_onboarding_state`, `set_onboarding_state`, off-lock async `test_provider_config`).

Verification:
- Rust: `agent-llm` (`probe`, 5/5 passed), `husk-host` (`prefs::tests`, 12/12 passed), `husk` (`ipc::sessions::tests`, 34/34 passed).
- Frontend: `typecheck` passed, `check:colors` passed (`385 files scanned`), `format:check` passed on all touched files, production `build` passed, and Vitest passed all 8 new onboarding tests (`onboarding.test.tsx` + `app-onboarding.test.tsx`) plus all 141 passing suites (2 pre-existing unrelated failures in dirty working tree: `browser.test.tsx` and `dock-visibility.test.tsx`).
