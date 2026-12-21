<div align="center">

<img src="crates/app-tauri/icons/icon.png" alt="Husk" width="112" />

# Husk

![version](https://img.shields.io/github/v/tag/1Yie/husk?style=flat-square&label=version&color=2f6feb&sort=semver)
![rust](https://img.shields.io/badge/rust-stable-dea584?style=flat-square&logo=rust&logoColor=white)
![tauri](https://img.shields.io/badge/tauri-2-24c8db?style=flat-square&logo=tauri&logoColor=white)
![platform](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-6e7681?style=flat-square)
![license](https://img.shields.io/badge/license-MIT-3fb950?style=flat-square)

</div>

---

## 简介

Husk 是一个在本机运行的编码 Agent。它能读代码、改代码、跑测试、查资料。写操作遵循会话权限与审批规则。普通命令是否隔离取决于沙箱设置和可用后端。

编排逻辑在与界面无关的 Rust 宿主和内核中运行。当前工作区维护 Tauri 桌面端，CLI 和 TUI 属于本地客户端，已从共享构建中排除。


## 特性

### 三种模式，共用一套工具注册表

| 模式 | 可用工具 | 回合何时结束 |
| --- | --- | --- |
| 构建 build | 完整工具集，可读写、可执行 | 模型不再调用工具 |
| 计划 plan | 只读工具加 `submit_plan` | 同上 |
| 目标 goal | 完整工具集加 `goal_complete` / `goal_blocked` | 模型声明目标达成或受阻 |

计划模式会生成结构化的方案卡，包含步骤、涉及文件、验证方式和风险。

### 内置工具

文件与检索类工具有 `smart_read`、`list_dir`、`smart_grep`、`fuzzy_patch`、`apply_patch`、`bash`、`smart_test_runner`、`web_fetch`。

编排类工具有 `batch_execute`（批量执行观察类调用，一次最多 16 个）、`delegate`（子代理）、`todo`、`ask_question`、`skill`，以及 `serena`。`serena` 接入了 [Serena](https://github.com/oraios/serena)，提供 `find_symbol`、`replace_symbol_body`、`rename_symbol` 等符号级操作。

### 侧栏浏览器

桌面端使用原生 WebView，用户和智能体在同一组标签页中操作。开启网页访问后，已有会话从下一次用户任务开始提供网页工具，计划模式和子代理不提供这些工具。关闭访问会停止当前网页任务。浏览器核心和宿主回归分别见 [agent-browser](crates/agent-browser/) 与 [会话一致性测试](crates/husk-host/tests/session_consistency.rs)。

### 桌面操作（computer use）

`screenshot` 只读抓屏，默认无需逐次确认，截图可能包含其他应用的内容。支持图片输入的模型会收到 PNG。每轮结束时，Husk 只清理本会话暂存的桌面截图。

`computer` 支持点击、拖拽、输入、按键、滚动、等待、读取光标和启动应用。同一个 Husk 进程内，每轮首次执行 `computer` 时取得桌面独占权，直到回合结束。桌面端会先显示带停止按钮的悬浮窗。点击停止会撤销本轮授权并取消对应回合。

- 模型使用最近一张截图的 `image` 坐标。后端换算到 `display` 坐标，macOS 按主屏逻辑点计算。
- 图片回传：截图会随工具消息进入下一轮请求。Anthropic 的 `tool_result` 自带 image 块。Chat Completions、Responses、Gemini 三种协议的 tool 输出只接受文本，所以截图改为放进紧随其后的一条合成 user 消息里。模型没有声明支持 `image` 输入时，只返回文件路径。
- `default`、`acceptEdits` 和 `auto` 默认询问。选择“本轮允许”后无需逐次确认，启动应用仍要单独批准。切换权限模式或回合结束会撤销临时授权。`dontAsk` 默认拒绝，`bypassPermissions` 自动批准，显式禁止规则仍生效。
- 计划模式和子代理只提供 `screenshot`。主代理每轮最多执行 60 次 `computer`。桌面输入和应用启动直接作用于真实桌面，不受文件系统沙箱隔离。
- macOS 截图需要录屏权限，键鼠输入需要辅助功能权限。Windows 使用 GDI 和 SendInput。X11 需要 `xdotool` 及 `scrot`、ImageMagick `import` 或 `spectacle`。Wayland 需要支持 libei 的远程桌面门户和 `spectacle`，不能读取光标位置。截图长边最多 1568 像素。

### 子代理

`delegate` 会启动一个上下文干净的新 Agent。它和主 Agent 共享工作区，但没有 `delegate` 工具。

- 单个任务默认可写，加上 `readonly: true` 后只读。
- 同时派发 2 到 3 个并行任务时，一律只读。
- 子代理遵循父作用域的取消信号、期限和宿主配置的调用上限。单次 `codemode` 调用另有执行时限。
- 自定义子代理写成 `<name>.md`，放在 `.husk/agents/` 或 `~/.config/husk/agents/`，也兼容 `.agents/agents/` 和 `.claude/agents/`。内置了 `review`、`test`、`ui-design` 三个。

### 模型接入

支持 `openai_compat`、`openai_responses`、`anthropic`、`gemini` 四种适配器。可以并列配置多个 provider，并用 `fallback_chain` 设置降级顺序。

- 密钥可以写成 `env:VAR` 或 `keyring:<service>/<account>`。
- 请求体和日志会做脱敏。
- 内置 SSE 空闲超时、指数退避重试、doom loop 检测和流中断续写。

### 上下文与持久化

- 上下文用到约 80% 时自动压缩，前面的内容会被压成一条 `NOTE`。压缩检查点设在每个回合开始时，以及每两个工具轮之间。界面会显示压缩卡片，也可以用 `/compact` 手动触发。
- 会话按工作区保存为独立 JSONL 文件，多个窗口可同时访问。历史按消息追加，通过独立索引按页读取，只有写入同一会话时才短暂加锁，不持有全局数据库锁。
- 旧 redb `sessions.db` 和 JSONL 记录首次启动时从校验过的副本导入，原文件保留，不要求关闭占用旧库的进程。
- `husk --new-window` 打开独立窗口和新会话；开发窗口启动时不会结束已有窗口。两个窗口同时修改同一会话时，较旧的历史提交会被拒绝，避免覆盖另一个窗口的记录。
- 粘贴到输入框的图片会存到 `<workspace>/.husk/attachments/`。

### 权限与沙箱

权限分五档，从宽到严依次为 `bypassPermissions`、`auto`、`acceptEdits`、`default`、`dontAsk`。规则优先级为 `deny > ask > allow`。

普通命令的沙箱开关在新配置下默认关闭，旧配置沿用迁移后的设置。编程会话在隔离运行时可用时默认增加 `codemode` 工具。Office 和缺少运行时的会话仍可直接调用普通工具。切换模式会保留会话偏好。

`bash` 和测试运行器通过 `SandboxBackend` 执行。具体隔离能力由平台和后端决定。

- 环境变量走白名单，`*_KEY`、`*_TOKEN`、`*_SECRET` 一律拦截。
- 设有资源上限，超时后会清理整个进程树。
- 命令会解析成 shell AST 并分级审计，分为关键、提权、网络变更、越界四类。

### 扩展：插件、MCP、Hook、技能

插件就是一个 `manifest.json`，可以提供 `tools`、`context_providers`、`commands`、`hooks` 四类能力。

- MCP 使用 stdio 上的 JSON-RPC 2.0 客户端，支持 `tools/list_changed` 热重载。
- Hook 是本地命令，有 `on_user_input`、`before_tool_execute`、`after_tool_execute`、`on_state_transition` 四个事件，`sdks/` 里有 Python 和 TypeScript 的 SDK。
- 技能是 `SKILL.md` 文件，放在 `.agents/skills/`，也兼容 `.claude/skills/` 和 `.pi/skills/`。在对话中用 `/name` 或 `$name` 调用。

## 架构

Husk 在 `husk-host` 装配会话、执行策略和工作区视图，在 `agent-coding` 定义编程、计划和目标契约。`agent-context` 负责上下文、写入追踪与记忆，`agent-store` 负责历史、执行审计与发布记录。

```text
Tauri → SessionManager → SessionActor → Engine ↔ agent-llm
                                          ├─ 普通工具 → 调用网关
                                          └─ codemode → QuickJS → 同一调用网关
```

模型选择器显示执行器已确认的模型。切换时如果配置无效，会话继续使用原来的部署。多个窗口同时编辑待执行队列时，旧版本会被拒绝并刷新。若队列任务在完成确认前中断，请先核对实际执行结果，再解除暂停。遇到历史冲突时，可以保留本地副本，也可以放弃本地更改并载入已保存的历史。

模型可以直接调用工具，也可以在 [`codemode`](crates/husk-host/README.md#code-mode-runtime) 里用 JavaScript 并行读取和筛选结果。脚本和普通调用使用相同的权限、审批和工作区。已完成的编辑立即生效，脚本后续报错不会自动撤销。聊天记录中可以查看本次脚本的输出，旧会话中未发布的私有改动仍可单独处理。

通用内核来自 [korei](https://github.com/1Yie/korei)，沙箱、Code Mode 和工具来自 [korei-ext](https://github.com/1Yie/korei-ext)。根清单和锁文件固定 Git 提交，独立构建无需同级检出。`./scripts/check-deps.sh` 检查实际解析的 Git 来源与工作区依赖方向。

跨仓联调时，脚本在临时副本中应用本地源码并解析依赖，原清单和锁文件保持不变。省略 `--korei-ext` 时扩展仍取自锁定的 Git 版本。

```sh
./scripts/check-local-korei.sh ../korei --korei-ext ../korei-ext check --locked -p husk-host
```

## 快速开始

发布流程覆盖 macOS、Windows 和 Linux 的 x64 与 ARM64 构建。
具体构建目标、runner 和打包流程见[发布工作流](.github/workflows/release.yml)。
Intel Mac 发版前，先确认 `main` 上的 `Warm Intel ONNX cache` 任务成功，再创建版本 tag。

### 环境要求

- Rust stable 和 Cargo
- Node.js 24 和 npm，前端测试与 CI 使用相同的 Node.js 版本
- Tauri CLI 2，用 `cargo install tauri-cli --version "^2"` 安装
- Linux 系统库

  ```bash
  sudo apt-get install -y \
    libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
    librsvg2-dev libdbus-1-dev libssl-dev patchelf rpm
  ```

- 可选安装 `bwrap`（bubblewrap）

### 开发运行

```bash
npm ci --prefix crates/app-tauri/frontend   # 前端依赖
cd crates/app-tauri
cargo tauri dev                             # 启动桌面端（Vite 起在 1420）
```

使用独立的 app 标识：

```bash
cargo tauri dev -c tauri.dev.conf.json5
```

macOS 11+ 的系统通知使用 `UNUserNotificationCenter`，需要从签名的 `.app`
运行。普通 `tauri dev` 可开发界面，测试通知和点击跳转时请在 macOS 上构建本地应用：

```bash
# 在 crates/app-tauri 下执行；开发配置使用独立标识和本地 ad-hoc 签名。
cargo tauri build --debug --bundles app -c tauri.dev.conf.json5
open ../../target/debug/bundle/macos/Husk.app
```

首次发送通知时系统会请求权限；拒绝后可在「系统设置 → 通知 → Husk」中开启。
本地构建使用 ad-hoc 签名；发布时可通过 `APPLE_SIGNING_IDENTITY` 指定正式证书。

只跑前端（Tauri API 用 stub）：

```bash
cd crates/app-tauri/frontend && npx vite --config vite.harness.config.ts
```

### 打包

```bash
cd crates/app-tauri
cargo tauri build     # deb / rpm / nsis / msi / dmg
```

### 测试

```bash
nice -n 10 cargo test
npm --prefix crates/app-tauri/frontend test
npm --prefix crates/app-tauri/frontend run check
```

前端使用 Vitest、React Testing Library 和 jsdom，覆盖事件流、会话状态、历史回放及关键组件交互；`check` 会运行类型检查、覆盖率测试和生产构建。监听模式、测试夹具及报告说明见 [前端测试文档](crates/app-tauri/frontend/TESTING.md)。

## 配置

配置文件是 `~/.config/husk/config.toml`，优先读 TOML，也接受 `config.json`。

```toml
active_provider = "deepseek"
active_model    = "deepseek-chat"
# fallback_chain = ["backup"]

[providers.deepseek]
kind     = "openai_compat"            # openai_compat | openai_responses | anthropic | gemini
base_url = "https://api.deepseek.com"
api_key  = "env:DEEPSEEK_API_KEY"     # 或 keyring:<service>/<account>

[[providers.deepseek.models]]
id             = "deepseek-chat"
name           = "DeepSeek Chat"
reasoning      = true
input          = ["text"]             # ["text", "image"] 表示多模态
context_window = 128000

[providers.deepseek.models.cost]
input  = 0.14
output = 0.28

[providers.deepseek.models.thinking_level_map]
low  = "low"
high = "high"
```

## 插件示例

下面是一个拦截 `git push --force` 的插件。

`~/.config/husk/plugins/git-guard/manifest.json`

```jsonc
{
  "id": "git-guard",
  "name": "Git Guard",
  "version": "1.0.0",
  "capabilities": {
    "hooks": [{
      "event": "before_tool_execute",
      "filter": { "tool": "bash" },
      "run": { "command": "python3", "args": ["guard.py"] }
    }]
  }
}
```

`guard.py`

```python
from husk_hooks import on, run, veto   # sdks/python/husk_hooks.py

@on("before_tool_execute")
def guard(p):
    if "push --force" in p["args"].get("command", ""):
        return veto("force-push needs a human")

run()
```

工作区级的插件和 MCP 放在 `.husk/plugins` 与 `.husk/mcp`，用户级的放在 `~/.config/husk/plugins` 与 `~/.config/husk/mcp`。信任记录保存在 `~/.config/husk/plugin-trust.json`。

## 数据目录

| 路径 | 内容 |
| --- | --- |
| `~/.config/husk/config.toml` | Provider 与全局偏好 |
| `~/.config/husk/AGENTS.md` | 全局指令 |
| `~/.config/husk/{plugins,mcp,agents}` | 用户级插件、MCP 服务器、子代理 |
| `~/.local/share/husk/conversations/<ws_hash>/<id>.jsonl` | 会话消息及状态变更，每会话独立文件 |
| `~/.local/share/husk/conversations/<ws_hash>/<id>.index.json` | 可重建的消息偏移索引和元数据，支持分页 |
| `~/.local/share/husk/conversations/globals/` | 独立 JSON 偏好与外观设置 |
| `~/.local/share/husk/sessions.db` | 旧 redb 数据库，迁移后保留作为备份 |
| `<workspace>/.husk/` | 附件、工作区插件与 MCP、子代理 |

## 项目结构

| Crate | 职责 |
| --- | --- |
| `husk-host` | 会话实例、`UiCommand`、模型路由和工具装配 |
| `agent-store` | 会话历史、检查点、待执行队列与偏好存储 |
| `agent-browser` | 共享网页标签、页面操作和浏览器驱动接口 |
| `husk-terminal` | 终端会话和伪终端管理 |
| `agent-ipc` | `UiEvent` 及内核事件的编解码 |
| `agent-kernel` | 工具注册表、ReAct 循环、权限门、压缩、会话、技能、子代理 |
| `agent-llm` | Provider 适配器、SSE 采样、重试与降级、密钥解析 |
| `agent-context` | 文件树扫描、git 快照、hunk 追踪 |
| `agent-sandbox` | bwrap 后端、命令审计、环境脱敏、资源限制 |
| `agent-computer` | 桌面控制后端，包括抓屏（纯 Rust 缩放）和合成输入，支持 macOS、Windows、X11 和 Wayland |
| `agent-plugin` | 插件清单、MCP stdio 桥、hook 链 |
| `app-tauri`（`husk`） | Tauri 后端，以及 React / Tailwind / Radix 前端 |

## 许可证

[MIT](LICENSE)
