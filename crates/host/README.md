# husk-host

Husk 的会话、检查点、编排与工具授权由宿主装配。桌面和 ACP 分别通过 [husk-ipc](../ipc/src/lib.rs) 连接 [Husk Core Daemon](../../apps/core/README.md)。Core 持有会话实例，桌面和 ACP 入口只发送请求并消费结果。开发版、正式版和默认 ACP 使用[同一资料目录](../../apps/core/README.md#资料目录)。工具访问仍按调用者和工作区检查授权。

## 系统提示词 v3

[固定契约](assets/kernel-system-prompt.md)说明身份、授权、执行与工具选择。宿主限制始终生效。模型在这些限制内依次遵循当前用户要求、仍适用的用户指令和项目约束。技能只指导当前任务，历史记忆和文件内容不能授予权限。会话模式决定可用工具，权限门控、路径校验和审批在工具执行时生效。

| 请求内容 | 来源和更新时机 | 生命周期与预算 |
| --- | --- | --- |
| 系统契约 | 内置 Markdown | 固定前缀，没有日期和项目占位符 |
| 用户和项目指令 | 配置目录及项目根的 AGENTS.md、[命名规则](src/rules.rs) | 宿主拥有的提示词在打开和回合开始时重建。规则按完整条目内联或保留索引 |
| 实时状态 | [LiveContext](src/live_context.rs) 从当前模式、权限、关联目录和本地日期生成 | 每次前台请求生成新的 System 消息，覆盖旧快照 |
| 工作区和能力摘要 | [SessionPrompt](src/session_prompt.rs) 在打开时记录 Git 摘要，在回合边界更新模块与能力索引 | 隐藏的 User 数据行，按实际工具可见性和目标模型的剩余预算选择完整条目，不写入历史 |
| 相关记忆 | [记忆账本](../context/README.md#记忆的使用) 按当前任务查询，核对版本与有效性 | 仅当前请求可见，保留已确认偏好。当前证据和历史记录冲突时核实并说明差异 |
| 对话和工具 | 会话历史及压缩边界 | 保留任务、最新调用和结果的关联，按供应商协议回放推理状态 |

工作区根路径由实时状态提供。开场 Git 摘要只说明打开时的分支与脏状态。修改前需要核对当前状态。宿主不再扫描目录树来生成提示词。模块信息来自已声明且可以读取的成员清单，合计最多展示 12 项。Cargo 支持显式路径、`apps/*` 和 `crates/*`，读取成员清单前先按 `workspace.exclude` 排除本地原型等目录。根目录 `package.json` 的 `workspaces` 支持数组和 `packages` 对象形式，可识别显式路径、`packages/*` 和 `apps/*`。遇到否定模式时跳过这份 Node 索引。其他项目和未列出的模块可通过目录、文件与符号工具继续探索。

能力摘要不包含技能正文。用 `skill(list=true, query=...)` 搜索完整元数据，用 `skill(name=...)` 加载操作步骤。用 `context_lookup(agents=true)` 查子代理，两个目录均可传 `offset` 翻页。用 `context_lookup(rule=...)` 按索引名称读取规则，无须授予配置目录访问权。工作区同名规则优先。常驻规则超出内联预算时须在执行前读取，范围规则在修改匹配文件前读取。

Goal 模式通过 `ask_question` 确认目标与验收条件。宿主要求 [goal_complete](../coding/src/goal.rs) 同时提供非空的 `summary` 和 `reported_evidence`。缺失或全空白时工具返回参数错误，模型可补交。最终报告标注依据由模型自报。宿主无法仅凭字段判断用户是否同意目标或验证是否充分。

### 请求预算与诊断

普通请求和[编排请求](src/orch/context.rs)都使用内核的消息预算，先为生成和工具定义预留空间。工作区与能力摘要只使用完成历史选择后的余量，最多占消息预算的十二分之一，上限约 1,200 Token。必要状态和当前任务无法容纳时请求失败。缩减只影响请求副本。压缩、蒸馏和子代理不会继承父会话的实时状态。

[请求观测](src/context_breakdown.rs)在供应商适配前统计消息和工具。在标题栏打开「上下文窗口 → 来源明细」可查看最近一次实时请求各来源的原始估算和相较上一次请求的变化，包括已移除的来源。首次采样不标记变化。历史会话只保存大类统计。启用该模块的 DEBUG 日志也可查看各来源的 Token 估算、相较上次请求发生变化的来源及预算裁剪。变化检测只在内存比较指纹，日志不包含原文或指纹。按来源的统计采用内核同类估算，文本分段和供应商序列化会带来误差。输入、缓存命中及未命中以供应商返回的用量为准，缺少缓存读数时无法推算命中率。前缀相同不保证服务端命中。

迁移会重建旧版宿主提示词，保留自定义提示词的兼容标记。缓存键、供应商专用参数和推理回放继续由 [husk-llm](../llm/src/rig_bridge.rs) 管理。运行 `nice -n 10 cargo test --locked -p husk-host --lib workspace_scaling_probe -- --nocapture` 对比不同文件数的模拟请求。该测试不调用真实模型。

## 侧栏浏览器

用 `/browser 搜索今天的天气` 指定内置浏览器，用 `/computer 在 Chrome 中搜索今天的天气` 指定桌面应用。也可以直接在主窗口描述任务，模型根据当前可用工具选择[本轮操作环境](../../apps/core/README.md#原生设备)。

点击对话、工具记录和 Markdown 预览中的网页链接，或从「工作区工具 → 浏览器」打开地址栏。网页和文件、改动共用右侧栏，直接在系统 WebView 内显示。macOS 标签使用本机 Safari 主、次版本补全 UA；版本不可用时和其他平台使用系统默认 UA。标签行的 `+` 新建页面，标签左侧的图标显示加载进度。关闭标签会销毁页面，关闭最后一个网页返回工作区工具。收起侧栏或切到设置可保留页面。浏览器使用临时存储，跨标签登录共享取决于系统引擎。浏览器开关在「设置 → 智能体 → 浏览器」。

悬停或聚焦网址栏可查看站点信息或在系统浏览器中打开当前网址。站点信息显示连接协议和已知限制，不读取 Cookie。更多菜单提供页内查找、打印和缩放。

在当前会话发送 `/browser 按我刚填的条件查询，把表格整理出来`，也可以在指令中明确指定内置浏览器。智能体在这个标签上操作，保留已有输入、登录和滚动位置。也可以直接要求打开指定网址。仅在当前会话实际打开网页时自动展开侧栏，优先使用空白标签，已有页面保留。用户随时可以继续使用同一个网页。

开启「允许智能体操作网页」后，当前窗口可按回合借用对应会话的页面。工具先经过会话权限检查，再由发起请求的原生窗口执行。关闭「允许智能体操作网页」保留网页，关闭「启用浏览器」会关闭所有标签。旧版远程令牌只在用户确认清理后才从系统钥匙串删除。

Core 的设备通道允许打开网址、导航、快照、查找、表单操作、等待、截图、文件传输和按页提取。通过 [`browser_tabs`](../browser/README.md) 可列出当前会话的标签。选择或关闭标签时，浏览器需要有可见网页。每批最多 12 步。用户在网页内键入、点击或滚动后，未完成的动作作废，空闲约 1.5 秒后重新观察。收起侧栏或菜单遮挡时暂停，原标签重新显示后先观察。用户切换标签或会话、停止或结束任务会中止旧操作。网页弹出新标签时保留等待和重新观察能力，丢弃旧批次的剩余动作。内嵌框架加载不改变主标签绑定。写操作回执不明时请先核对页面结果。

浏览器状态条运行时显示 Orb，等待用户操作时显示暂停图标，等待敏感输入时显示锁。「停止」仅中止当前网页任务。开启系统减少动态效果时 Orb 静止。

点击网页外的 Husk 输入框时，单纯失焦保留有效的网页元素引用。网页已有焦点时，智能体点击普通可编辑文本框会先聚焦该控件；键盘焦点在别处时，驱动不会主动移回网页。历史记录和下拉列表是否在失焦时关闭由网站或系统决定。

「显示虚拟光标」默认开启，沿用旧版元素高亮的开关状态。光标只在侧栏网页内显示。智能体操作控件前会将它滚入可见区域，光标从上一个位置移动到目标。宿主等待约 450 毫秒后复查任务和页面，再执行操作。平滑移动和点击反馈可独立关闭。用户接管、切换标签、截图或任务结束时会清除光标。

网页操作可能提交表单、发送附件或删除内容。请只在可信任务中启用网页操作。密码、验证码、跨域框架、Canvas 坐标操作及需要真实手势的控件请直接在原页完成。

macOS、Windows 和 Linux 的侧栏浏览器分别通过 WKWebView、WebView2 和 WebKitGTK 截取网页视口和可见元素。网页截图只读取当前网页视图。截图前最多等待 3 秒让输入或加载结束。普通输入结束后可直接截取视口。元素截图需要有效引用。敏感输入期间禁止智能体截图，取图前后页面或范围变化时丢弃图片。

上传只接受[项目的工作区私有目录](../../apps/core/README.md#资料目录)下 `attachments/` 内的单个文件名。下载只接受当前网页的同源链接，不跟随重定向，保存到同一目录的随机 `.bin` 文件。单个文件上限为 4 MiB。浏览器原生的任意下载仍被禁用。[实现与测试](../browser/README.md)

## 会话目标与删除结果

会话以工作区根路径和正编号共同定位。新建指定工作区，打开、删除、分叉和分页同时指定编号。桌面端保留发起操作时的目标；导航变更取消旧确认，迟到的结果只更新原目标的缓存。显式指定其他项目的置顶、归档和重命名仍作用于该项目。项目置顶或全局置顶都会保留空会话。

`SessionManager` 将编号分配和初始化错误返回给调用方。删除被未决执行视图拒绝时，会话继续可用。写入[删除标记](../store/README.md#session-identity-and-deletion)后，`agent_session` 的删除回执包含 `deleted` 和 `warnings`。清理失败或下一会话加载失败时仍移除已删除的缓存；后续视图读取失败还会返回 `view_failed: true`。

## 命令受理

窗口提交的工作区、会话编号和实例由 Core 核对。每个窗口持有独立的 `SessionView`，同会话共享执行者。带请求 ID 的输入、入队、插话、重试和撤销进入[请求受理](src/session_manager/views/requests.rs)，重复 ID 依据持久回执处理。设备操作还绑定窗口和导航版本。审批、回答和取消直接到达目标实例，避免排在正在等待用户的命令后面。

队列变更在同一把队列锁内先写盘，再更新内存和发送 `QueuedPrompts`。入队先预留唤醒容量；替换须携带原有序列表 `expected`，过期编辑返回冲突。消费写盘失败时保留待执行项。重新打开会话可从存储恢复队列。

## 会话运行与回收

桌面导航只改变发起窗口的订阅。项目和会话仍有其他订阅者、运行中的工作、未保存历史、待审批问题、排队输入、后台进程或未决执行视图时保留实例。Core 定期回收无人使用的空闲工作区，再打开时从存储恢复。关闭编辑器连接会取消其专属回合。取消不会撤销已经执行的外部操作。删除会话先提交删除标记，随后才停止实例。

实例独占 Tokio 运行时，事件转发任务复用该运行时。`SessionEvents` 的接收方先检查 `SessionEvent::attached()`；按工作区、会话编号和 `ChildOwner` 核对事件归属，才能改变当前实例的状态。前端寻址仍用工作区和编号。

Core 处理桌面查询时，在管理器锁内取得存储句柄或工作区快照，锁外读取 Git、历史页、回放、导出记录和文件清单。需要更新选择时先复核目标。项目切换即使最终回到同一路径，也要核对存储实例。

## 会话标题

新会话先用首条用户消息（剥离命令前缀、技能包装与内联引用块后的正文）的前 40 个字符作临时标题。每次用户回合成功保存并有最终文本回复后，宿主会在后台另发一次可能计费的模型请求。标题按用户的语言概括当前话题与结果，最多 40 个字符。请求只带经过脱敏、剥离命令/包装并截短的原始标题、本轮需求与最终回复。侧栏在刷新时显示新标题，排序和回复预览保持原样。

手选模型沿用当前提供商和模型。编排器会话使用给出最终回复的部署。宿主从 `Minimal` 起选择最低可用的非关闭思考等级，按模型配置映射到提供商的实际值。没有可用档位时省略推理参数。请求关闭工具和加速，独立于主对话的历史、思考设置与用量显示。

手动命名的会话会跳过生成。清空自定义名称后，从下一次成功的用户回合恢复自动命名。通知唤醒、取消和失败的回合也会跳过。若生成失败、超过 30 秒或返回空白或多行文本，保留现有标题。切换会话后，结果仍归原会话，写入受[会话存储校验](../store/README.md#automatic-session-titles)保护。

## 编排器

在「设置 → 模型」的「模型」标签管理提供商、模型和降级链。切到「编排器」，展开浏览、推理、执行或调度，选择提供商、模型、推理等级、工具权限和可选的备用模型。「为未配置角色使用此模型」可填充空缺。切换标签保留草稿，点「保存」后新任务使用已校验的配置。每个主备目标都可能接收任务上下文，请确认提供商有权处理这些材料。

在聊天输入框的模型按钮中选择「编排器」即可启用。未配置时可直接打开设置。选择「模型」进入「模型与思考」，选择具体模型会恢复手动模式。思考等级和[加速档位](../llm/FAST_MODE.md)仅用于手选模型。编辑模型时可以分别配置 Fast 和 Ultra Fast。进入「模型与思考」的「思考」，通过闪电按钮切换当前模型可用的档位。

### 如何选择下一次请求的模型

[宿主](src/orch/routing.rs)根据当前模式、正在做的工作和已完成的工具组选择下一次请求的模型。一次普通回复可以直接结束。缺少其他依据时使用执行模型。

临时列一次目录或搜一次关键词，通常沿用当前角色。直接调用和 `batch_execute` 内的子调用都按网关实际授权并成功完成的操作判断。钩子改写参数后，以实际读取的文件为准。读取同一文件的不同范围只算一份材料，失败或被拒绝的子项保留在工具结果中，供模型处理。

| 角色 | 常见依据 |
| --- | --- |
| 浏览 | 尚未读到源文件，已完成多项不同的目录查询或搜索。重复同一查询只算一次 |
| 推理 | 同一次调查中读到了多个不同文件，或需要分析执行失败、处理图片或计划模式的工作 |
| 执行 | 实施修改、运行命令、继续核对执行结果、响应新指令，或当前材料超出其他角色的能力 |
| 调度 | 普通待办中建立了父子关系，或独立委派已返回结果 |

例如，先列目录再读取两个不同文件，无论分开调用还是放在同一批次，都可以转入推理。用过的选模依据随即清除，原始内容仍在会话历史中。接着定点读取单个文件时，可以回到执行角色继续修改。修改后的连续读取和搜索保留执行能力。新指令会清除上一次调查或核对的临时判断依据。

浏览、推理或调度需要可用的工具。设为「不使用工具」的角色会跳过，Plan 和 Goal 还要求这些角色的工具权限为「跟随会话」。执行角色按自身权限工作。目标必须能处理本次请求的必要附件、窗口和推理等级。

先尝试角色的主模型，必要时按配置顺序选择合格的备用模型。同一角色继续工作时沿用可用的当前部署。若模型已经开始输出，宿主保留收到的内容并报告中断，防止自动重放。

### 会话与权限

[普通会话](src/session.rs)管理工具、授权、审批、取消、检查点和答复。工具错误会随结果进入后续请求。新指令可使未执行的旧调用失效。Plan、Goal 和项目检查按会话规则处理。工具权限可设为不使用工具、只读或跟随会话。角色的权限始终受当前会话及工作区授权约束。

独立委派默认关闭。调度角色设为「跟随会话」后可单独开启。前台子任务使用当前调度部署和独立历史，不能继续委派。角色切换始终在原会话内进行。

### 上下文与用量

[请求视图](src/orch/context.rs)按目标窗口选择完整工具组，保留当前指令、最新结果和必要附件。重复且内容一致的纯读取可以在请求中去重。权威历史保留原始调用和结果，大窗口仍可读取较早的原文。复用读取结果前要核对实际路径、当前授权和文件或目录状态。私有推理及协议状态只在来源匹配时回放。

会话状态 `husk:orch` 保存开关，`husk:orch_rounds` 保存最近一次任务的请求报告。`orch.route` 和 `orch.usage` 记录实际角色、目标、Token、缓存及请求耗时。手动请求通过 `usage.deployment` 标记部署。回合和设置共用 `SessionActor::session_usage`，按父请求保存提供商、模型、上下文窗口和缓存读数。切换模型只改变后续请求。前缀估算与提供商报告的缓存命中分别记录。

运行 `nice -n 10 cargo test --locked -p husk-host --lib orch` 验证会话边界。对照方法见[目标与验收](../../docs/goals/orch.md)。

## Context-aware kernel callbacks

[`SessionActor`](src/session.rs) retains the same `Arc<ToolCtx>` passed to its
engine and supplies it to `HookChain::observe`. Tool/state hook implementations
accept the executing context. Ordinary sessions retain their existing command
hook behavior.

[`CommandAgentHook`](src/plugins.rs) refuses a matching scoped tool hook while
its execution-specific sandbox/profile binding is unavailable. A matching scoped
state hook reports that missing binding and skips the command. This is a safety
gate; scoped command-hook execution and session-mirror suppression require the
host's execution-service integration. Input and response hooks remain session
lifecycle callbacks.

The installed `ScopeGrant` returns an owned boxed future. Its caller awaits
`ToolCtx::grant_scope(...)`; unsupported actions and link-hub errors remain
errors. The link hub retains grant validation, persistence and live linked-root
refresh; sandbox capability checks remain in tool dispatch.
The callback owns its captured handles and strings and holds no synchronous
mutex guard across an await.

The session installs the [coding policy factory](../coding/README.md#turn-policy)
without a captured workspace root. The installed scoped-child service factory
reads the current invocation's trusted private-view marker and builds an
independent Code Mode handler. Ordinary unscoped delegation uses ReAct.

## Legacy session execution views

[`SessionExecutionView`](src/execution_view.rs) owns a private snapshot of a
workspace and its prepared linked roots. A later pure addition is admitted
through the sandbox's checked root batch before the next owned execution.
Rejection leaves the existing snapshot and its leases unchanged. Revocation
still takes effect through the shared grant list. Bound contexts retain their
logical workspace path and shared Host services; workspace file capabilities
operate on the private view. The storage root must exist and satisfy the
sandbox's private-directory requirements.

Every bound context and open file retains a lease. Sealing waits for all leases
to be released. `try_seal` distinguishes pending leases from validation errors.
`publication_blockers` reports the current view's persistent shell services,
background jobs and Serena server with explicit stop operations. Inspection
does not stop healthy services or start Serena; all remaining invocation and
file leases must still be released before sealing.

Views retained after an invocation failure require explicit user authorization
to publish. Later private edits keep that requirement in place. The Host passes
the publication approval source explicitly; user approval still requires current
write access and conflict checks. Failed publication retains the decision state.

After review, publication checks current write authorization
for the entire diff and rechecks it at publication cancellation checkpoints.
Concurrent original-workspace edits remain conflicts in the publication report.
Callers retain the report's recovery material whenever publication is partial.

The view is exercised by the [execution-view tests](tests/execution_view.rs).
On macOS, these include three real isolated services, blocker inspection,
explicit stops, confirmed cleanup and publication into the original workspace.
## Code Mode runtime

Programming sessions keep the normal agent loop and expose an additional
`codemode` tool when the installed worker and preference allow it. Office
sessions and sessions without a worker retain direct tools. The stored setting uses `codemode` or `react` to enable or disable the tool.
Older `code_mode` settings still load. Existing session settings take priority over defaults.

The tool takes a single `code` string containing an async JavaScript body.

```js
const files = await Promise.all(["README.md", "Cargo.toml"].map(
    path => tools.smart_read({ path })
))
return files.map(file => file.split("\n").slice(0, 3))
```

The [worker bridge](src/code_mode/script.rs) uses a tools-only QuickJS worker
in an empty isolated directory. Calls go through the active registry, plugin
router, permissions, approvals, hooks, and workspace write tracker. Completed
effects survive subsequent exceptions and cancellation. Calls still running
at exit receive cancellation and drain before the script settles.

Use `ALL_TOOLS`, `await searchTools(query)`, `await describeTool(name)`, or
`await api(name)` for the active role's tools and public parameters. The gateway
checks permissions again at invocation. Successful calls inform the round router
once, including individual reads within a batch. Concurrent questions share one
visible card. Each timeout starts when its question is shown.

Filter large text inside the script. `image(result)` emits a single image or
a whole group. A group carries `result.note` and an ordered `result.images`
array of host-owned handles. Use `image(result.images[0])` to select the first.
An unknown handle or more than 16 emitted images fails the projection.
Only explicit `text`, `return`, `image` and console output,
duration and errors reach the model. The live chat shows the source and
nested operations. Checkpoints and provider replay redact the source.
Manual and orchestrated requests present archived script output as a fenced
host report with its images, after any direct tool results from the same round.
The request omits redacted calls and attempts to invoke a history marker.
Only `codemode` accepts new scripts. `exit()` ends successfully.
`store(key, value)` and `load(key)` share up to 16 KiB of JSON
in session state. Only successful scripts commit changes to this store.

The app gives each script 30 seconds of cumulative execution time. The clock
pauses while the worker blocks on a host tool, including questions, approvals
and delegated work. Computation still counts while a tool runs in parallel.
Tool timeouts, parent deadlines and cancellation apply throughout. The script
runtime has no ambient filesystem,
process or network access. Direct command sandbox settings apply to tools
called by a script.

### Compatibility with retained views

Only older private views require publication or discard. The chat shows the
recovery controls near the composer when such a view is pending. New scripts
do not create views or consume the legacy journal budget.

Tauri's `code_mode_state`, `execution_strategy_set` and `code_mode_resolve`
address an idle actor by root/session and await its actual result. Publication
decisions also match the view identity and revision. Host-only command messages
have no deserializable `UiCommand` representation. `code_mode.publication`
and `execution_strategy.changed` carry Host state for compatibility with existing clients.
Resolve results include the full publication report in `resolution`; status
exposes the durable `publication_report` and control phase. Applied paths,
conflicts, cancellation and native recovery locations remain available after
handler restart. Recovery-required publication keeps its effects and recovery
material until host reconciliation.

[husk-worker](../../apps/worker/Cargo.toml) 单独构建 `husk-code-mode-worker`。[打包脚本](../../scripts/prepare-core-bundle.mjs)将它与 Core 和 ACP 一起交给 Tauri。Core 通过[宿主运行时](src/runtime.rs)验证并部署 Worker，Linux 还需要可信启动器和委派的 cgroup。各系统的路径、前置条件及降级处理见 [Worker 隔离](../../apps/core/README.md#worker-隔离)。

The session view control and immutable manifests live in
[`husk-store`](../store/README.md#session-execution-views). Dropping an
unresolved handler retains the private directory by container and root identity.
The next handler reopens that directory when every identity still matches. A
mismatch is recovery required and is not deleted. A legacy view records the execution before launching its worker. After it exits, a read-only process-table
query must show that the recorded identity is gone. An unprovable result,
including another platform or a changed boot session, stays a recovery record
and is not signalled. Orphaned directories are not deleted automatically.
Retained manifests include the original file identities and permissions.
Manifests without that inventory require recovery. User publish/discard actions
use the store's user-decision authority and close the durable control before a
new view can take ownership. A sealed conflict or permission refusal permits a
new user decision; an interrupted publication remains recovery required.

The [runtime tests](../../apps/worker/tests/code_mode_runtime.rs) exercise real macOS isolation,
gateway dispatch, human refusal, cancellation, delegation and rejection of the
retired protocol. The worker accepts only the `--tools-only` launch mode.
The same suite can exercise a prepared app sidecar:

```sh
node scripts/prepare-core-bundle.mjs --dev
HUSK_TEST_CODE_MODE_WORKER=/absolute/path/to/husk-code-mode-worker \
  nice -n 10 cargo test --locked -p husk-worker --test code_mode_runtime
```

## Verification

From the workspace root:

```sh
nice -n 10 cargo test --locked -p husk-host
nice -n 10 cargo test --locked -p husk-worker --test worker_transport
```

The suite includes scope grants, plugin hooks, delegation, approvals and
cancellation.
