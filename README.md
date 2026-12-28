<div align="center">

<img src="apps/desktop/icons/icon.png" alt="Husk" width="88" />

# Husk

[![Release](https://img.shields.io/github/v/tag/1Yie/husk?style=flat-square&label=release&color=2f6feb&sort=semver)](https://github.com/1Yie/husk/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/1Yie/husk/ci.yml?branch=main&style=flat-square&label=ci)](https://github.com/1Yie/husk/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT-3fb950?style=flat-square)](LICENSE)

</div>

Husk 是一个桌面端 AI 编程 Agent，用于在工作区中读写代码、执行命令与测试、操作侧栏浏览器及桌面应用。

开发版、正式版和编辑器默认共用一个 [Husk Core Daemon](apps/core/README.md) 和用户主目录下的一份 `~/.husk` 资料。窗口可以各自选择工作区和会话，Zed 发起的对话也会出现在对应工作区。升级前请先关闭旧版 Husk 和旧的编辑器进程，阅读[首次迁移与恢复](apps/core/README.md#首次迁移与恢复)。

## 安装

从 [Releases](https://github.com/1Yie/husk/releases) 下载安装包（构建配置见 [release.yml](.github/workflows/release.yml)）：

- macOS：Apple Silicon / Intel（`.dmg`，macOS 13.4+）
- Windows：x64 / ARM64（`.msi` / `.exe`）
- Linux：x64 / ARM64（`.deb` / `.rpm`，glibc 2.39+）

## 功能

- 三种会话模式：`build`、`plan`、`goal`
- 文件补丁、搜索、Shell、测试运行与 [Serena](https://github.com/oraios/serena) 符号操作
- 只读批处理、子代理委派，以及具备隔离条件时的 [Code Mode](crates/host/README.md#code-mode-runtime)（QuickJS）
- OpenAI（Completions / Responses / Codex WebSocket）、Anthropic、Gemini 与兼容接口，支持降级链与[编排器](crates/host/README.md#编排器)
- 原生 WebView [侧栏浏览器](crates/host/README.md#侧栏浏览器)（共享标签页）与跨平台抓屏、桌面控制
- 六档权限策略（`deny > ask > allow`）、Shell AST 审计、环境变量过滤与 Linux `bwrap` 沙箱
- 按工作区独立的 JSONL 会话存储、上下文压缩与可选的[本地记忆](crates/context/README.md#记忆的使用)
- 插件（`manifest.json`）、MCP（stdio 和 HTTP）、WASM、本地命令 Hook（[SDK](sdks/README.md)）、`SKILL.md` 技能与自定义子代理

## 配置

在「设置 → 模型」选择提供商，或直接编辑 **`~/.husk/config.toml`**。macOS、Linux 和 Windows 都使用用户主目录下的 `.husk`，Windows 上对应 `%USERPROFILE%\.husk\config.toml`。没有 TOML 文件时，Husk 也能读取同目录的 `config.json`。

开发版、正式版和默认 ACP 共用这份模型配置。在任一版本修改提供商或密钥，其他版本也会读到更改。下面是最小示例。

```toml
active_provider = "deepseek"
active_model    = "deepseek-chat"
# fallback_chain = ["backup"]

[providers.deepseek]
kind     = "openai_completions"   # openai_completions | openai_responses | openai_codex_responses | anthropic | gemini
base_url = "https://api.deepseek.com"
api_key  = "env:DEEPSEEK_API_KEY" # 或 keyring:<service>/<account>

[[providers.deepseek.models]]
id             = "deepseek-chat"
name           = "DeepSeek Chat"
reasoning      = true
input          = ["text"]         # 多模态：["text", "image"]
context_window = 128000
```

全局指令、扩展、历史和记忆都保存在[同一个资料目录](apps/core/README.md#资料目录)。项目级扩展与附件由所有版本共用，位于项目下的 `.husk/`。技能也可放在 `.agents/skills/`，兼容 `.claude/skills/`、`.pi/skills/`。

## 开发与构建

环境要求：Rust stable、Node.js 24、Tauri CLI 2（`cargo install tauri-cli --version "^2"`），Linux 可选安装 `bwrap`。

<details>
<summary>Linux 系统依赖（Ubuntu / Debian）</summary>

```bash
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
  librsvg2-dev libdbus-1-dev libssl-dev patchelf rpm \
  libgtk-layer-shell-dev
```

</details>

```bash
npm ci --prefix apps/desktop/frontend
cd apps/desktop && npm run dev:macos   # macOS 开发，签名并通过系统启动 Husk.app
cd apps/desktop && nice -n 10 cargo tauri dev      # Vite 热更新（1420），macOS 可能把访问归给终端
cd apps/desktop && nice -n 10 cargo tauri build    # 打包（dmg / msi / nsis / deb / rpm）
```

使用开发应用标识时加 `-c tauri.dev.conf.json5`。仅前端开发在 `apps/desktop/frontend` 运行 `npx vite --config vite.harness.config.ts`。

任一客户端都能先启动 Core。调试版默认连接同一用户已运行的 Core，改动设置或删除会话也会影响正式版。

<details>
<summary>macOS 桌面控制与系统通知</summary>

在 `apps/desktop` 下运行 `npm run dev:macos`。该命令构建本地签名的 `Husk.app`（`dev.husk.app`），再通过 Launch Services 打开它。它使用打包的前端，修改代码后请退出开发版并重新运行。只构建时使用 `npm run bundle:macos`。

`cargo tauri dev` 从终端直接运行调试二进制，macOS 可能把屏幕访问归给终端。验证权限时请先退出该实例。系统可能要求单独授权开发版 Husk，临时签名在重新构建后也可能需要重新授权。

</details>

测试：

```bash
nice -n 10 cargo test --locked
npm --prefix apps/desktop/frontend test
npm --prefix apps/desktop/frontend run check
./scripts/check-deps.sh
```

前端测试说明见 [TESTING.md](apps/desktop/frontend/TESTING.md)。

## 在编辑器里使用 Husk ACP Server

先在 Husk 中[配置模型](#配置)。从旧版升级时请先查看[首次迁移与恢复](apps/core/README.md#首次迁移与恢复)。编辑器通过标准输入输出使用 ACP v1，适配器会连接或启动本机 Core，无需保持桌面打开。

安装包内的 `husk-acp` 和 `husk-core` 位于同一目录。macOS 安装版默认使用 `/Applications/Husk.app/Contents/MacOS/husk-acp`。开发时按[完整构建说明](apps/core/README.md#运行)同时生成 Core、ACP 和 Worker，Linux 还需要沙箱启动器。这样即使由编辑器先启动 Core，后续桌面会话也能找到 Worker。

以 [Zed 自定义 Agent](https://zed.dev/docs/ai/external-agents) 为例，将以下配置合并到用户设置，替换程序和项目的绝对路径。

```json
{
  "agent_servers": {
    "Husk": {
      "type": "custom",
      "command": "/path/to/husk/target/debug/husk-acp",
      "args": ["--workspace", "/path/to/project"]
    }
  }
}
```

在 Zed 打开同一个项目，选择 Husk 新建对话。如果客户端从项目根目录启动进程，可省略 `--workspace`。`--core-workspace` 是同义参数。每个编辑器连接只接受一个目录，拒绝附加工作区。

示例中的调试版 ACP 与正式版桌面默认连接同一个 Core。若只允许连接已有进程，可将 `args` 改为 `["--connect-stable", "/path/to/project"]`。Core 未启动或不兼容时会报错。使用 `--config-dir DIR` 可指定[独立资料目录](apps/core/README.md#资料目录)。

- 支持多轮对话、流式文本、资源链接、切换模型、取消及关闭会话。资源链接仅作为引用传给模型。切换提供商后，后续请求会将会话历史发给新提供商。
- Plan 只开放读取、列目录和搜索。Build 另提供补丁和前台命令。仅在文件与网络隔离都可用时开放命令。默认逐次审批写入、命令和 MCP 调用，请只使用可信客户端。
- 编辑器的 stdio MCP 需要[单独授权](apps/core/README.md#编辑器授权)。默认不会加载桌面插件。
- 在客户端的会话配置中选择权限模式（Default、Read Only、Accept Edits、Auto、Don't Ask、Full Access）。自动模式仍会对高风险或未知操作请求审批，不询问模式会拒绝需要审批的调用。Plan 始终只读。Thinking 按模型的 `thinkingLevelMap` 提供等级，Speed 按 `fastMode` 和 `ultraFastMode` 提供加速选项。切换模型后只保留受支持的设置。
- 保存首轮后，在同一份资料的同一工作区可看到带 `[ACP]` 前缀的会话。编辑器持有时桌面只读，关闭编辑器会话后可在桌面续写。桌面接手时重新计算权限。个人记忆、关联目录、浏览器和桌面设备控制都不会授给编辑器。
- 暂不支持从 ACP 客户端恢复历史会话、图片输入、远程 MCP 和后台服务。

运行 `nice -n 10 cargo test --locked -p husk-acp-server` 检查授权规则。构建后运行 `python3 apps/acp/tests/stdio.py target/debug/husk-acp`，通过本机模拟模型验证协议和工具调用。具备沙箱能力时可追加 `--mcp` 测试 MCP 和命令执行。

## 项目结构

`apps/` 下的 desktop、core、acp、worker 各自生成一个可执行文件。`crates/` 放共用库。包名统一使用 `husk-` 前缀，命令名和产品版本由 [Cargo 工作区](Cargo.toml) 和各入口清单定义。桌面和 ACP 通过本地 IPC 连接 Core。

Husk 与两个配套仓库通过固定的 Git 提交协同构建。使用本地代码联调时，按下方命令传入仓库路径。

- [korei](https://github.com/1Yie/korei)：Agent 内核（`agent-kernel`、`agent-ipc`、`agent-tool`、`agent-llm-core`）
- [korei-ext](https://github.com/1Yie/korei-ext)：沙箱、Code Mode、桌面控制、插件与工具集

本地跨仓联调（不修改 `Cargo.toml` / `Cargo.lock`）：

```bash
./scripts/check-local-korei.sh ../korei --korei-ext ../korei-ext check --locked -p husk-host
```

| Crate | 说明 | 文档 |
| --- | --- | --- |
| `husk-core` | 本地服务、存储所有权、工作区与升级排空 | [运行与恢复](apps/core/README.md) |
| `husk-ipc`、`husk-private-fs` | 本地连接、协议协商与私有文件校验 | [边界设计](.blueprint/husk-core.md) |
| `husk-acp`、`husk-acp-server` | 编辑器标准输入输出适配器与 Core 内的 ACP 服务 | [Zed 接入](#在编辑器里使用-husk-acp-server) |
| `husk-desktop` (`husk`) | Tauri 桌面后端与 React 前端 | [TESTING.md](apps/desktop/frontend/TESTING.md) |
| `husk-worker` (`husk-code-mode-worker`) | 隔离的 Code Mode 进程 | [入口](apps/worker/src/main.rs) |
| `husk-device` | 原生设备操作、前台授权和停止控制 | [设备与浏览器](.blueprint/husk-device.md) |
| `husk-host` | 会话宿主、策略装配、编排器与 Code Mode | [README](crates/host/README.md) |
| `husk-coding` | `build` / `plan` / `goal` 模式契约 | [README](crates/coding/README.md) |
| `husk-context` | 文件树、Git 快照、改动追踪与本地记忆 | [README](crates/context/README.md) |
| `husk-llm` | Provider 适配器、SSE / WebSocket 传输与密钥解析 | — |
| `husk-store` | JSONL 会话存储、分页索引与偏好 | [README](crates/store/README.md) |
| `husk-browser` | 共享侧栏浏览器与页面驱动 | [README](crates/browser/README.md) |
| `husk-terminal` | 内置终端与 PTY 管理 | — |

更多文档索引见 [docs/README.md](docs/README.md)。

## License

[MIT](LICENSE)
