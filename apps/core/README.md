# Husk Core Daemon

开发版、正式版和默认 `husk-acp` 共用一份资料。任一客户端都可以先启动 `husk-core`，后到的客户端连接同一进程。记忆沿用 redb，会话沿用工作区 JSONL。窗口只持有自己的导航、草稿和原生资源。协议和模块边界见[设计说明](../../.blueprint/husk-core.md)，运行证据见[验收记录](../../docs/goals/husk-core-daemon.md)。

## 运行

从仓库根目录构建。打包入口会把 Core、ACP、Worker 和 OfficeCLI 放在桌面程序旁，Linux 还需要 `agent-sandbox-launcher`。手动构建时请保持同一构建目录和目标平台。

```sh
nice -n 10 cargo build --locked -p husk-core -p husk-acp -p husk-worker --bins
# Linux 还需执行下一条
nice -n 10 cargo build --locked -p agent-sandbox --bin agent-sandbox-launcher
```

macOS 运行 `npm --prefix apps/desktop run bundle:macos` 可生成本地签名调试包。可执行文件在 `target/debug/bundle/macos/Husk.app/Contents/MacOS/`。其他平台见[构建说明](../../README.md#开发与构建)。

| 入口 | 行为 |
|---|---|
| `husk` | 使用上次工作区或初始页。首次启动探测旧资料。 |
| `husk --new-window` | 打开独立窗口，使用同一核心。 |
| `husk --core-workspace /absolute/project` | 直接打开指定工作区。 |
| `husk-acp --workspace /absolute/project` | 通过标准输入输出提供 ACP v1。省略目录时取启动目录。[Zed 示例](../../README.md#在编辑器里使用-husk-acp-server) |
| `husk-core --version` 或 `husk-core --help` | 离线查看构建版本、协议及存储格式，不创建资料。 |
| `husk-core --managed` | 手动启动默认 Core。已有进程持锁时拒绝再次启动。 |
| `husk --connect-stable /absolute/project` 或 `husk-acp --connect-stable /absolute/project` | 兼容入口，只连接当前已运行且兼容的 Core。连接失败即报错，可以写入共享会话，不能通过这个窗口升级核心。 |

同一项目的多个窗口可查看同一会话。每个会话只允许一个前台回合，忙时可插话、排队或停止。其他会话可以并行。ACP 的首轮记录保存后，桌面能在同一工作区查看带 `[ACP]` 前缀的会话。编辑器占用期间桌面只读，释放后可接手。桌面接手时重新计算模式和授权。

较大的会话自动按消息大小分页。单条消息或相互关联的工具记录如果超过窗口的 32 MiB 上限，会明确提示无法完整显示，原始记录保留在本地。意外中断的请求按顺序逐条显示完整输入和剩余数量。核对执行记录后再点击「已核对」，此操作不会重发请求。

## 资料目录

macOS、Linux 和 Windows 都将托管资料存放在用户主目录下的 `.husk`。在 macOS 和 Linux 上可打开 `~/.husk`，在 Windows 资源管理器中可输入 `%USERPROFILE%\.husk`。

开发版、正式版和默认 ACP 共用 **`~/.husk/config.toml`**。缺少该文件时读取 `~/.husk/config.json`，两者都没有时首次保存会创建 TOML 文件。两份文件同时存在时只读取 TOML。修改提供商、密钥或降级链会影响两个版本。可在「设置 → 模型」将指针停在「模型提供商」上查看实际路径。

项目扩展、附件和子代理记录写在项目根目录下的 `.husk/`。将用户主目录选作工作区时，项目文件仍与 `~/.husk/config/` 下的全局设置分开。以下目录均直接位于 `~/.husk/` 下。

- `config/` 存放全局指令、插件、授权和本次启动的连接票据。请勿分享票据或提交到仓库。
- `data/` 存放记忆库 `memory.db`、会话目录 `conversations/`、自动任务目录 `automations/`（`tasks.json` 与 `runs.jsonl`）和办公工作区 `office/`。
- `native/` 存放设备策略、桌面设置 `settings.toml`、窗口偏好 `preferences.json` 和日志 `logs/husk.log`。首次启动从本窗口的旧 WebView 导入布局、Dock、终端、SSH 项目、快捷键及更新提示，只补充缺少的项目。
- `updates/` 存放更新缓存。

使用 `husk-acp --config-dir DIR` 时，编辑器使用独立资料。模型配置来自 `DIR/config.toml` 或 `DIR/config.json`，会话写到 `DIR/data/`，发现和锁文件位于 `DIR/.core-owner/`。独立资料可以放在项目内，也可包含项目。为避免重复持有资料锁，请将它与现有托管资料分开。

取消 `AGENT_SESSION_DB` 覆盖后再启动。主目录、`~/.husk/` 及其子目录都可以作为工作区或关联目录。授权上级目录时，文件工具也能访问其中的配置和凭据。办公工作区由 Core 单独处理。两个版本指向同一工作树时仍会修改同一批源文件。需要同时执行写操作时请使用独立工作树。

## 首次迁移与恢复

升级前先处理尚未发布的执行视图，关闭旧版桌面程序和编辑器进程，等待旧 Core 退出。请保留独立备份，并确认主目录所在卷有足够的复制空间。

- **旧版 Core 资料**　首次启动时，Husk 在原系统数据目录中依次查找 `husk-core`、`husk-core-dev`，将选中的资料复制到 `~/.husk/`。原目录保留，校验后的快照放在 `home-snapshot/`。若提示旧版仍在使用资料，请关闭旧版后重试。离线迁移可运行 `husk-core --migrate-home`。
- **更早的嵌入版资料**　未找到已初始化的 Core 资料时，桌面和默认 ACP 依次查找 `husk`、`husk-dev`、`agent-rs`。首次启动自动备份、校验并导入第一个可用来源，保留原目录和其余来源。校验后的快照保存在 `legacy-snapshot/`。
- **共享模型配置**　已有的 `~/.husk/config.toml` 或 `~/.husk/config.json` 优先。首次迁移时若缺少模型配置，先从选中的快照导入，再按上述嵌入版顺序查找。自动迁移只选一个来源。若有多份旧资料，请保留其他目录，核对各自的模型、会话和记忆。

无人值守环境可用 `husk-core --migrate-legacy` 导入嵌入版资料，或用 `husk-core --init-empty` 明确跳过导入。两者只用于首次初始化。空白初始化不会清除已有的共享模型配置。若导入过程中断，保留原目录和快照，再用同一个命令继续。源内容在首次发布前变化时会拒绝迁移。不要删除 `restore.pending` 绕过校验。

如果旧记忆库没有正常关闭，迁移工具会在独立副本上尝试恢复并校验。只有验证通过的资料才能导入。快照仍保留旧库原始字节，首次正常启动时由新 Core 打开并恢复新库。旧库仍在使用或校验失败时，迁移会中止。

办公工作区随资料迁入 `~/.husk/data/office/`。Core 会核对旧路径，保留原有会话编号和记忆分区，更新最近工作区列表。如果新路径已有记忆分区，则保留现有绑定。

迁移后核对记忆、近期会话和工作区。请重新核对插件来源，再按需授予插件和系统权限。OAuth 令牌与资料目录绑定，更换目录后可能需要重新授权。

项目文件需要单独备份。旧项目的 `.husk-core/` 和 `.husk-core-dev/` 保留在原处，历史附件仍按原路径读取。查找项目规则、子代理、子代理记录或同一安装位置的插件时，优先使用 `.husk/`，再依次查找这两个旧目录。打开项目不会将旧文件移动或覆盖到新目录。

离线维护前先处理排队任务、审批、后台任务和待发布视图，关闭全部客户端，等待 Core 退出。下列命令分别执行独立操作，快照目标应位于工作区和资料外的私有目录。

```sh
husk-core --backup /private/new-snapshot
husk-core --snapshot-legacy /absolute/old-data /absolute/old-config /private/old-snapshot
husk-core --restore /private/new-snapshot
```

- 完整快照包含 `config/`、`data/` 和 `native/`，并把共享模型配置归档为 `config/config.toml` 或 `config/config.json`。快照可能含明文凭据。排除临时票据、锁、日志、设备观察缓存和 Worker 运行目录。系统钥匙串、第三方账户、项目文件与外部运行资源需要单独保留。仅传旧数据目录与目标的 `--snapshot-legacy OLD_DATA DIR` 是兼容入口，只复制记忆和会话。
- 恢复前另存当前资料，准备没有目标数据的空目录。恢复逐文件校验清单、SHA-256 和数据库，拒绝覆盖已有资料。已有的共享模型配置也会保留，快照内的版本可在原快照的 `config/` 下查找。中断后必须使用原快照继续。校验不能证明快照来源，请只恢复本人信任的备份。
- 回退时先停掉新版 Core，另存切换后产生的数据，再使用上一个兼容程序或旧资料副本。旧程序无法读取新格式时，不要把新文件覆盖到旧目录。

## 断线与升级

- 关闭窗口后立即重连仍能找回刚创建的空会话。工作区释放或服务正常退出时，只有本次运行新建、无人查看、未配置且没有任何工作的空会话会被回收。文件锁被占用或无法确认内容时，Core 会保留会话。
- 窗口重连会重新核对工作区、会话实例、队列、历史和设备设置。旧审批和设备授权失效。普通消息、设备请求、入队、插话、重试和撤销带请求编号。相同请求返回原回执，同号不同内容会被拒绝。`dispatched` 只代表插话已投递，`queued` 只代表已入队。
- Core 异常退出、请求已受理但结果未能保存时，请在会话里检查中断的输入、工具记录以及工作区实际状态。无需重启就能核对已停止执行的请求。点击「已核对」只结清该回合。系统不会自动重发有副作用的动作。主动重新发送会创建新编号。
- 保存历史失败时，窗口断线后重连到同一个 Core 仍能查看未保存的内容。先恢复可写空间，关闭其他窗口里的同一会话。选择「保留本地副本」会另存本地记录，沿用原会话选择的执行策略，待核对请求和队列留在原会话。选择「放弃本地更改并重新加载」会丢弃未保存的记录。两种操作均可在排空期间进行。仅核对队列任务不会解除历史冲突。
- 保存会话设置失败时，Core 会重试保存当前选择。未保存的设置会阻止退出。重试期间无需重新发送输入或再次切换设置。
- 长历史、文件变更和工具记录会分批读取。单条记录或一组不可拆分的工具结果如果使回包超出窗口的 32 MiB 上限，界面会提示失败，历史仍保存在原处。每批最多读取 3 条待核对的中断请求，核对一条后显示下一条。
- 单个窗口请求最大 4 MiB，超过 64 KiB 的消息经预检分片传输。队列最多 64 项，整个数组经 JSON 编码后最多 30 KiB。过期编辑和保存失败都会保留原队列。
- 无客户端、活动任务、队列或未决资源时，默认 Core 空闲约 90 秒退出。独立编辑器资料约 2 秒。如果启动路径上的可执行文件已被替换，空闲的 Core 会跳过这段等待，在接受下一个客户端之前保存状态并释放资料锁。现有连接和任务不会因文件替换而中断。
- 手动启动可用 Ctrl+C 请求排空，仍有阻塞项时可重新连接处理。排空完成后空闲连接自动断开。桌面保留草稿，下一次主动操作时尝试恢复连接。
- 安装更新时等待已受理的短请求和保存操作完成，再冻结会话、保存数据并释放资料锁。若仍有任务、审批或待处理的文件变更，安装会中止，窗口可以继续处理这些事项。超时或发起窗口断开会解除尚未提交的排空。安装端验证本次退出回执和独占锁，失败时停止安装。请先解决提示中的阻塞项。
- Windows 将安装包和待安装记录放在共用的 `~/.husk/updates/`。上一版已下载但尚未执行的更新需要在当前版本重新检查。

主动重试设备任务需要重新授权。收不到回执时，请先检查设备实际状态。设备结果分块传输，超过 512 KiB 时优先保留批次执行记录并标记观察结果过大。临时截图仅限对应会话查看，缓存淘汰或 Core 重启后会失效。

## 插件与 MCP

工作区清单位于项目的 `.husk/` 下，用户级清单位于 `~/.husk/config/` 下。两处均扫描 `mcp/<id>/manifest.json` 和 `plugins/<id>/manifest.json`。例如，下方清单需要替换成已安装的可信可执行文件。

```json
{
  "id": "example",
  "name": "Example",
  "kind": "mcp",
  "entry": { "command": "/absolute/path/to/example", "args": ["--stdio"] },
  "permissions": {}
}
```

在设置里检查来源、入口和参数。仓库内的插件和连接器需要点击「信任」，全局插件可直接打开开关。工作区只记住已核对的版本，关闭开关会撤销授权。需要审批的插件命令沿用聊天中的工具审批，回复文字无法批准执行。撤销不能追回外部服务已经执行的操作。

如果启动时服务离线，服务恢复后可以直接点「重连」。编辑连接器时会保留可执行文件和脚本的相对路径。修改命令或参数后需要重新填写隐藏的参数。常见凭据选项、环境变量赋值和内联脚本的值会隐藏。任意位置参数无法可靠识别为凭据，请避免在命令行传递密钥。启动、重连和调用会校验清单及绑定的入口文件。清单、程序或已识别的脚本改变后，需要重新核对。授权不能验证程序动态下载的依赖或所有间接读取的文件。

- stdio MCP 和命令 Hook 必须有文件系统和网络隔离，使用私有临时目录，禁止无隔离回退。禁止额外文件系统挂载，仓库清单不能提供环境变量、请求头或钥匙串凭据。
- 支持插件命令、上下文、WASM 及用户输入、工具前后、状态变化、响应五类 Hook。WASM 需要 Core 的 `wasm` 构建特性。WASI P1 工具每次调用使用独立实例，不继承宿主环境变量或目录，撤权或超时后停止。macOS 在强化运行时使用 Pulley 解释执行。一次事件的多个托管 Hook 共用内核时限。输入和工具执行前的 Hook 超时会阻断本次操作，不能依靠延长单个 Hook 的配置来绕过时限。
- HTTP MCP 仅允许回环 HTTP 或 HTTPS。地址不能含内嵌凭据、查询或片段。私有 HTTPS 配置的 `"oauth": "keyring"` 使用按资料目录、服务 ID 和完整地址区分的已有 Bearer 令牌。当前入口不会代办交互登录或刷新令牌。

## 编辑器授权

ACP 默认不加载用户的桌面插件，不提供记忆、历史枚举、关联目录或设备控制。Plan 只读。Build 的前台命令要求沙箱既能限制文件系统又能禁止网络。完整的六种权限、思考等级和速度由当前模型与会话选项决定。

编辑器的 MCP 只支持显式批准的 stdio 服务。在项目外创建私有 JSON 文件，名称、绝对命令和参数必须逐项匹配，编辑器传入的 `env` 必须为空。

```json
{
  "example": { "command": "/absolute/path/to/example", "args": ["--stdio"] }
}
```

- 仅授权一个工作区时，先关闭已有 Core，再用 `husk-acp --workspace /absolute/project --mcp-config /private/grants.json` 启动。其他连接不会继承这份授权。更换清单或项目需重启 Core。
- 需要同一资料内所有工作区都可申请时，由资料所有者配置 `config/editor-mcp.json` 并手动运行 `husk-core --managed --editor-mcp`。新建使用 MCP 的会话时重新读取并比对授权。撤销后请关闭已有会话并重启核心。

## 原生设备

在主窗口直接描述任务即可。每次发送或重试普通消息时，模型可以从当前窗口和 Core 都允许的工具中选择。首次设备操作通过权限检查后，原生端才连接对应设备，本轮随后只使用这一种环境。关闭设备不影响普通聊天。计划模式、排队消息、后台任务和 ACP 都不会获得新的设备授权。

用 `/browser 打开 https://example.org 并读取标题` 限定在内置浏览器，用 `/computer 列出应用` 限定在桌面。这些指令要求对应设备可用。涉及两个环境时请分开发送。

每个设备回合绑定发起窗口和会话。主窗口沿用聊天中的权限审批，已获准的操作由原生端领取执行。浏览器可使用已绑定的当前页面，支持受限截图与附件上传下载。文件传输仅面向当前项目的附件目录，每个文件最多 4 MiB。截图通过独立流传输，Core 验证并重新编码。工具输出和允许的截图可能发送给模型。

从可见主窗口发送任务后，最小化、隐藏或关闭到托盘不会中断本轮电脑控制。桌面进程负责领取操作和保持连接。重复打开同一会话的同一运行实例也会保留授权。内置浏览器操作和诊断窗口仍需保持窗口可见。

在聊天中点击停止即可结束回合并撤销当前授权。切换到其他会话、销毁窗口、退出应用、收紧权限或断开设备连接也会撤权。所有窗口共用桌面输入锁 `~/.husk/desktop-input.lock`，同一时间只允许一个执行者。系统屏幕录制、辅助功能等权限仍由原生应用获取。

升级排空期间仍可从其他窗口关闭设备或禁止智能体操作浏览器。请单独提交这项更改。如果当前版本的关闭请求通过检查，但设置保存失败，进行中的控制也会停止。请恢复存储后重新检查开关，确认偏好已保存。

## Worker 隔离

普通会话在 ReAct 循环中直接调用工具，也可以用 `codemode` 编排多次调用。打开主目录或把它添加为关联目录时，即便其中包含 `~/.husk`，两种调用方式也能同时使用。关闭 `codemode` 或 Worker 不可用时，普通工具照常运行。

Core 按内容校验安装包中的 Worker，并在 `~/.husk/data/code-mode-worker/` 分版本部署。脚本在 `~/.husk/data/code-mode/` 下的空私有目录运行，通过宿主调用已有工具，沿用当前回合的权限和审批。每次启动都重新校验已部署的可执行文件。只有经安装程序验证的这组路径可以位于工作区之内。额外的只读授权、外部 Worker 和旧式工作区快照仍受 `overlaps()` 检查。

| 平台 | 运行条件 |
|---|---|
| macOS | Worker 以单进程运行，限制虚拟机堆大小并监控常驻内存。 |
| Linux | 发行包要求 glibc 2.39+，CI 使用 Ubuntu 24.04。请安装系统 CA 证书包（Debian 和 Ubuntu 为 `ca-certificates`）。缺少证书时，即使使用回环模型也可能无法初始化 HTTP 客户端。Worker 需要同目录可信启动器、系统 `/usr/bin/bwrap` 和允许非特权命名空间的系统。由系统管理员或会话管理器向当前非 root 用户委派 cgroup v2 domain 子树，启动前设置 `HUSK_CODE_MODE_CGROUP` 为其规范绝对路径。Core 不修改系统委派。 |
| Windows | 检查用户 ACL 和重解析点。独立 Worker 使用 AppContainer 与 Job Object。普通进程只有 Job Object 限额时，要求文件和网络隔离的本地插件、命令 Hook 与 ACP 命令保持关闭。 |

缺少隔离能力时请检查应用完整性、目录权限和平台支持，不要移动 Worker 到项目内或关闭路径校验。

## 验证

从根目录运行测试。进程用例使用独立的临时资料、合成项目和回环模型。`windows_ui.py` 测试 Unix 上的多窗口协议。Windows 原生检查请参阅[验收记录](../../docs/goals/husk-core-daemon.md)。

```sh
export HUSK_TEST_ACP_BIN="$PWD/target/debug/husk-acp"
nice -n 10 cargo test --locked -p husk-core -p husk-ipc -p husk-private-fs -p husk-acp-server
python3 -B apps/core/tests/storage.py target/debug/husk-core
python3 -B apps/core/tests/managed.py target/debug/husk-acp
python3 -B apps/core/tests/pilot.py target/debug/husk-core --measure --faults
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --devices
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --write-failure
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --event-crash
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --large-history
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --large-tools
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --soak
python3 -B apps/acp/tests/stdio.py target/debug/husk-acp --core
```

在具备隔离条件的平台追加 `--mcp` 或运行 `windows_ui.py` 的 `--sandbox-plugins --require-wasm` 用例，后者还检查升级期间撤权和退出状态。调试版另有 `--core-diagnostics DIR` 和 `--core-pilot`，用于单独检查连接。

在支持 Worker 的 Unix 环境中，用 `windows_ui.py target/debug/husk-core --worker` 验证直接启动，再加 `--editor-first` 验证由同目录的 `husk-acp` 首次启动。编辑器退出后，桌面协议客户端接入同一个 Core，要求隔离计算成功、重复请求不重新执行、升级排空后资料锁释放。

`--write-failure` 默认在临时资料中模拟原子替换失败。给 `storage.py` 或 `--write-failure` 命令末尾追加独立挂载点会实际写满测试卷。只可使用一次性、容量不超过 64 MiB 的空白卷。前者在受理前制造故障，后者在合成设备已领取任务后制造故障。
