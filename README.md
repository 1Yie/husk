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

编排逻辑都在一个和界面无关的 Rust 内核里，桌面端和 CLI 是接在内核上的两个适配层。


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

### 桌面操作（computer use）

`screenshot` 用于只读观察，抓取屏幕并把 PNG 交给模型。`computer` 用于驱动鼠标键盘，支持点击、拖拽、输入、按键、滚动和等待。

- 坐标：`screenshot` 会打印图片分辨率和真实分辨率。模型按图片坐标给 `computer` 传参，后端再换算成真实屏幕坐标。
- 图片回传：截图会随工具消息进入下一轮请求。Anthropic 的 `tool_result` 自带 image 块。Chat Completions、Responses、Gemini 三种协议的 tool 输出只接受文本，所以截图改为放进紧随其后的一条合成 user 消息里。模型没有声明支持 `image` 输入时，只返回文件路径。
- 权限：`default` 和 `acceptEdits` 下每次动作都要确认，`dontAsk` 直接拒绝，`auto` 和 `bypassPermissions` 自动放行。`plan` 模式只保留 `screenshot`，能看不能操作。子代理的注册表里没有 `computer`。
- 后端：目前支持 X11，依赖 `xdotool` 和 `scrot`（或 ImageMagick 的 `import`）。PNG 缩放到长边不超过 1568，由纯 Rust 的 `image` 库完成。没有 `$DISPLAY` 或缺少依赖时，工具会返回明确的安装提示。
- 沙箱：桌面后端不走 `bwrap`。`--clearenv` 和 `--tmpfs /tmp` 会让 X socket 无法访问，工具在沙箱里根本用不了。这一块靠权限门把关，没有文件系统隔离。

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
- 会话按工作区保存为独立 JSONL 文件，桌面端、CLI 和 TUI 可同时访问。历史按消息追加，通过独立索引按页读取；只有写入同一会话时才短暂加锁，不持有全局数据库锁。
- 旧 redb `sessions.db` 和 JSONL 记录首次启动时从校验过的副本导入，原文件保留，不要求关闭占用旧库的进程。
- `husk --new-window` 打开独立窗口和新会话；开发窗口启动时不会结束已有窗口。两个窗口同时修改同一会话时，较旧的历史提交会被拒绝，避免覆盖另一个窗口的记录。
- 粘贴到输入框的图片会存到 `<workspace>/.husk/attachments/`。

### 架构蓝图

工作区根目录有 `.blueprint/` 时自动启用，没有这个目录则零开销。每个节点是一个 Markdown 文件，开头是 TOML frontmatter：

```markdown
+++
owns = ["crates/agent-kernel/**"]
forbidden_deps = ["iced*", "tauri*"]
invariants = ["工具输出必须经过截断预算"]
+++
纯异步编排引擎：ReAct 循环、工具注册表、权限门。

## 职责
## 不做
```

- 文件里只写代码推导不出的意图。依赖图每次从包清单（Cargo / npm / Go / Python）和源码 import 现算，不落盘，所以不会与代码漂移。
- 节点索引常驻系统提示词。`blueprint` 工具（所有模式可用）提供 `locate` / `read` / `check` / `graph`。修改节点文件走普通补丁工具，与代码改动一起过 diff 审阅。
- 回合结束时检查本轮写过的文件（`bash` 新建的文件通过回合起止的文件快照比对补查）：违反 `forbidden_deps`、新文件不属于任何节点算错误，给模型一次隐藏的返工机会；仍未修正则发出 `BlueprintReport`。`/blueprint check` 另会对匹配不到文件的 `owns`、被多个节点同时拥有的文件和围栏写坏的节点文件给出提示。goal 模式下会撤回已宣告的完成。改了包清单但节点文件没动，只给警告。
- 计划卡的步骤带 `nodes`，`architecture` 字段描述拟议的节点变更，执行时先改蓝图再改代码。
- `/blueprint` 查看索引，`/blueprint check` 做全量检查，`/blueprint graph` 输出 Mermaid 依赖图，`/blueprint init` 让 agent 起草初版。设置 → 通用 → 架构蓝图 可整体关闭。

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
- Node.js 20+ 和 npm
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
| `agent-ipc` | `UiCommand` / `UiEvent` 的定义与编解码 |
| `agent-kernel` | 工具注册表、ReAct 循环、权限门、压缩、会话、技能、子代理 |
| `agent-llm` | Provider 适配器、SSE 采样、重试与降级、密钥解析 |
| `agent-context` | 文件树扫描、git 快照、hunk 追踪 |
| `agent-sandbox` | bwrap 后端、命令审计、环境脱敏、资源限制 |
| `agent-computer` | 桌面控制后端，包括抓屏（纯 Rust 缩放）和合成输入，支持 X11 与 `none` |
| `agent-plugin` | 插件清单、MCP stdio 桥、hook 链 |
| `app-tauri`（`husk`） | Tauri 后端，以及 React / Tailwind / Radix 前端 |

## 许可证

[MIT](LICENSE)
