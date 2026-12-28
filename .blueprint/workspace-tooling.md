+++
owns = ["Cargo.toml", "Cargo.lock", ".cargo/**", ".github/workflows/**", "scripts/**", "docs/**"]
forbidden_deps = ["agent-kernel", "husk-coding", "husk-host"]
+++
# 构建工具与工程文档

## 工程结构

[工作区清单](../Cargo.toml)集中声明内部库路径和外部依赖。目录使用职责名，Husk 自有 Cargo 包使用 `husk-*`。四个应用、`husk-ipc` 和 `husk-acp-server` 继承 `workspace.package.version`。[协议版本与存储格式](../crates/ipc/src/protocol.rs)独立演进。

| 入口 | Cargo 包 | 可执行文件 | 主要依赖与职责 |
| --- | --- | --- | --- |
| [apps/desktop](../apps/desktop/Cargo.toml) | `husk-desktop` | `husk` | [桌面端](tauri-backend.md)通过 `husk-ipc` 连接 Core，管理窗口、原生设备与终端 |
| [apps/core](../apps/core/Cargo.toml) | `husk-core` | `husk-core` | [Core](husk-core.md)协调存储、工作区与升级，装配 [husk-host](husk-host.md) 和 [husk-acp-server](../crates/acp/) |
| [apps/acp](../apps/acp/Cargo.toml) | `husk-acp` | `husk-acp` | 用 `husk-ipc` 把编辑器的标准输入输出接到 Core |
| [apps/worker](../apps/worker/Cargo.toml) | `husk-worker` | `husk-code-mode-worker` | 运行 Korei-ext 的 `agent-code-mode`，由宿主按[隔离规则](../apps/core/README.md#worker-隔离)部署 |

[crates/ipc](../crates/ipc/) 负责 Husk 进程间协议。[crates/device](../crates/device/) 提供原生回合和页面操作，[crates/host](../crates/host/) 在 Core 内管理会话与授权。[crates/private-fs](../crates/private-fs/) 统一校验私有目录和文件。

[Korei](https://github.com/1Yie/korei) 的内核库位于独立仓库的 `crates/{kernel,ipc,llm-core,tool,testkit}`。[Korei-ext](https://github.com/1Yie/korei-ext) 的能力库和工具使用 `crates/{capabilities,code-mode,computer,paths,plugin,sandbox,skills}` 和 `crates/tools-*`。两个仓库的 Cargo 依赖名均保留 `agent-*`。例如 `agent-ipc` 定义内核事件，`husk-ipc` 定义进程间命令和连接。

三个仓库分别在根清单的 `[workspace.dependencies]` 声明内部依赖路径。配套模块的设计说明记录 Husk 的集成约束，`owns` 只列本仓文件。

Husk 通过 Git 修订和根锁文件固定两个仓库的版本。Linux 打包从同一依赖图构建 `agent-sandbox-launcher`，并与 Worker 一起分发。内核与扩展测试在各自仓库运行，Husk 验证进程间通信、设备接入和真实 Worker 隔离。运行 `scripts/check-local-korei.sh ../korei --korei-ext ../korei-ext` 可在临时工作区联调，不改动正式依赖。

## 构建与验证

- [依赖检查](../scripts/check-deps.sh)核对内核和扩展的锁定修订，以及各工作区包的依赖边界。
- [本地联调](../scripts/check-local-korei.sh)只在临时副本中覆盖显式选择的本地仓库，参数见[构建说明](../README.md#项目结构)。
- [桌面打包](../apps/desktop/package.json)调用 [prepare-core-bundle.mjs](../scripts/prepare-core-bundle.mjs) 准备配套程序。macOS 的 Rust 构建脚本引用 [macos-link-runtime.rs](../scripts/macos-link-runtime.rs)。
- [Unix 检查](../scripts/check-unix-core.sh)和 [Windows 原生检查](../scripts/check-windows-core.ps1)覆盖各自平台的启动、协议及恢复流程。执行条件和验收结果见[迁移验收](../docs/goals/husk-core-daemon.md)。
- 文档位置和分类由[文档索引](../docs/README.md)说明。

## 不做
- 运行时的资料所有权、升级协议和会话调度由 [Husk Core](husk-core.md) 实现。构建脚本不负责在线迁移用户资料。
