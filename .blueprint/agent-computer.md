+++
owns = ["vendor/korei-ext/computer/**"]
forbidden_deps = ["agent-kernel"]
+++

[Korei-ext](https://github.com/1Yie/korei-ext) 在 `korei-ext/crates/computer` 维护 `agent-computer`。Husk 独立构建使用[同步副本](../vendor/korei-ext/computer/)，详见[依赖说明](workspace-tooling.md#工程结构)。

桌面操作后端：截图与合成输入（X11 / macOS / Windows）。

关键词：screenshot, mouse, keyboard, desktop control, computer use, x11

## 职责
- `DesktopBackend`：截图、点击/拖拽/滚动、键入、启动应用
- 平台检测与回退（`none` 后端显式报错，不静默成功）

## 不做
- 权限策略由 `husk-coding` 和内核执行，当前回合与窗口授权由 Core 和桌面协同核验。

## 对外契约
- `DesktopBackend` trait；截图落盘并返回元数据，长边缩放且从不放大
