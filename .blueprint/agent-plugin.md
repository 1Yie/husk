+++
owns = []
forbidden_deps = ["agent-kernel"]
invariants = ["manifest 未声明的权限一律拒绝", "MCP 声明 sandboxed 或 permissions 时，启动前必须通过 SandboxBackend::wrap_spawn_sandboxed；禁止回退到裸宿主进程"]
+++

[Korei-ext](https://github.com/1Yie/korei-ext) 在 `korei-ext/crates/plugin` 维护 `agent-plugin`。

插件系统：manifest、MCP stdio 桥、WASM 运行时、hook 声明。

关键词：plugin manifest, mcp, json-rpc, wasm, hook command, capability declaration

## 职责
- 插件加载、能力声明校验、MCP 客户端。
- MCP 声明沙盒时使用显式 fs+network 能力门；none、仅资源隔离的 Job Object、不支持网络约束的 Landlock 均拒绝。
- 单个 hook 命令的拉起与 JSON 判决解析（hooks.rs）；WASM 运行时在 wasm feature 后。

## 不做
- 不编排 hook 链与回合生命周期（属于 kernel）。
- 不在本 tranche 引入 Code Mode 或重写旧的 MCP 域名 allowlist 行为。

## 对外契约
- hook 线协议：stdin 一份 JSON 载荷，stdout 一份 JSON 判决；失败降级为 continue。
- MCP 声明沙盒的能力不满足时在 spawn 前报错，不用 `Some(Command)` 作为约束证明。
