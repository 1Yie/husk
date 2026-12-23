<div align="center">

<img src="crates/app-tauri/icons/icon.png" alt="Husk" width="88" />

# Husk

[![Release](https://img.shields.io/github/v/tag/1Yie/husk?style=flat-square&label=release&color=2f6feb&sort=semver)](https://github.com/1Yie/husk/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/1Yie/husk/ci.yml?branch=main&style=flat-square&label=ci)](https://github.com/1Yie/husk/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT-3fb950?style=flat-square)](LICENSE)

</div>

Husk 是一个桌面端 AI 编程 Agent，用于在工作区中读写代码、执行命令与测试、操作侧栏浏览器及桌面应用。

## 安装

从 [Releases](https://github.com/1Yie/husk/releases) 下载安装包（构建配置见 [release.yml](.github/workflows/release.yml)）：

- macOS：Apple Silicon / Intel（`.dmg`，macOS 13.4+）
- Windows：x64 / ARM64（`.msi` / `.exe`）
- Linux：x64 / ARM64（`.deb` / `.rpm`，glibc 2.39+）

## 功能

- 三种会话模式：`build`、`plan`、`goal`
- 文件补丁、搜索、Shell、测试运行与 [Serena](https://github.com/oraios/serena) 符号操作
- 只读批处理、子代理委派，以及 macOS / Windows 上的 [Code Mode](crates/husk-host/README.md#code-mode-runtime)（QuickJS）
- OpenAI（Completions / Responses / Codex WebSocket）、Anthropic、Gemini 与兼容接口，支持降级链与[编排器](crates/husk-host/README.md#编排器)
- 原生 WebView [侧栏浏览器](crates/husk-host/README.md#侧栏浏览器)（共享标签页）与跨平台抓屏、桌面控制
- 五档权限策略（`deny > ask > allow`）、Shell AST 审计、环境变量过滤与 Linux `bwrap` 沙箱
- 按工作区独立的 JSONL 会话存储、上下文压缩与可选的[本地记忆](crates/agent-context/README.md#记忆的使用)
- 插件（`manifest.json`）、MCP（stdio）、本地命令 Hook（[SDK](sdks/README.md)）、`SKILL.md` 技能与自定义子代理

## 配置

配置文件位于 `~/.config/husk/config.toml`（也支持 `config.json`）：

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

目录约定：

- 配置与全局指令：`~/.config/husk/{config.toml,AGENTS.md}`
- 用户级扩展：`~/.config/husk/{plugins,mcp,agents}/`
- 项目级扩展与附件：`<workspace>/.husk/`
- 技能：`.agents/skills/`（兼容 `.claude/skills/`、`.pi/skills/`）
- 会话历史：`~/.local/share/husk/conversations/`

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
npm ci --prefix crates/app-tauri/frontend
cd crates/app-tauri && npm run dev:macos   # macOS 开发，签名并通过系统启动 Husk.app
cd crates/app-tauri && cargo tauri dev      # Vite 热更新（1420），macOS 可能把访问归给终端
cd crates/app-tauri && cargo tauri build    # 打包（dmg / msi / nsis / deb / rpm）
```

独立开发实例加 `-c tauri.dev.conf.json5`；仅前端开发在 `crates/app-tauri/frontend` 运行 `npx vite --config vite.harness.config.ts`。

<details>
<summary>macOS 桌面控制与系统通知</summary>

在 `crates/app-tauri` 下运行 `npm run dev:macos`。该命令构建本地签名的 `Husk.app`（`dev.husk.app`），再通过 Launch Services 打开它。它使用打包的前端，修改代码后请退出开发版并重新运行。只构建时使用 `npm run bundle:macos`。

`cargo tauri dev` 从终端直接运行调试二进制，macOS 可能把屏幕访问归给终端。验证权限时请先退出该实例。系统可能要求单独授权开发版 Husk，临时签名在重新构建后也可能需要重新授权。

</details>

测试：

```bash
nice -n 10 cargo test --locked
npm --prefix crates/app-tauri/frontend test
npm --prefix crates/app-tauri/frontend run check
./scripts/check-deps.sh
```

前端测试说明见 [TESTING.md](crates/app-tauri/frontend/TESTING.md)。

## 项目结构

内核与工具扩展位于独立仓库，`Cargo.toml` 锁定上游提交，本仓库可独立构建：

- [korei](https://github.com/1Yie/korei)：Agent 内核（`agent-kernel`、`agent-ipc`、`agent-tool`、`agent-llm-core`）
- [korei-ext](https://github.com/1Yie/korei-ext)：沙箱、Code Mode、桌面控制、插件与工具集

本地跨仓联调（不修改 `Cargo.toml` / `Cargo.lock`）：

```bash
./scripts/check-local-korei.sh ../korei --korei-ext ../korei-ext check --locked -p husk-host
```

| Crate | 说明 | 文档 |
| --- | --- | --- |
| `app-tauri` (`husk`) | Tauri 桌面后端与 React 前端 | [TESTING.md](crates/app-tauri/frontend/TESTING.md) |
| `husk-host` | 会话宿主、策略装配、编排器与 Code Mode | [README](crates/husk-host/README.md) |
| `agent-coding` | `build` / `plan` / `goal` 模式契约 | [README](crates/agent-coding/README.md) |
| `agent-context` | 文件树、Git 快照、改动追踪与本地记忆 | [README](crates/agent-context/README.md) |
| `agent-llm` | Provider 适配器、SSE / WebSocket 传输与密钥解析 | — |
| `agent-store` | JSONL 会话存储、分页索引与偏好 | [README](crates/agent-store/README.md) |
| `agent-browser` | 共享侧栏浏览器与页面驱动 | [README](crates/agent-browser/README.md) |
| `husk-terminal` | 内置终端与 PTY 管理 | — |

更多文档索引见 [docs/README.md](docs/README.md)。

## License

[MIT](LICENSE)
