# Sidebar Primary Navigation & Automations

Accepted: 2026-12-30

## Summary

- **Sidebar navigation**: Added `新对话`, `自动任务`, and `插件` to the top of the build-mode session sidebar above the existing `会话` (global pins + recent 6) block and `项目` tree. `新对话` falls back to picking a project when no workspace is active; `插件` opens Settings directly on the `plugins` tab via `SettingsTarget`; `自动任务` opens a `.settings-layout` overlay included in `workspaceCovered` so macOS native sidebar glass masks properly.
- **Schedule engine (`husk-host::automations`)**: Reuses `jiff = "1.1"` for timezone-aware `at`, `every`, and 5-field `cron` schedules, DST gap handling, Vixie DOM/DOW semantics, `misfire` (`skip` default / `run_latest`), and validation (default `dontAsk`, restricted to `dontAsk` / `acceptEdits` / `auto`).
- **Core daemon store & scheduler (`husk-core`)**: Persists task definitions atomically to `~/.husk/data/automations/tasks.json` and append-only execution logs to `runs.jsonl`. Unfinished runs from prior generations are marked `interrupted` on restart without replay. Active enabled tasks keep the default Core daemon alive past its 90s idle exit (while still yielding on `executable_replaced()` when idle). Scheduled runs allocate an isolated session (`attach(None)`) with no window owner and no device capabilities, enforce per-task single concurrency and timeout cancellation, auto-pause after consecutive failures, and emit `control: "automations"` updates/notifications.

## Verification

- Host schedule engine unit tests (`jiff` timezone, weekday/Sunday alias, leap year, Vixie DOM/DOW, DST spring-forward, misfire policies, input validation).
- Core store unit tests (persistence, keep-alive, restart recovery to `interrupted`, corrupt file write guard).
- Frontend unit tests for sidebar navigation and `AutomationsPage`, plus `typecheck`, Prettier check, and `scripts/check-deps.sh`.
