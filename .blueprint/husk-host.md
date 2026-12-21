+++
owns = ["crates/husk-host/**"]
forbidden_deps = ["app-cli", "app-tui", "tauri*", "ratatui*"]
invariants = ["会话装配是宿主职责，内核与 agent-coding 不感知产品", "沙盒限额是进程级共享真相源：sandbox_prefs::install 同时安装 SwitchableSandbox 与实时 SandboxLimitsProviderSlot；shell 每次 prepare 读取当前偏好，子代理继承共享 provider", "手动模型与编排器共用交互式会话的工具循环和完成条件。无人值守的续跑由 MAX_WAKES_IN_ROW 把关，失控循环由 RepeatGuard 叫停", "记忆注入以 (scope,key) 记账；召回与语义推理不得占用异步 worker", "关联工作区按会话生效，绝不进进程级 sandbox_prefs::LIMITS；只经会话 ctx 的 LinkedRoots 槽注入", "关联根先经 link_policy::validate：不接受 /、$HOME 本身、系统目录、包含应用数据或凭据目录的祖先、不存在的路径", "授权只有一条写路径（links::LinkHub）：写入前校验、读回再校验、带锁读改写、改动刷新该工作区所有活会话", "link_policy::normalize 保留嵌套根：只读父 + 读写子不得合并成父级可写", "ProjectsSnapshot保留build完整列表兼容；sidebar源只搬运项目身份/store句柄与current/office/parked actor覆盖，打开其它store与读取meta必须在manager锁外；不在宿主复制Tauri的分页缓存", "仅sidebar_sources/SidebarProjectSource::row将title与preview（含live）各限512个Unicode标量，提供同一sidebar_text投影供shell覆盖使用；不改store、完整build或标题编辑数据", "live_context 只装饰前台 provider（spawn、reload、fallback 共用装配出口）：每次 chat_stream 从引擎同一 mode/gate Arc 与 LinkedRoots snapshot 渲染可信当前状态，仅改 wire 副本；最新真实用户任务与最新完整采样轮显式保留，其余历史仅复用内核 estimator/fitter 整理，不保护整个用户回合、不重排存活历史；checkpoint 在外看真实历史，context_breakdown 的独立请求 observer 在 live 变换后、warming 前共享 checkpoint 的统计 sink，独立 checkpoint 包装仍观测实际入参；warming 在内捕获实际请求并经无 observer 的侧路重放；不持久化 live state、不升级 Host notice、不向 distill 或 child route 注入父契约"]
+++

Husk 宿主层：把内核装配成产品——会话、命令面、模式表、沙盒偏好。

关键词：session assembly, session manager, session actor, commands, agent mode, sandbox prefs, subagents, child approval, subagent defaults, todo store, office root, system prompt, background jobs, memory distill, recall delta, recall prune, job log tail, semantic recall, turn budget, repeat guard, observation ledger, linked workspaces, link policy, link hub, scope grant

## 职责

- Code Mode 历史：手动会话和编排器先按原工具组筛选历史，再由 `live_context::project_script_results` 在请求副本内按轮次、调用 ID 匹配。已脱敏的脚本结果和图片作为宿主报告跟在同轮直接工具结果之后；省略脚本调用、历史标记误调用及其报错。会话存档与 UI 执行树保留原记录。

- `browser` 在桌面环境注册 `agent-browser` 工具，当前用户任务绑定共享的原生 WebView 标签。请求时检查可见性，执行时再次核对任务和开关，切换会话或关闭访问时取消任务。

- `SessionActor` 在用户回合成功保存后，使用最终回复的模型异步总结[会话标题](../crates/husk-host/README.md#会话标题)。编排器保留提供商和模型的完整部署信息。
- [编排器](../crates/husk-host/README.md#编排器)在同一个 `SessionActor` 内为下一次普通请求选择模型。`Router` 根据会话模式、当前工作和网关确认的完整工具组匹配职责。一次采样消费一次组内结果，连续探索、读取或核对的判断依据限于当前指令，子任务独立。`orch::Session` 持有请求视图缓存和本轮统计。普通会话执行工具、恢复错误并决定何时答复。
- `orch::context` 从权威历史投影目标部署可用的完整工具组，保留当前指令和必要附件。重复的纯读取可在请求视图中去重。私有状态按部署隔离，读取缓存使用前会核对工作区授权和内容。工具清单与实际调用都受当前角色和会话约束。
- `SessionActor` / `SessionConfig` / `SessionManager`（session.rs / session_manager.rs）：装配 provider、registry、ctx、plugins、skills、sandbox、memory
- [会话运行与回收](../crates/husk-host/README.md#会话运行与回收)：管理器负责选择、停放与关闭，实例负责判断能否冷恢复，并在自己的运行时中转发事件。
- 模型元数据：`SessionManager::model_info` 将存储中的占位 provider/model 对解析到当前配置，`configured` 区分真实选择与空配置；provider reload 使用同一模型解析规则。
- `SessionManager::model_info` 分别返回 `supports_fast_mode`、`supports_ultra_fast_mode` 和当前 `active_fast_mode`。`set_fast_mode` 接受 `payload.tier`，取值为 `off`、`fast` 或 `ultra_fast`。宿主核对会话与工作区，预留命令容量后把生效档位写入 `husk:fast_mode`，通过 `fast_mode` 回传。旧布尔值对应默认或 Fast。分叉继承当前档位，重开或切换到缺少该档的模型时恢复默认。运行中的请求保留原配置。
- 回合检查点（checkpoint.rs）：派发 hook 记录真实调用，结束事件按 `ToolCallFinished.call_id` 取回对应记录；未派发的排队取消不占用别的记录，同名调用乱序完成仍按各自身份落盘。
- 工具返回的结构化图片随原结果存档。检查点在下一次请求或回合结束时从原始工具结果发出 `tool.images`，携带调用 ID、名称和图片引用，不传图片数据。重发同一位置的结果只通知一次。
- 命令面（command.rs 的 `UiCommand`、commands.rs 的斜杠命令）与模式表（mode.rs 的 `AgentMode`）；文件引用相对规范化的工作区根解析，缺失文件保留未找到分类。
- `CommandRegistry` 只解释输入开头的一条指令，按空白分隔参数，依次匹配内置、插件、技能。`$name` 只查技能，`/id:name` 指定插件。未知名称提示后按普通消息处理；进入模型的提示词（含展开后的技能、插件和文件引用）经过 `on_user_input`。内置指令拒绝附件，无参指令拒绝尾文；`/remember` 可跨行输入，按全局偏好保存。
- `/clear` 成功提交历史后才广播 `husk:history_cleared`，写入冲突保留当前记录。`/undo` 单独报告成功、跳过与写入失败。两项只接受直接提交。`/model provider/id` 验证配置和提供商后才退出编排器、切换模型并发出 `husk:model_changed`。
- 沙盒偏好（sandbox_prefs.rs）、插件适配（plugins.rs）、子代理宿主（subagents.rs）
- 关联工作区的策略（link_policy.rs）：`validate` 是唯一的准入判断（拒绝 `/`、`$HOME`、系统目录及其祖先、包含工作区的祖先、应用数据与凭据目录及其祖先；系统目录按 canonical 路径比较，包含 macOS 符号链接别名），`normalize` 让列表 canonical、按路径去重（同一路径取更宽的那份，嵌套路径**保留**——`scope_of` 取最具体根，所以只读父 + 读写子必须两条都在，否则等于把父级整棵树放开），桌面目录选择器通过 `grant_directory` 精确关联选中的目录，`grant_target` 保留显式目录，仅对文件推断项目根或父目录，`same_path` 让已消失的目录仍能被取消关联
- 关联工作区的唯一写路径（links.rs）：`LinkHub` 经 `hub_for` 按 canonical 根共享。添加按作用域持锁读改写；切换读写和取消关联经 `update_link_layers` 一并编辑匹配的两层。注册与发布在同一个锁内读取最新状态，跨层写入报错也按实际存储刷新。`listing` 只为管理界面列出两个来源和生效权限，失效路径可移除，工具和提示词仅接收验证通过的目录。
- 子代理的授权范围：装配时建一份 `PermissionGate`，**同一个 `Arc`** 既交给引擎（`set_permissions_shared`）也交给 `SubagentSpawner::with_parent_gate`，所以子代理按本会话的模式与规则跑，中途切模式连已派发的子代理一起生效；`with_child_approvals(true)` 声明这里有人能点卡——没人看的运行（CLI、测试）不声明，子代理就越界即拒。子代理的 instructions 里带本会话的关联根清单，否则它会以为别的仓库根本不存在
- 授权槽 `ScopeGrantSlot`（session.rs 装配）：内核问「这个路径能给吗」时，actor 把它转给同一个 `LinkHub`，所以引擎的重试立刻能看到新范围。它和 `link_workspace` 工具、以及「拒绝即提问」共用同一段逻辑——一条授权路径，不是三条
- 判决透传：`UiCommand::ToolDecision { request_id, approved, action }` 由 IPC 直接写进引擎的判决槽（不经命令泵），`action` 原样带到 `ToolVerdict`——卡上的「关联（本会话）」靠它变成一次真实授权。写之前先问内核 `deliver_child_decision`：这张卡可能是某个子代理画的，那一下属于它的引擎，而不是本会话的回合
- 子代理模型路由（child_route.rs）：把所有已配置 provider 的模型并入内核 `ChildRoute` 的模型表（父 provider 用裸 id，全部 provider 用 `provider/model`），经 `RoutedProvider` 按键分发；全局子代理默认模型写入路由的 `model`
- 普通子代理显式设置的三层优先级：manifest `model:` / `thinking:` > 全局子代理默认模型与思考等级 > 父会话的模型与等级。模型与思考等级互相独立——一个子代理可以沿用父会话的模型却想得更少。等级在 `install` 里与默认模型一样写进 `ChildRoute`，且必须写在「无默认模型就 return」之前
- 普通子代理的默认限制来自内核常量。编排器只允许明确获授权的调度角色发起独立前台委派。子任务固定使用当前调度部署，拥有独立历史，禁止再次委派。
- 子代理编号：进程启动后先 `reserve_child_ids(max_child_id(...))`，从一个会话已有记录之后开始编号——编号写进 transcript 文件名与会话日志，重用会让新子代理顶掉旧记录
- 后台子代理：`SessionActor` 单独持有会话级 `background_cancel` 并安装到内核上下文；开始新回合只清回合标记。取消、重置与 actor 退出会设置会话标记并终止本会话子代理，通知沿现有 notice/wake 通道返回。
- 系统提示词资产（assets/kernel-system-prompt.md）、办公根目录（office.rs）、待办存储（todo_store.rs）、全局偏好（prefs.rs）。提示里有一段常驻的「如何在需要别的目录时申请」——它必须在没有任何关联时也存在，否则模型不知道这条路
- 会话任务板：`SessionTodoStorage::install` 经内核 `todo::install_shared` 安装可继承的存储槽，父代理与委派子代理写同一份会话记录。任务语义与序列化由 SDK `todo` 定义，宿主负责 session store 的持久化与种子读取；系统提示中的操作约定随工具 schema 对齐。
- 外观布局：`AppearanceSettings` 的全局状态栏字段保存顺序和隐藏项，缺省使用前端模块注册表，模块 id 按原值存储。DTO 与默认值由 `prefs.rs` 定义，Tauri 的补丁合并归其 IPC 层。
- 初始引导状态（`prefs.rs` 的独立全局行 `onboarding`）：记录 `pending` / `completed` / `skipped` 与版本号，与 `default_preferences` 解耦；`should_auto_show_onboarding` 仅在状态为 `pending` 且无配置文件、无已配置模型、无历史工作区时返回 `true`，老用户升级不自动弹出。
- 提示词缓存布局：固定指令在前，可刷新目录与会话上下文在后；mode / permission / linked roots 不改写出生系统提示，由 `live_context` 在每次前台请求中从引擎共享槽生成可信 system 说明，仅修改 wire 副本。`foreground_provider` 统一 spawn / reload / fallback 的 `checkpoint(context(warming(provider)))` 装配：checkpoint 只看真实历史，warming 捕获并重放实际 wire 快照；独立 compaction / distill / child route 不注入父 contract。动态路径在 JSON 引用前后均脱敏；附加状态后的消息预算复用内核 estimator/fitter，仅整理 wire 副本，完整状态和最新任务/输出不能静默截断。mode/gate/roots 各槽及已生成的 schema 不是跨槽原子快照，不从 schema 推断模式，不在宿主重建 registry。每条消息相关的记忆作为隐藏 user 行随消息发送；会话在回合结束与历史改写时通知保活（`WarmingControl`）
- 上下文压缩：会话日志与恢复检查点保留原始消息，`CompactedMemory` 标记历史前缀的摘要边界。普通会话在检查点之后通过 `model_history` 选择固定提示、最新有效摘要、当前任务和近期证据，再注入实时状态与召回。编排器按同一边界组织该部署的请求。重试、分叉、导出与分页读取原始记录，回退越过边界时相应摘要随之失效。
- 请求预算：内核 `message_budget` 扣除输出预留与工具定义。普通会话只在请求副本上裁剪，保护当前用户任务、追加指令、最近完整工具组和确认偏好。必需内容过大时拒绝发送。摘要为空、超限或没有缩减上下文时保留历史，失败后隔一轮在接近上限时自动重试一次。
- 根会话和子代理各自用 `ObservationLedger` 记录已查看内容。手动压缩成功、自动压缩所在回合结束或回退历史时清空对应账本。手动和自动压缩都按压缩后的估算更新占用并清除旧缓存计数，实际采样用量随后覆盖估值。
- 手动、自动压缩及中断恢复的 `Compacted` 标记在原有计数上保存当时引擎的 `context_window`。按本回合前已有的标记数区分新旧记录，避免插入 `CompactedMemory` 后用当前容量覆盖早期统计。
- 召回在阻塞池上跑：`run_prompt` 把召回整段交给 `spawn_blocking`——语义模型就绪后第一次召回要补算整库向量，那是秒级 CPU，不能占运行时 worker
- 会话身份：`conversation_key`（本机随机盐 + 持久化会话 id + 工作区；盐存在全局行里，存储不可用时退化为进程内随机）传给本会话的每个 provider 构建点——会话 provider、降级链、后台 provider、子代理路由，重建时路由键不变
- 计数广播（`history_counts` / `emit_counts`）：assistant 行 = 步（一次模型请求及其工具），tool 行 = 调用；轮次取 store 的 `counts_as_turn`，随每次提交与 runs/tasks 一起下发，前端据此重定基准
- 后台任务呈现：会话持有自己的 `BgRegistry`，订阅其变更并下发全量快照 `Custom{kind:"husk:bg_jobs", payload:{jobs}}`；完成通知只进内核 notice 通道（模型侧），界面状态只走快照。每次变化时把记录（`bg_record`：快照 + 每个活任务的日志尾部 `log_tail`，`BG_RECORD_TAIL_LINES` 行、`BG_RECORD_TAIL_BYTES` 字节封顶）写入 store；actor 退出前再写一次，因为注册表随后会删掉日志文件。任务进程与日志文件随会话消亡，记录与日志尾部不随。推送给界面的快照不带日志尾部
- 后台任务记录跨进程：actor 启动时读入上次的记录（`restored_bg_jobs`：仍在跑的按「应用已退出」、全部标 `restored`、id 加 `@<started_at_ms>` 后缀以免与本进程从 `bg-1` 重新编号的任务撞车，只保留最近 `BG_RECORD_CAP` 条），之后快照、展示与落盘都是「记录 + 活注册表」，新进程的任务追加在旧记录之后而不是覆盖它
- 后台任务唤醒：notifier 在推送通知后 poke 一个唤醒通道；`run()` 在空闲时把通知变成一次自发的回合（`Engine::run_notice_turn`），用户提示优先于唤醒，唤醒回合不产生 user 行、不进记忆蒸馏。连续唤醒以 `MAX_WAKES_IN_ROW` 封顶、用户发言后清零，超出后通知留在通道里随下一次提示送达，无人值守时任务链不会自行续跑
- 回合预算：装配内核后调 `set_max_tool_rounds(usize::MAX)`，普通交互式会话不设轮次上限。一次大规模重构本来就可能跨几百次工具往返，而内核到点会收走工具逼模型「汇总已有信息」——对改代码的任务等于改到一半停手。真正设界的是上下文窗口（每次请求的压缩与预算检查）和用户的取消；无人值守路径另有唤醒预算管着。轮次计数不是「agent 走偏」的信号，重复同一次调用才是——那个检查在 `repeat_guard.rs`
- 循环兜底（repeat_guard.rs）：每会话一个 `RepeatGuard`，作为 hook 的 **local 层**装在 `HookChain::layered` 里（不是插件，`reload_plugins` 不会把它换掉）。同一个工具 + 同样的参数 + 同样的输出连续出现到第 4 次结果后，下一次同调用在 `before_tool_execute` 被拒绝，并给出「换办法或报告阻塞」的指引。streak 只认**连续**：中间任何别的调用（尤其是一次编辑）都会清零，所以「改完再跑同一个测试」不会被误判
- 记忆蒸馏：`build_distiller` 是唯一构造点（spawn / `SetMemory` / 模型切换共用），`DistillCtx` 随会话模型更新，所以归纳用的是当前模型；回合记录带上最终回答（`last_reply`）作为归纳证据；每次蒸馏的 token 经 `distill_record` 写进 store 的侧通道，统计页可见但不计入会话用量
- 语义召回（`semantic` feature）：`SessionManager::spawn_at` 与 `set_memory_prefs` / `set_semantic_recall` 统一经 `apply_semantic_switch` 调 `agent_context::memory::semantic::set_enabled(memory_enabled && semantic_recall, data_dir/models)`——编码器只在两道开关都开时加载，关记忆即关编码器；本 crate 不直接依赖 fastembed，`semantic` 只是转发到 `agent-context/semantic`

## 不做

- 不复制内核逻辑；行为变更先落在 kernel 或 agent-coding
- 不被任何前端反向依赖（前端依赖它）
- 不自己实现嵌入：模型与服务都在 agent-context
- 不把整表召回或语义推理放在运行时 worker 上
- 不在宿主侧重写工具描述：工具职责与能力属于 agent-tools-*；这里只加与本次对话相关的注记
- 不把关联工作区放进进程级 `sandbox_prefs`：那样一个会话的许可会漏给同进程的所有会话
- 不复制一份授权逻辑：`link_workspace` 工具、越界卡片的按钮、composer 菜单，走的都是 `links::LinkHub` + `link_policy`
- 不让授权只对一个会话生效：写授权就等于写「这个工作区的活会话都该知道」，`refresh` 是唯一出口
- 不替子代理决定能做什么：范围来自本会话的门，宿主只负责让它落地并把人能看见的卡接到人手上

## 对外契约

- `SessionManager` / `SessionActor` 以 `UiCommand` 驱动、`UiEvent` 回流；`base_registries()` 组装完整工具集（观察工具经 `agent_coding::observe::{read, grep, list, bash}` 包装以追加注记；记忆读写工具 `remember` / `memory_search` 同在这里注册）。观察包装**不得**把 `ToolError::OutOfScope` 拍平成 `Failed`——那会把授权卡吞掉
- 关联工作区：`links::hub_for(root, paths)` 交出该工作区唯一的 `LinkHub`；`LinkHub::{effective, layers, listing, grant, grant_directory, revoke, set_access, register, refresh}`。`Layer::{Session, Workspace}` 由卡片 action id 决定（`link:session` / `link:workspace`，未知 id 一律拒绝）。`persist: true` 写工作区偏好（该工作区的每个会话都继承），`false` 只写本会话文件。取消关联会把两层里同一路径都删掉——「取消」的意思是这个会话不再能到达它
- 斜杠命令 `/remember`（全局作用域）、`/forget`（两个作用域）、`/memory`（列出 persona 并标注作用域，`/memory purge` 走 `MemoryStore::purge_polluted` 迁移旧库）
- 子代理默认：`SessionManager::set_subagent_model` / `set_subagent_thinking_level` 各写一份全局偏好，并一起经 `broadcast_subagent_defaults` 推给每个活/挂起 actor（`UiCommand::SetSubagentModel` / `UiCommand::SetSubagentThinking`）；空值表示「跟随父会话」
- 子代理清单：`subagents::render_manifest` 写 `model:` 与 `thinking:` 两行；编辑器拥有的 key 先从 `existing` 里剔除，其余原样保留，所以保存不会丢手写的 `tools:` / `readonly:`。`read_subagent` 回读两者
- 后台任务：`SessionManager::bg_registry(root, id)` 交出会话的 `BgRegistry`，前端适配层据此读日志与控制（kill / pause / resume / remove），不经 actor 命令泵，回合进行中也即时生效；界面上的 kill 会以「被用户停止」的通知告知模型
- 后台任务列表：`bg_jobs_for_display` 在 actor 存活时给「恢复的记录 + 活注册表」，否则直接读记录文件并按同一规则恢复。记录态只能整条删除（`remove_bg_record`：actor 存活时只认恢复条目、命中才返回 `Some`，否则交给活注册表），不能暂停/终止；日志只剩记录里保存的 `log_tail`
- `SessionManager::active_store()`：交出当前工作区的 `SessionStore` 句柄（无工作区时 `None`），供适配层在管理器锁外做整份日志的读取（如 `SessionStore::tool_results`）
- 侧路流量（蒸馏、缓存预热）一律走不带 usage observer 的 provider 实例（`unobserved_provider_from`），只有前台回合写会话的 cache-write 计数
