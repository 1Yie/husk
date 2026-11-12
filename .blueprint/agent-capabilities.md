+++
owns = ["crates/agent-capabilities/**"]
forbidden_deps = ["agent-kernel", "agent-coding", "husk-host", "agent-tools-fs", "agent-tools-shell"]
+++

可选宿主能力适配器：把工作区、沙盒、桌面接到通用工具上下文上。

关键词：workspace ctx, sandbox ctx, live sandbox limits, desktop ctx, capability adapter, linked roots

## 职责
- `WorkspaceCtx`（root / resolve / resolve_read / cancel）与 `WorkspacePaths`（app paths / workspace state dir）。
- 关联根 `LinkedRoots` / `LinkedRoot { path, access }`：相对路径永远相对主根；读接受所有授权根，写只接受主根或 ReadWrite 根。
- 越界用 `ToolError::OutOfScope`；符号链接逃逸与只读根写入仍是各自错误。`suggest_root` 猜测适合授予的项目根。
- 关联根通过共享 Arc 热更新，子代理继承同一句柄。
- `SandboxCtx` / `SandboxSlot` / 静态 `SandboxLimitsSlot`；可选 `SandboxLimitsProviderSlot` 每次读取实时限额，优先于静态快照，经共享扩展槽继承。`install_sandbox_limits_provider` 是宿主注入入口，不引入 Husk 依赖。
- `DesktopCtx` / `DesktopSlot`；默认 features 为空。

## 不做
- 不依赖内核；内核给自己的 ToolCtx 实现外部 trait。
- 不决定开关、限额、挂载或关联根策略；不读取 Husk 偏好。

## 对外契约
- 能力由 trait + 扩展槽提供；保留 `SandboxLimitsSlot(pub SandboxLimits)` 和 `with_sandbox_limits` 静态 API。
- 真实实现位于关联仓库 korei-ext/crates/agent-capabilities；本节点 owns 保留抽取前概念路径，不声称已验证跨仓库所有权。
- `WorkspaceCtx::roots()` 提供审计和挂载使用的根快照。
