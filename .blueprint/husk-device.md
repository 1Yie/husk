+++
owns = ["crates/device/**", "crates/browser/**"]
forbidden_deps = ["tauri*", "agent-kernel", "husk-host", "husk-store", "husk-llm", "husk-context"]
invariants = ["原生回合只持有当前窗口的设备能力", "浏览器与电脑授权不可互换", "取消或失效后不得派发下一步操作"]
+++

# 原生设备与浏览器

[设备库](../crates/device/src/lib.rs)提供前台设备的工具目录、操作范围和原生实现。[浏览器库](../crates/browser/README.md)维护页面协议、快照引用和操作序列。两个库均由 Husk 维护。

- [Core](husk-core.md) 验证调用目标、设备开关、回合和授权。[宿主通道](../crates/host/src/device.rs)只向本次授权的窗口交付调用，处理结果、取消与撤权。
- [桌面进程](tauri-backend.md)持有 [NativeTurn](../crates/device/src/native.rs)。它只使用当前工作区和本次获准的原生能力。主窗口只领取通过会话权限检查的操作，取消状态在执行前和步骤之间生效。
- [目标判断](../crates/device/src/control.rs)仅识别显式设备命令。普通前台消息由[窗口服务](../apps/core/src/service/shell/device.rs)提供可用工具，第一次获准调用时经该窗口独有的事件连接交付一次性凭据，并锁定本轮环境。浏览器操作只能借用当前会话的已绑定页面，[Tauri 驱动](../apps/desktop/backend/ipc/browser/native.rs)持有 WebView。电脑操作通过 [桌面输入模块](../crates/device/src/desktop.rs)调用 Korei-ext 的 [agent-computer](agent-computer.md) 和 [agent-tools-computer](agent-tools-computer.md)。
- [结果分片](../crates/device/src/output.rs)与[宿主接收校验](../crates/host/src/device/transfer.rs)分别处理输出和接收。授权撤销后丢弃未发布的结果。

使用方式见[原生设备](../apps/core/README.md#原生设备)。验证入口见[浏览器测试](../crates/browser/README.md#验证)。
