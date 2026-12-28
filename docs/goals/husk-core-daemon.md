# Husk Core Daemon 迁移验收

基于 `main` 的 `88567889` 与当前工作区，2026-12-26 UTC。覆盖当前发布的 Tauri 桌面、编辑器 ACP、本地服务和离线维护。原型 CLI、TUI、GPUI 仍在 [Cargo 工作区](../../Cargo.toml)的排除列表中。

**当前状态**　正式版、开发版与默认 ACP 连接同一用户的一个 Core，直接使用 `~/.husk/`。下文分别记录[共用资料的验收结果](#单一资料目录的验收结果)和各阶段的运行结果。早期的 macOS ARM64、Linux ARM64 样本只对应当时的实现。Windows x64 和 ARM64 的原生测试已接入构建与发布流程，按约定作为发布前置检查，当前仅有交叉检查结果。测试使用独立账户或一次性目录。生产签名、公证、安装和发布另行验收。

[使用与恢复](../../apps/core/README.md) · [架构和不变量](../../.blueprint/husk-core.md) · [多平台 CI](../../.github/workflows/native.yml) · [发布检查](../../.github/workflows/release.yml)

## 风险与验收结果

| 风险 | 关键断言和已测结果 | 可复验入口 |
|---|---|---|
| 多端争用数据库 | 10 个进程竞争启动时只有一个数据所有者。直接再次开库失败。强杀后可以重连，新票据与旧代次不同。记忆写入、修改及召回可跨工作区使用。 | [启动与存储](../../apps/core/tests/pilot.py)、[托管启动](../../apps/core/tests/managed.py) |
| 构建切换后资料分叉 | 桌面和 ACP 的 Debug、Release 客户端默认共用一个 Core 和同一份配置、记忆、历史与偏好。第二个 Core 必须拒绝启动。更换持锁程序后仍能读到先前的资料。 | [双版本](../../apps/core/tests/profiles.py)、[应用主窗口](../../apps/core/tests/desktop.py) |
| 迁移和回退时丢失资料 | 完整快照 13 个文件、首次导入 14 个文件的合成夹具通过。覆盖配置、凭据、记忆、历史、原生偏好，校验恢复后再次备份，拒绝覆盖已有资料、变更源和损坏快照。活动库禁止离线复制。过新、过旧和损坏数据库给出不同诊断。 | [离线维护](../../apps/core/tests/storage.py)、[快照实现](../../apps/core/src/offline/profile.rs) |
| 会话串用或重复执行 | 不同项目的同号会话可并行。同一会话的重复提交得到同一回合编号，同号不同输入被拒。审批竞争只有一方成功。普通输入、设备、排队、插话、撤销和重试均测试回执重放。删除索引后可从日志重建。 | [持久化](../../crates/store/src/files/requests.rs)、[多窗口](../../apps/core/tests/windows_ui.py)、[压力测试](../../apps/core/tests/soak.py) |
| 中断、丢回复、磁盘满 | 在受理、设备领取、结果保存及历史提交后强杀，已保存结果和回复各保留一份，未知外部结果不自动执行。等待落盘时能取消。慢窗口收到不完整事件时强杀，快窗口的完整回复可恢复。受理前写满磁盘不产生虚假回执。领取后写满磁盘保留原始输入，阻止未保存的设备结果进入下一轮模型调用。 | [故障注入](../../apps/core/tests/pilot.py)、[事件中断](../../apps/core/tests/windows_ui.py)、[受理前](../../apps/core/tests/storage.py)、[受理后](../../apps/core/tests/write_failure.py)、[检查点](../../crates/host/src/checkpoint_tests.rs) |
| 排空时无法处理未保存的会话 | 单窗口可保留本地副本或重新加载。其他订阅、过期代次、错误实例、预留命令和在途请求均阻止替换。副本保存本地记录与执行策略，原会话保留待核对请求和队列。设置恢复可写后自动保存，持续读取执行状态也能解除阻塞。 | [会话替换](../../crates/host/src/session_manager/views.rs)、[排空与恢复](../../apps/core/tests/write_failure.py)、[窗口状态](../../apps/desktop/frontend/src/app/__tests__/sidebar-session-lifecycle.test.tsx) |
| 首次打开已有会话显示空状态 | Chromium 与 WebKit 使用真实桌面前端和模拟 Tauri 通信。单击后核对提问和回复，同时覆盖状态事件抢先到达、打开结果丢失、快速切换和真实空会话。Core 双窗口测试另行确认执行策略查询不产生额外通知。 | [浏览器检查](../../apps/desktop/frontend/scripts/session-open/check.mjs)、[多窗口协议](../../apps/core/tests/windows_ui.py) |
| 大消息使窗口无法恢复 | 分页同时限制行数和编码后的字节数，保留发起工具调用的消息和执行结果。原始视图沿用同一快照的校验锚点。文件变更与工具记录分批读取，继续翻页前核对工作区、会话、筛选条件与快照。 | [工具分页](../../apps/core/src/service/shell/feeds.rs)、[历史分页](../../crates/host/src/session_manager/history.rs)、[回包](../../apps/core/src/service/reply.rs)、[进程测试](../../apps/core/tests/history_fixture.py) |
| 升级截断工作或留下锁 | 升级期间拒绝新工作。Windows 在用户私有的更新目录中原子替换待安装记录。能重连处理队列、审批、语义加载、后台任务和未决执行视图。发起窗口断开、超时和主动撤销可解冻，单独发出的系统退出仍生效。验证冻结、关闭、持锁、重启、跨代次回执及失败后再连接。 | [升级交接](../../apps/core/tests/maintenance.rs)、[排空协调](../../apps/core/src/service/upgrade.rs) |
| 编辑器越权或与桌面争写 | 两种 ACP 启动入口、标准输入关闭、崩溃、重放和排空通过。编辑器对话在对应项目可见，占用期间只读，释放后可接手。独立的 ACP 角色不能枚举桌面历史或调用设备。 | [ACP 进程测试](../../apps/acp/tests/stdio.py)、[权限边界](../../apps/core/tests/desktop.rs) |
| 扩展授权泄漏 | 覆盖单次、窗口、会话、工作区授权，变更与撤销、重放拒绝、配置脱敏、HTTP MCP、隔离 stdio MCP、命令 Hook、上下文和 WASM。工作区清单不得借用私有环境变量或凭据。 | [插件回归](../../apps/core/tests/plugin_runtime.py)、[托管连接器](../../crates/host/src/session_manager/views/connectors.rs) |
| 设备控制交给错误客户端 | 检查窗口绑定、竞争领取、分片图像、用户撤权、策略版本冲突、急停、切换与断线失效。排空时允许跨窗口撤权，拒绝重启设备、过期版本及夹带偏好修改。撤权后保存失败仍拒绝旧通道的迟到结果。真实 WKWebView 验证页面与截图，原生桌面只做无输入等待。焦点转交时同一事件只有一个接收端执行本机反馈。 | [设备协议](../../apps/core/tests/device_window.py)、[浏览器](../../apps/desktop/backend/native_browser_test.rs)、[桌面](../../apps/desktop/backend/native_desktop_test.rs) |
| Worker 与项目重叠或隔离降级 | 保留 `overlaps()`。Worker 与私有存储分离，使用受信安装目录。测试实际策略与降级原因。完整包校验要求隔离 Worker 返回一次真实计算结果。Linux 无委派时拒绝启动。 | [隔离传输](../../apps/worker/tests/worker_transport.rs)、[执行策略](../../crates/host/src/code_mode.rs)、[多窗口进程](../../apps/core/tests/windows_ui.py) |

### 结果的边界

- 请求回执只在同一资料、工作区、会话、客户端命名空间和请求编号内有效。入队和插话分别确认保存和投递。编辑器 JSON-RPC 编号只属于本次连接。第三方动作未提供事务接口时，崩溃后不能推断外部系统是否已经执行，需核对后人工结清。故障测试抽取关键提交边界，未模拟所有文件系统的每种掉电顺序。
- 一个不可再分的单条消息或工具组可能超过 8 MiB 分页目标。整个回包超过窗口 32 MiB 或诊断连接 16 MiB 的上限时，会得到明确错误，原始记录保留在日志里。
- 模拟模型、合成工作区、一次性用户目录和独立故障卷均与正常用户数据分开。临时迁移演练不代表用户机器已切换。并发编辑同一工作树时，仍需独立处理源文件冲突。
- 使用真实系统浏览器组件，未向第三方应用注入键鼠。屏幕录制、辅助功能与第三方服务凭据依赖目标系统授权。私有 HTTPS MCP 支持钥匙串里已有的令牌，未提供交互式 OAuth 登录或令牌刷新。
- Windows 的命名管道、访问控制、AppContainer、Job Object 和安装器句柄交接仍需原生运行证据。普通 Job Object 无法提供文件与网络隔离时，相关本地插件、命令 Hook 和 ACP Shell 保持禁用。

## 单一资料目录的验收结果

以下结果来自 macOS ARM64。本次重新构建了桌面程序、Core 和 ACP，并用一次性主目录验证默认托管模式。Linux 和 Windows 仍需按下文的平台步骤复验最新布局。

- [主目录迁移](../../apps/core/tests/home_layout.py)保留了原始资料和已有共享配置。只有旧日志的目录不会遮挡后续来源。当前[资料目录](../../apps/core/README.md#资料目录)直接包含 `config.toml`、`config/`、`data/` 和 `native/`，不得按构建再生成子目录。
- [双版本测试](../../apps/core/tests/profiles.py)用同一临时主目录和同一工作区，让两个版本的 ACP 先后提交会话，核对进程号、票据代次、偏好、记忆和所有会话的历史。停掉 Core 后交换启动版本，再核对持久化数据。显式连接未运行的 Core 时需要失败，过期设置不能覆盖新值。
- [多窗口测试](../../apps/core/tests/windows_ui.py)已验证 WebView 偏好首次导入只补缺项、不同窗口的单键写入互不覆盖、删除的值不会复活、偏好文件的符号链接被拒绝。
- 桌面前端的类型检查、155 个文件中的 1539 项测试和生产构建均通过。Vite 提示部分压缩后的分块超过 500 kB。
- [存储测试](../../apps/core/tests/storage.py)先在临时目录创建旧办公工作区和记忆库。导入并重启后，桌面 API 返回新的工作区路径，记忆分区编号与旧工作区相同。校验了 128 份损坏尾部的日志和 384 份回执。Worker 分别在桌面先启动和 ACP 先启动时完成计算。
- 相关测试分批通过。包括 71 项记忆存储测试、39 项 Core 单元测试和 62 项桌面后端测试。另通过资料锁、升级交接、快照隔离、私有目录、Worker 和 ACP 授权检查。桌面后端默认跳过本机声音播放和联网查询发布资源两项。macOS 调试链接器提示 `__eh_frame` 超出紧凑展开表大小限制。

## 仅模型配置共用阶段的复验

下列记录来自合并资料目录之前。该阶段只有模型文件共用，两个版本的 Core 各自持有数据库，结果仅作历史对照。

- macOS ARM64 的[主目录迁移](../../apps/core/tests/home_layout.py)覆盖旧 Core 占用、保留现有主目录内容、配置冲突、软链接拒绝、空资料和中断后续传。旧记忆库缺少正常关闭记录时，在临时副本验证可恢复性，保留原文件和快照。损坏库拒绝导入。
- 当时的双版本测试在一个临时用户下同时启动正式和开发 Core，验证共享配置、独立记忆和历史，以及过期配置写入失败。[多窗口测试](../../apps/core/tests/windows_ui.py)验证旧桌面偏好只补缺项、并发修改不覆盖其他键、删除后不会重新导入、拒绝重定向路径。
- 前端类型检查、155 个文件的 1,539 项测试和生产构建通过。构建仍提示部分分块大于 500 kB。Windows 原生运行仍是发布前置检查。

## 主目录调整前的审计修复与复验

下表沿用审计编号，按用户能观察到的结果分组。复验使用临时资料、合成工作区和回环模型。前一阶段的签名、安装包和性能记录单独保留。

| 审计项 | 核对结果 | 回归入口 |
|---|---|---|
| B01、B06 | 首次导入和再次启动都能识别旧版办公工作区。核对新资料里的工作区路径、编号计数及旧资料原文。启动时跳过失效目录。迁移后的办公会话沿用原记忆，旧路径可独立打开为项目，重启时保留用户的最近选择。 | [迁移夹具](../../apps/core/tests/storage.py) |
| B02、B12 | 设备任务重试需要核对原始输入并重新授权。旧格式的提示也会识别。缺少授权或内容已变化时保留原历史。 | [设备会话](../../apps/core/tests/device_window.py) |
| B03、B04、B13、S04、S10 | 队列转插话时先预留接收槽，在同一次提交中移除队列项并记录受理。子代理插话也校验目标并保留回执。队列编辑切换会话时保护原消息。还有排队、已领取或未结清的请求时拒绝删除。 | [请求受理](../../crates/host/src/session_manager/views/requests.rs)、[窗口与队列](../../apps/core/tests/windows_ui.py)、[客户端回执](../../apps/desktop/frontend/src/lib/agent-ipc/__tests__/transport.test.ts) |
| S01、S02、S03、S05、S06 | 未保存的历史可以在同一个 Core 重连后查看、翻页和处理。切换项目时丢弃旧查询结果。工具和文件变更按快照翻页，界面显示读取错误。外观设置变更同步到其他窗口。 | [写入故障](../../apps/core/tests/write_failure.py)、[分页](../../apps/core/src/service/shell/feeds.rs)、[窗口生命周期](../../apps/desktop/frontend/src/app/__tests__/sidebar-session-lifecycle.test.tsx) |
| B05、S07、S11 | 设备结果按字节分片，观察内容超限时保留可容纳的步骤记录。首块到达后不能靠轮询无限续期。撤权能阻止正在校验的截图发布，预览只读本会话持有的文件句柄。 | [本地传输](../../crates/ipc/src/lib.rs)、[截图缓存和撤权](../../crates/host/src/device/transfer.rs) |
| B07、B08、B09、B10、S08 | ACP 占用会话期间拒绝桌面改写，释放后可接手。插件编辑保留原始相对路径，展示时隐藏敏感参数。工作区 MCP 首次握手返回 503 后可重连，旧配置或已撤销授权不能借重连恢复。 | [编辑器](../../apps/acp/tests/stdio.py)、[插件与重连](../../apps/core/tests/plugin_runtime.py)、[MCP 编辑](../../apps/desktop/frontend/src/features/settings/pages/agent/mcp/__tests__/index.test.tsx) |
| B11、B14 | 当时按文本识别设备。现已移除此逻辑，只有显式命令指定设备，自动模式依据实际工具调用选择。 | [路由](../../crates/device/src/control.rs) |
| B15、B16 | 仅回收本次运行新建、已脱离所有窗口且没有状态的空会话。遇到持锁、读取错误或遗留链接时保留。系统退出能结束仍在轮询的空闲连接，活动任务和未保存的状态仍会阻止退出。 | [存储与锁](../../crates/store/src/files.rs)、[升级](../../apps/core/tests/maintenance.rs)、[工作区回收](../../apps/core/tests/soak.py) |
| S09 | 更新运行说明、架构约束和平台回归。Windows 脚本逐项检查必测用例，拒绝空跑、忽略、失败和不匹配的架构。 | [Unix 检查](../../scripts/check-unix-core.sh)、[Windows 检查](../../scripts/check-windows-core.ps1) |

- macOS ARM64 常规 Rust 回归按 85 个测试目标汇总，1,346 项通过、0 项失败、6 项默认跳过。包括 Core、ACP、宿主、存储和相关库 1,092 项，桌面后端 62 项，沙箱库 98 项，设备与浏览器 94 项。Unix 检查脚本的 123 项 Rust 测试也通过，因与常规回归有重叠而单独统计。脚本还验证启动顺序、迁移、故障恢复、历史分页和多窗口并发。复验后已恢复默认构建。
- 另行通过 3 项离线用例，覆盖沙箱和 Worker 调用本机 Node、Rust 工具链以及 OfficeCLI 创建三类文档。验证使用与桌面一致的精简 PATH，工具与临时可写目录分开。把工具放入可写临时目录或直接指定另一份用户目录中的 rustc 时，隔离策略拒绝执行或读取依赖。没有调整沙箱规则。余下 3 项为外网模型文件、远程发布资源和本机提示音，本轮未运行。
- [原生设备检查](../../scripts/check-macos-devices.py)的三项测试均通过。WKWebView 在回环页面完成交互和截图，桌面等待任务被急停，之后的调用被拒绝。连接临时 Core 的主窗口在最小化后成功接入 Auto，且显式电脑控制在没有前端轮询时完成了 5.5 秒等待和后续操作。关闭到托盘后，原生急停仍能中断等待。没有向其他应用发送键鼠输入。
- 默认构建的 8 个订阅端在 95.1 秒内发出 18,291 次 RPC，完成 1,024 个独立回合。模型收到 1,024 个不同输入。回收 24 个工作区后重开原会话，可以查到首个请求的原始回执。另行重启后，已取消的子代理插话与已投递的队列消息都返回原回执。
- 桌面前端通过 154 个文件中的 1,538 项测试、类型检查和生产构建。jsdom 提示缺少部分浏览器 API，Vite 提示部分分块超过 500 kB。macOS 链接器报告调试构建的 `__eh_frame` 超出紧凑展开表限制。
- Linux ARM64 使用重新构建的 Core、ACP、Worker 和沙箱启动器，在仅有回环网络的 Debian 虚拟机内运行。3 项启动器、23 项快照、9 项存储和原生升级交接通过。首次读取与重启后均核对了 128 份尾部损坏的日志和 384 份回执。在独立的 64 MiB 内存盘实际触发空间耗尽。受理前没有产生虚假回执，设备领取后发生写入失败也没有重放。
- Linux 桌面与 ACP 分别先启动时，隔离 Worker 均返回预期计算结果，退出时没有遗留控制组。缺少 cgroup 委派时，在启动 Worker 前明确告知原因。最后一轮 8 个订阅端在 7.5 秒内发出 3,562 次 RPC，完成 256 个独立回合。回收 24 个工作区后仍能重新打开原回执。
- Linux 首次复验发现，测试客户端从另一线程关闭描述符后，旧订阅仍可能短暂存在。现在先关闭发送端，等 Core 释放视图并关闭连接后再重新加入。另建第二个窗口验证保存副本会被拒绝，断开第二个窗口后才允许保存。保留单窗口限制。
- [退出信号测试](../../apps/core/tests/pilot.py)在启动器未读取就绪消息时暂停输出。原版已发布票据却还没有注册信号，收到 SIGINT 后退出码为 `-2`。现已提前注册，并在整个接入循环中保留监听器。macOS 和 Linux 上分别发送 SIGINT、SIGTERM，均正常退出并移除票据。
- Linux 有一次在会话操作结束后发送 SIGINT，6 秒内仍未退出。保留该时限，分别在调整监听器前后重复同一场景 15 次。退出耗时分别为 118–233 ms 和 116–224 ms。调整后还在每轮发布票据时分别测试两种信号，共 30 次，全部通过。原来的超时未再次发生，尚无法确定它和启动时的信号问题是否同源。
- macOS 用调整前后的精简构建各做了 28 次退出对照。暂停临时子进程，在恢复前排入本地连接与退出信号，另测等待超过一轮定时器才恢复的情况。包括无新连接时的对照，两版均正常退出并清理票据和套接字。
- Windows x64、ARM64 两个 MSVC 目标的默认和精简特性共四组 `cargo check --locked --offline --all-targets` 通过。使用本地 Zig 和资源编译器，设置 `ORT_SKIP_DOWNLOAD=1`。桌面端有 Windows 目标未使用字段、方法和枚举值的警告。PowerShell 7.7.1 在 macOS 验证脚本解析、真实测试输出匹配，以及漏项、忽略、失败、非零退出和错误平台的拒绝逻辑。
- 该阶段未改动真实用户资料、安装应用或发布。Windows 未做最终链接及原生执行。两个架构仍须分别完成[原生检查](#windows-原生)。

## 前一阶段的平台与测试记录

- macOS 上的 Rust 常规回归共 1,377 项通过。Core、ACP、宿主、存储及相关库共 1,080 项，Tauri 后端 62 项，沙箱 141 项，设备与浏览器 94 项。按测试目标统计，子进程重复输出的结果不重复计数。首次全组运行有 3 项 Gemini 回环请求超过 5 秒。同一二进制按 4、4、1、4 线程连续复跑均通过。保持原有超时和并发设置重跑全组，Gemini 5 项在 0.98 秒内通过，首次超时未稳定复现。
- 默认跳过的 6 项中，另行核对了 Worker 与沙箱工具链、OfficeCLI 文档生成、3 个公开模型配置文件的下载和内容校验、GitHub 最新公开版本的 8 组安装包元数据。下载测试只取了 3,053 字节。安装包检查读取名称、大小与摘要字段，未下载发布包。保留会通过本机扬声器播放提示音的用例未执行。
- macOS ARM64 在临时 HOME 下运行本地临时签名的 Debug 与 Release 应用。校验两个包的签名、强化运行时和 Release 包只读测试镜像的完整性。`husk-core --version`、`husk-acp --version` 均为 0.5.5。直接从镜像运行 Core、ACP 和 Worker。主窗口使用独立应用标识的临时副本，逐个核对 Debug 默认启动、指定项目、显式连接 Release 和 Release 指定项目。强制更换 Core 后均回到原会话。
- 在 macOS Debug 包、只读镜像中的 Release 包和 Linux ARM64 虚拟机上分别测试[编辑器先启动](../../apps/core/tests/windows_ui.py)。临时资料只有测试配置，ACP 初始化并退出后，桌面协议客户端仍连接同一个 Core。进程号与代次相同，两个角色的票据密钥不同。重复提交同一计算只执行一次，收到隔离 Worker 的结果 `worker-39483`，可切回 ReAct。再由桌面端发起升级排空，核对退出回执、两份票据移除及资料锁释放。
- [原生升级测试](../../apps/core/tests/maintenance.rs)还从空资料目录并发启动 6 个 ACP 进程。全部完成初始化并关闭标准输入后，原生桌面客户端核对进程号和角色票据，发起升级并核对本代退出回执、两份票据移除和安装锁。随后先启动 Core，再接入 6 个编辑器。macOS 默认构建通过，精简构建连续 3 轮通过。Linux ARM64 虚拟机也通过。Windows 原生脚本必须提供 ACP 程序才能通过这一项。
- [Korei-ext 原生检查](https://github.com/1Yie/korei-ext/blob/main/scripts/check-native.sh)覆盖沙箱启动器与[快照安全](https://github.com/1Yie/korei-ext/blob/main/crates/sandbox/tests/snapshot_security.rs)。macOS 上分别通过 4 项、25 项，Linux ARM64 虚拟机上分别通过 3 项、23 项。包括拒绝根目录重叠、链接替换、并发修改和部分发布后的冲突。macOS 另通过 14 项[隔离进程测试](https://github.com/1Yie/korei-ext/blob/main/crates/sandbox/tests/isolated_spawn.rs)，覆盖暂停、恢复、取消回收，以及拒绝 Worker 访问宿主文件、创建子进程或建立回环连接。
- Linux ARM64 复验使用 Apple Virtualization.framework 启动的 Debian 6.12 虚拟机，2 个虚拟 CPU、2 GiB 内存、仅回环网络。以用户 1000 运行，使用 Bubblewrap 0.12.0 和临时委派的 cgroup v2 子树。交叉构建开启 WASM，未开启语义模型。真实 Worker、ACP、插件、故障、分页和多窗口测试全部通过。最后移除委派环境变量验证拒绝执行，关机前未发现残留 Worker 控制组。
- Linux ARM64 的旧调试 Worker 可完成简单计算，执行桌面 `codemode` 前置脚本时会报 `Maximum call stack size exceeded`。保留 512 KiB 栈约束，在开发配置中对 `rquickjs-sys` 使用二级优化。相同测试配旧二进制复现，改用新二进制通过，包括工具发现和结果回传。
- Windows x64 与 ARM64 的 MSVC 目标均通过默认特性和 `--no-default-features` 两组 `cargo check --locked --all-targets`，覆盖 Core、ACP、客户端、宿主、私有文件、沙箱和 Tauri 桌面。Core 与宿主还单独启用 `husk-core/wasm` 通过检查。默认特性包含语义模型和 WASM。交叉检查使用 Zig 辅助编译 C 依赖，并设置 `ORT_SKIP_DOWNLOAD=1`。未下载 Windows ONNX Runtime 二进制，未验证最终链接或执行。
- 本机用 PowerShell 7.7.1 解析 Windows 检查脚本并测试其判定逻辑。每组逐项核对关键用例，即使同组其他测试通过，空跑、忽略、改名和非零退出仍会阻断。脚本也拒绝错误平台。Windows 两个架构分别在打包前运行原生脚本，发布任务要等整个构建矩阵成功。
- Tauri 前端通过类型检查、152 个文件中的 1,526 个测试和 Vite 生产构建。丢失回复时，前端只按原请求编号查回执，遇到中断、失败或取消不会显示提交成功或重新发送。测试期间 jsdom 提示缺少 Canvas 实现，构建提示部分分块超过 500 kB。

### 故障复验

- macOS 强化运行时的本地签名包曾在执行 WASM 时两次因 `CODESIGNING Invalid Page` 被终止，未打包的程序不能复现。签名进程内的 WASI P1 工具改用 [Wasmtime Pulley 解释器](../../crates/host/src/session_manager/views/connectors/wasm.rs)。每次调用创建独立实例，无预打开目录和继承环境变量，最多 1,000 万单位 fuel、256 MiB 线性内存和每路 64 KiB 输出。没有增加 JIT 或未签名可执行内存权限。已验证读入请求、环境隔离、无限循环中止和内存上限。发布流程从只读挂载的 DMG 中运行插件和 Worker 检查。
- 用刚复制到临时用户目录的 Node、Rust 工具链运行 [Worker 工具解析测试](../../apps/worker/tests/code_mode_runtime.rs)。Debug 和 Release 都曾在三个进程共用的 5 秒测试时限处超时。脱离 Worker 的独立沙箱首次启动三个进程耗时 4.37 秒，第二次为 0.15 秒。现在分别验证三个工具的首次调用，再验证一次连续三次调用及逐次审批。每次执行仍限制 5 秒。两个签名包各用两份全新的工具链副本复验，四轮均通过。安装版运行时限和权限保持不变。
- 在 40 条、每条约 900 KiB 的历史中，旧的窗口恢复会生成 36,867,045 字节的响应。修复后，`recover_view`、`history_raw`、`inspect`、`history` 均用 5 页读全，逐条核对内容、回合偏移和原始记录锚点。另有 4 条中断请求，按稳定顺序展示前 3 条，核销后补位，错误或重复确认会被拒绝。
- 20 条大工具结果的文件变更页只包含 19 条成功结果，工具页保留失败在内的全部 20 条。两者各用 5 页读全。测试覆盖同名工具调用编号复用、空页继续、跨会话游标和快照发生变化。相同测试也在只读镜像的 Release 包执行。
- 事件传输使用 1 MiB 的合成回复。快窗口收到完整回复并确认持久回执后，慢窗口停留在同一个 `AssistantMessage` 的中间。强杀核心，确认该连接的尾部没有换行。macOS 收到 16,384 字节，Linux 收到 219,264 字节。换代重连后，相同请求编号只对应原回合，主对话仅发起一次模型请求，恢复出的回复逐字节一致。这项测试已加入 Unix 检查脚本。
- 独立的 macOS 32 MiB HFS+ 测试卷和 Linux 虚拟机的 64 MiB 内存盘均实际写满。受理前检查队列编辑、普通回合和入队失败。释放空间后核对无任务、无虚假回执，重启后仍能读取原记忆。受理后由合成设备领取操作，再写满卷。Core 未重启时就能查看同一回合的中断证据，重启后仍能读取原输入。重复请求、重复核销和错误回合不会再次执行。
- 模拟替换失败时留出可写入小回执的空间，验证历史提交失败不能被单独的失败回执掩盖。模拟队列任务已获得模型回复但保存失败，核对后另存本地记录，模型只接收一次输入。保留副本继续使用明确选择的 ReAct。系统请求退出后，两个会话分别保留副本和重新加载，原队列仍阻止退出，直至显式处理。
- 设置暂时不可写时，旧程序在每次读取执行状态后重置重试倒计时。每 100 ms 查询一次，恢复可写 8 秒后仍显示未保存。现在固定每次重试的时刻，同样的查询负载下能自动落盘、解除阻塞，失败及恢复各提示一次。
- 丢弃缓存，重建 5,000 组已受理和已完成的回执，尾部含未提交的删除和截断记录。按每个提交复制全量索引时，重启并打开会话的单次本机样本为 7.8624 秒。遇到未提交尾部时重读已提交前缀的版本为 0.6066 秒。改为只回滚未提交的位置变化后为 0.4847 秒，单条回执查询为 0.0182 秒。该样本用于定位索引重建开销，未作为延迟阈值。
- [逐条中断测试](../../crates/store/src/files.rs)混合追加、原位替换、修改元数据、两次截断和删除。每条记录在写入换行前和写入换行后分别核对，过期缓存及丢失缓存只恢复最近一次完整提交。缓存回填仍会在写锁下重新核对。另在[临时导入的资料](../../apps/core/tests/storage.py)中构造 [128 份固定随机种子的日志](../../apps/core/tests/history_fixture.py)。macOS Debug、Release 签名包和 Linux ARM64 虚拟机均通过。先确认首次读取前无缓存，再核对生成的每个索引恰好停在第 13 代最后一条完整提交的字节边界。首次读取与重启后分别校验标题、完整消息和 384 份回执。
- 慢 Hook 曾超过内核的两秒时限，输入被直接交给回环模型。复现后将托管插件的校验、进程启动和同一事件下的多个命令计入共享预算，提前 200 ms 返回明确阻断。慢输入没有到达模型，慢工具没有创建目标文件。正常 Hook 仍能读取标准输入，无法读取私有资料。开发构建优化 `sha2` 0.11，保留完整文件校验。单核 ARM64 虚拟机独立运行的正常 Hook 端到端样本由 1,974 ms 降至 387 ms。此测量含轮询及收尾，不等同于 Hook 的内部时限。

## 实测性能

在同一台 macOS ARM64 主机上交替运行 7 轮。对照程序由迁移前的 `husk-host` 与[基准适配器](../../apps/core/tests/fixtures/embedded.rs)构建。两端使用同一路径、相同调试特性、同一回环模型和相同的 5,000 轮合成会话。日志共 10,000 条消息，6,123,359 字节，末尾含未提交的历史截断及半行消息。每轮恢复相同起点，重建索引并读取最后 50 条。表中数值为中位数。

| 指标 | 进程内宿主 | Core 与本地通信 |
|---|---:|---:|
| 启动并连接活动会话 | 878.872 ms | 476.213 ms |
| 首次侧栏与历史数据就绪，含启动 | 1,262.799 ms | 506.697 ms |
| 重复读取一页 | 192.871 ms | 29.678 ms |
| 接收审批拒绝 | 42.468 ms | 45.148 ms |
| 接收取消 | 0.039 ms | 0.085 ms |
| 采样时驻留内存 | 42,656 KiB | 49,056 KiB |
| 峰值驻留内存 | 66,320 KiB | 72,688 KiB |
| 采样时线程数 | 9 | 8 |
| 首次读取阶段累计写入 | 921,600 B | 958,464 B |
| 整轮累计写入 | 1,400,832 B | 1,449,984 B |

耗时包括本地请求，未测 WebView 绘制或真实模型推理。内存和写入统计只覆盖被测宿主进程，不包含桌面进程。取消与审批记录到 Core 确认受理为止。峰值内存增加约 6.2 MiB，整轮写入增加 48 KiB。

[对照脚本](../../apps/core/tests/compare.py)的 `--check` 是本次设置的本机回归检查，要求至少七轮。启动、首屏及热页各允许相对基线增加 10%，审批与取消分别允许多 25 ms 和 5 ms。常驻及峰值内存允许增加 25%，线程允许多 2 个，两个写入计数分别允许多 256 KiB。本轮所有指标通过。该检查不用于跨机器比较或承诺发行版延迟。

### 多窗口并发

[压力夹具](../../apps/core/tests/soak.py)启动 8 个订阅端，每两个窗口共享一个项目及会话。四个项目复用相同的会话编号和请求编号。每个请求从两个窗口分别重复提交，核对回执、实际模型调用数与项目边界。RPC 次数包含轮询，随调度变化。

| 平台 | RPC 数 | 独立回合 | 采样时间 | RPC 中位数 / P95 | 回收 24 个项目后 RSS |
|---|---:|---:|---:|---:|---:|
| macOS ARM64 | 19,511 | 1,024 | 85.6 s | 8.3 / 73.7 ms | 91,104 KiB |
| Linux ARM64 虚拟机 | 3,556 | 256 | 7.0 s | 3.2 / 12.4 ms | 87,748 KiB |

两端都核对了关闭无人使用的项目、重新打开后回执一致。该样本覆盖突发并发和项目回收，不能外推为长期内存稳定性。

## 复验

[发布工作流](../../.github/workflows/release.yml)先将标签解析为提交 SHA，再用同一 SHA 调用 [CI](../../.github/workflows/ci.yml) 和[原生平台检查](../../.github/workflows/native.yml)。两项都通过后才开始构建安装包。发布前再次核对标签与打包提交。手动指定尚不存在的标签时，取触发工作流的提交。以下是复验入口，上文的历史记录仅代表当时执行的场景。

### 本地桌面和进程

使用锁文件、隔离目录与回环服务。先做精简构建，再恢复默认特性的程序。Linux 还需要[安装条件](../../apps/core/README.md#worker-隔离)。测试脚本 `windows_ui.py` 指多窗口协议，使用 Unix 套接字。Core 和 ACP 进程测试依赖 Python 断言。启用 `-O` 或关闭断言时会直接报错。

[Unix 检查](../../scripts/check-unix-core.sh)在精简构建中分别运行独立 ACP 与连接 Core 的正常流程，再独立验证故障恢复。内核压缩和开启 `sandbox` 的文件租约测试会逐名核对通过记录。macOS 及已委派 cgroup 的 Linux 还会执行真实 Worker 和两种 ACP 的 MCP 流程。Linux CI 先验证无委派时拒绝启动，再在临时 systemd 服务内以同一非 root 用户运行 `--delegated`。该模式复用前一步的二进制文件。

在 macOS ARM64 上，`./scripts/check-unix-core.sh --default` 会构建默认功能的 Core、ACP 和 Worker，要求实际执行语义加载和 WASM 插件。前端依赖与双浏览器的安装步骤见[前端测试](../../apps/desktop/frontend/TESTING.md#浏览器和桌面窗口)。

```sh
./scripts/check-deps.sh
./scripts/check-unix-core.sh
bash scripts/check-frontend-e2e.sh
nice -n 10 cargo build --locked -p husk-core -p husk-acp -p husk-worker --bins
export HUSK_TEST_ACP_BIN="$PWD/target/debug/husk-acp"
nice -n 10 cargo test --locked --no-fail-fast -p husk-core -p husk-acp -p husk-ipc -p husk-private-fs -p husk-acp-server -p husk-host -p husk-context -p husk-store -p husk-llm -p husk-coding
nice -n 10 cargo test --locked -p husk-desktop --bin husk
nice -n 10 cargo test --locked -p husk-device -p husk-browser --lib
nice -n 10 python3 -B apps/core/tests/storage.py target/debug/husk-core
nice -n 10 python3 -B apps/core/tests/managed.py target/debug/husk-acp
nice -n 10 python3 -B apps/core/tests/pilot.py target/debug/husk-core --faults --measure
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --write-failure
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --event-crash
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --large-history
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --large-tools
HUSK_SOAK_ROUNDS=256 nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --soak
```

在已满足平台隔离条件的机器上运行下列检查。Linux 先在同一构建目录运行 `nice -n 10 cargo build --locked -p agent-sandbox --bin agent-sandbox-launcher`，使用非 root 测试账号和专用 cgroup v2 domain。测试用的 Debian ARM64 虚拟机没有对外网卡，使用用户 1000、系统 Bubblewrap 和临时委派。可分别保留与取消委派环境变量，验证 Worker 正常执行与拒绝执行两条路径。

```sh
nice -n 10 cargo test --locked -p husk-worker --test worker_transport
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --worker
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --worker --editor-first
nice -n 10 python3 -B apps/core/tests/windows_ui.py target/debug/husk-core --sandbox-plugins --require-wasm
nice -n 10 python3 -B apps/acp/tests/stdio.py target/debug/husk-acp
nice -n 10 python3 -B apps/acp/tests/stdio.py target/debug/husk-acp --core
nice -n 10 python3 -B apps/acp/tests/stdio.py target/debug/husk-acp --mcp
nice -n 10 python3 -B apps/acp/tests/stdio.py target/debug/husk-acp --core --mcp
```

磁盘写满测试仅在独立的空白测试卷执行，限制及用法见[存储测试说明](../../apps/core/README.md#验证)。普通运行省略额外卷参数。

### 双版本和 macOS 本地签名包

在已登录图形界面的 macOS 上运行 `python3 -B scripts/check-macos-devices.py`。该[原生测试入口](../../scripts/check-macos-devices.py)在临时 HOME 中分别验证回环浏览器页面、桌面急停和连接临时 Core 的窗口。桌面操作仅使用可取消的等待，模型响应由本机回环服务提供。每项测试都必须返回成功标记。缺少可执行文件、未实际执行、超时或非零退出均视为失败。

在同一图形环境中，使用 Node.js 24 安装前端依赖并构建默认功能的三个辅助程序后，运行[主窗口联调](../../scripts/check-desktop-flow.py)。它用临时目录中的前端构建和本机回环模型，检查拒绝和批准写入后的文件内容，再重启实际应用和 Core 核对历史。测试期间保持屏幕解锁，锁屏可能暂停启动页等待的绘制帧。脚本检测到锁屏时会以非零状态退出。CI 的 macOS 任务也运行这一入口。

```sh
npm ci --prefix apps/desktop/frontend
./scripts/check-unix-core.sh --default
nice -n 10 python3 -B scripts/check-desktop-flow.py target/debug
```

用本地临时签名设置构建两个应用，临时移除正式签名、公证和更新密钥环境变量。`--release-copy` 和 `--desktops` 均使用[独立应用标识](../../apps/core/tests/desktop_wire.py)与临时 HOME，核对副本内四个辅助程序与源文件逐字节相同。主窗口通过显式工作区启动，避免唤起已安装的单实例应用。

```sh
(cd apps/desktop && nice -n 10 cargo tauri build --bundles app)
python3 -B apps/core/tests/profiles.py target/debug target/release
npm --prefix apps/desktop run bundle:macos
app=target/debug/bundle/macos/Husk.app
bin="$app/Contents/MacOS"
release=target/release/bundle/macos/Husk.app/Contents/MacOS
codesign --verify --deep --strict "$app"
python3 -B apps/core/tests/storage.py "$bin/husk-core"
python3 -B apps/core/tests/storage.py "$release/husk-core"
python3 -B apps/core/tests/desktop.py "$release" --release-copy
python3 -B apps/core/tests/profiles.py "$bin" "$release" --desktops
python3 -B apps/core/tests/desktop.py "$bin"
python3 -B apps/core/tests/desktop.py "$bin" --explicit
python3 -B apps/core/tests/desktop.py "$bin" --stable-core target/release/husk-core
python3 -B apps/core/tests/native.py "$bin"
python3 -B apps/core/tests/native.py "$bin" --managed
nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --write-failure
nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --worker
nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --sandbox-plugins --require-wasm
```

双版本测试先由 Debug 启动 Core，核对 Release 无法抢占同一资料。两版 ACP 的普通连接和 `--connect-stable` 兼容入口都写入同一项目。启用 `--desktops` 时核对两个真实 WebView 取得相同的进程号和会话标题。再由 Release 接管已正常退出的 Debug Core 所用的资料，重读已有会话和记忆，并由 Debug ACP 继续写入。该用例不做像素比对。

### Windows 原生

在一次性的 Windows 账号、匹配 CPU 架构的 MSVC 工具链、PowerShell 7.4+ 上运行[检查脚本](../../scripts/check-windows-core.ps1)。Windows 已知文件夹 API 不随 `HOME` 变化，使用正常账号会接触本机资料。脚本和维护测试检查环境标记、系统架构、目录空闲状态及关键用例是否实际运行。

```powershell
$env:HUSK_DISPOSABLE_WINDOWS_RUNNER = "yes"
./scripts/check-windows-core.ps1 -Target x86_64-pc-windows-msvc
```

ARM64 机器单独传入 `aarch64-pc-windows-msvc`。应保留两个架构各自的日志，检查命名管道并发、旧 PID 和代次拒绝、私有票据 ACL、AppContainer 隔离与取消、Worker 通信、ACP 并发冷启动和 EOF、更新目录权限与待安装记录并发写入、安装器接管锁和安装失败后重新连接。通过该检查后才可给出相应架构的原生通过结论。

### 长会话对照

在当前仓库根目录运行。旧源码单独解包到临时目录，不切换当前分支。基准程序会检查临时目录标记，禁止对真实资料运行。

```sh
old=$(mktemp -d)
git archive 88567889 | tar -x -C "$old"
mkdir -p "$old/crates/husk-host/examples"
cp apps/core/tests/fixtures/embedded.rs "$old/crates/husk-host/examples/core-baseline.rs"
CARGO_TARGET_DIR="$PWD/target" nice -n 10 cargo build --locked --manifest-path "$old/Cargo.toml" -p husk-host --example core-baseline --features semantic,wasm
nice -n 10 python3 -B apps/core/tests/compare.py target/debug/examples/core-baseline target/debug/husk-core 7 --check
```
