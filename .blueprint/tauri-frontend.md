+++
owns = ["apps/desktop/frontend/**"]
forbidden_deps = ["tauri-backend", "kernel-core", "kernel-tools"]
invariants = ["会话侧栏每项目/归档筛选默认每页30行；折叠不挂载列表，展开按需读取，滚动到该列表页末约200px才续页；无overflow时仅响应向下wheel或PageDown/End滚动意图，不因渲染/轮询/尺寸变化自动耗尽所有页；错误页不自动重试且不阻挡后续项目，一次滚动意图最多推进一个可加载列表", "右侧 dock 的各视图共用 `dock/panel-ui.tsx` 的工具条、行、药丸、内嵌面与空态语法：工具条 36px 且固定不随列表滚动、列表行 32px、目录行 28px，图标与文字列在各面板对齐；选中标签是带细边框的浮起卡片，窄宽度由既有更多菜单收纳，不改标签顺序与交互", "项目计数、全部全局置顶和跨项目非归档最近6条来自后端全量轻量快照摘要，不能由已加载页推断；活动会话独立恢复，不能用未加载判断不存在或驱逐缓存；成功摘要明确无active且无本地active时结束启动加载并显示welcome，归档仍可展开", "侧栏刷新保留已加载行并按root:id去重；请求单飞且迟到响应按前端代际与后端快照代际丢弃，旧finally不能清除新请求；仅明确sidebar_snapshot_expired允许一次自动恢复，列表等待新generation后废弃旧cursor并只重建已读页预算，连续失效或真实加载错误保留显式重试；续页失败不冻结已加载行刷新，不自动重试失败续页", "侧栏分页的忙碌提示使用约300ms延迟阈值，快速请求不闪烁，不新增toast", "侧栏截断标题仅用于展示；重命名按需读取完整session_title再打开编辑器，不把截断显示值当成完整标题保存", "终端默认和不可用字体的兜底直接使用随包 JetBrains Mono（含 Nerd Mono 图标）；显式系统字体优先于随包字体，最终才是 monospace，不继承应用代码字体；字体选项源于宿主真实 family 列表并优先展示等宽字体，加载失败仍可使用内置字体"]
+++

Husk 桌面端 React 前端：聊天流、会话侧栏、设置与产物面板。

关键词：react, chat stream, plan card, settings, session sidebar, notification center, artifacts dock, background jobs, apply-event, agent-ipc types, changes feed, frontend, linked workspaces, approval actions, command panel, toolbar density, thinking tiers

## 职责

- [主窗口入口](../apps/desktop/frontend/src/app/bootstrap.ts)先从 Core 读取[桌面偏好](../apps/desktop/frontend/src/lib/desktop-preferences.ts)，再初始化依赖这些偏好的界面。首次导入只补充旧 WebView 中已知且尚未保存的项。窗口按键提交修改，Core 串行合并到同一份[原生设置](../apps/core/README.md#资料目录)。断线时记录编辑和删除，重连后读取已保存的值并合并本窗口的修改。恢复 SSH 项目列表不会发起连接。诊断窗口只保留内存状态。

- ACP 占用会话时，聊天页保留滚动、复制和历史浏览，允许编辑草稿，写入操作由会话所有权校验保护。编辑器释放后重新读取视图。只采用当前工作区最新一次 Git 查询的结果。
- 设备主窗口按项目和会话绑定。诊断窗口使用 Core 代次。设备截图按需从会话请求预览，普通文件继续经过工作区授权检查。设备回执只用于绑定通道，侧栏只响应当前会话真实的打开页面事件。

- `browser-panel` 为原生网页和显式选择的 Browser Pilot 共用标签行、导航和地址栏，两个目标独立保留页面。只有 Pilot 使用串流画面和输入转发。侧栏尺寸与可见性同步到原生子视图；设置覆盖时隐藏该视图。macOS 在收展与弹层期间用内存中的单帧画面保留网页，缩放时更新该帧，结束后恢复原视图。

- 「设置 → 模型」内有「模型」和「编排器」两个标签。前者管理提供商、模型和降级链，原样保留已有模型数据。模型行以图标展示输入模态（文本/图片）、思考等级、Fast 和 Ultra Fast；配置思考等级映射即显示思考图标。`OrchSettings` 原地展开四个角色，编辑主备模型、推理等级和工具权限。调度角色的独立委派默认关闭，要求工具权限跟随会话。切换标签保留草稿。
- 聊天工具栏的 `ModelPicker` 用一个按钮切换「编排器」或「模型」。后者进入「模型与思考」，分别打开模型列表和思考面板。选择具体模型恢复手动模式。编排器按钮只显示图标和名称，未配置时通过 `openSettings('orch')` 打开「编排器」。
- 手动模型的思考面板按配置显示闪电入口。仅配置 Fast 时可以一键开关。配置 Ultra Fast 后，紧凑菜单列出默认和可用加速档。等待会话确认时保留原选中项和亮度，阻止重复切换。工具栏用单、双闪电分别表示 Fast 和 Ultra Fast。仅手动切档确认后，图标与间距同步推入、退出。切换会话时，闪电随模型信息原位更新。减少动态效果时立即切换。设置中两档分别保存，各自的「高级参数」独立展开。
- `apply-event` 用父请求的 `orch.route` 或手动请求的 `usage.deployment` 标记用量。实时与历史视图按 `(provider, model)` 匹配报价；只有模型名时须唯一匹配。部署不明或没有报价时保留 Token，隐藏成本。
- 删除与分叉确认绑定发起时的工作区、编号和导航代际。队列编辑提交原有序列表 `expected`，过期请求不得恢复已经消费的任务。
- 渲染 `UiEvent`（`apply-event`）并发出命令；设置页与产物面板
- 前端的 `lib/agent-ipc/` 是 TypeScript 调用层。事件跟随 [Korei 的 agent-ipc](agent-ipc.md)，会话命令与 [husk-ipc](../crates/ipc/src/command.rs) 保持一致。
- 无工作区及工作区无活动会话共用 `WorkspaceWelcome`；活跃对话卡按欢迎内容的本地 inline-size container 决定显隐，阈值由 `index.css` 的 `workspace-welcome` 查询定义。问候、主操作和最近入口独立显示；office 展示最近产物，已有会话空问候与设置统计保持各自布局。
- 两个视图源保持同构：`applyEvent`（实时）与 `viewFromHistory`（重开）必须画出同一条流；新增仅存在于事件里的内容时，历史侧要能从持久化的 args/结果重建
- 审批卡多于一问一答：`ApprovalRequested.actions` 非空时，条带渲染的是那些动作（关联本会话 / 关联并记住）+ 拒绝，点击回传 `decideTool(id, true, actionId)`；为空时维持原来的 允许 / 拒绝。动作的 `id` 对前端不透明，不许在界面上解释它
- 改动面板与会话产物覆盖整个会话。打开长会话时，并行读取历史页和 `changes_feed`，由 `applyChangesFeed` 重建 `changes` 和 `artifacts`。当前页已覆盖整份日志时可省略请求。[readFeed](../apps/desktop/frontend/src/lib/agent-ipc/sessions.ts) 依照游标读取后续页，过滤后的空页也要继续，游标停滞或失效时报错。
- [消息提交](../apps/desktop/frontend/src/lib/agent-ipc/commands.ts)给每个新意图生成一次请求编号。丢失回包只查原回执。重连后核对 Core 代次、会话实例及队列，中断请求留给用户核对。保存冲突时保留当前窗口的本地记录，直到用户明确另存副本或重新加载。
- 主窗口不展示后台进程名、编号和连接协议。[会话界面](../apps/desktop/frontend/src/app/App.tsx)在短暂重连期间保留记录和草稿，暂停发送。需要用户处理时，[桌面调用](../apps/desktop/frontend/src/lib/agent-ipc/invoke.ts)读取结构化错误。只有发送结果不确定时才检查回执，业务错误文本不触发查询。
- 工作区改动按 root 缓存成功快照：初次读取前 `repo:null`，仅明确 `repo:false` 才回退会话改动；失败保留上次成功的文件、仓库判定与时间戳，在 dock（包括零文件工具空态）显示明确失败、初次未读/旧结果可能过期和重试。后续成功清除错误，项目切换只读新 root，迟到结果不得展示为另一项目；这是错误表达修复，不是 Git 扫描阻塞/安全性修复
- `SUMMARY_TOOLS`（`apply-event.ts`）是 feed 工具清单的唯一来源：写工具 + 产物写入/触碰工具，随请求传给后端
- 右侧 dock 是会话产出的唯一侧栏：改动 / 产物 / 后台 / 子代理四个列表视图加一个只读 files 视图，工具落地页是空 dock 的入口；后台视图读 `husk:bg_jobs` 快照，日志按需经 `bg_logs` 拉取，控制经 `bg_control`；输入框上方的任务胶囊与 dock 胶囊并列，点击切到后台视图；任务状态的措辞集中在 `lib/bg-jobs.ts`。各视图的视觉语法由 `dock/panel-ui.tsx` 统一（工具条、列表行、状态药丸、内嵌代码/日志面与空态），`workspace-files` 的文件头与目录行沿用同一高度和间距；面板只提供内容与行为，不各自发明表面样式
- 主回答只从 Markdown 链接目标解析文件。正文和行内代码里的文件名、路径保持原文；用户发送的消息另支持显式 `@` 文件引用。工具行只有路径或网址文字打开对应目标，其余区域切换详情。`features/workspace-files/file-reference.ts` 解析工作区与关联目录中的引用，`chat-stream/markdown-stream.tsx` 在净化前适配合法目标，并保留默认 sanitize/harden。工作区 root 取自 `ChatPage`，请求携带工作区与会话归属及 activation，沿现有回调链打开 `SessionDock` 的 `WorkspaceFiles`；过期归属由页面过滤，重复激活由预览重新定位。
- 编程与工作（office）模式均可使用只读 files 页，changes 保留编程模式限制，策略由 `dock/state.ts` 与 `dock/workspace-tools.tsx` 管理。`workspace-files/workspace-files.tsx` 复用已有读取及异步代际保护，负责源码行列滚动与高亮、Markdown 数字位置切换源码、无效位置和截断范围提示及现有扩大预览入口；预览边界以该 owner 为准。最终文件系统边界由后端 `ipc/workspace_files.rs` 验证，前端引用转换只负责导航。
- 文件树使用 `DOCK_ROW` 及侧栏共用图标列；文件名与预览标题对齐，父目录只占剩余空间。Markdown 的预览和源码使用共享 Tabs，侧栏不足 20rem 时模式切换独占第二行。源码与放大窗口的行号和代码使用用户配置的代码字体。
- 文件管理的 Markdown「预览」由 `workspace-files/markdown-resources.tsx` 独立渲染。资源以当前文档目录为基准，规范化后仍须位于可信工作区内；文件链接复用已有 reader，数字行列沿用源码定位。普通标题片段打开对应文档并提示标题定位尚未支持，本地 URL 查询参数显示明确的不支持原因。本地图片经受限预览 IPC 读取后端验证的 raster 数据，保留 alt、错误与大小限制；无凭据的绝对 HTTPS 图片通过原生 `<img>` 和 `no-referrer` 加载，SVG 限于图片上下文，失败显示错误；HTTP 与其他未授权来源保持占位。安全 width/height 属性传给图片，按真实比例显示并受预览宽度约束，同段图片自然 inline 排列和换行。文件或 root 切换废弃旧响应。小预览和展开预览使用同一策略，保留 `skipHtml` 以及默认 raw、sanitize、harden。
- Streamdown 本地引用插件将 root（文件预览还包括文档路径）放入标准插件 tuple 的显式选项；processor 缓存按插件名称及选项区分上下文。聊天默认解析规则仍由 `file-reference.ts` 的 `parseWorkspaceFileReference` 管理，文档相对资源使用独立入口。
- `App` 按点击顺序执行宿主切换，只有最后一次选择可以发布工作区与会话、揭开加载层。打开结果丢失时，按 `workspace_info` 确认的会话补读 `recover_view`。临时事件缓冲无法证明历史为空，首次加载时保留同一实例在快照之后收到的新消息。输入框、排队消息与子会话插话携带渲染时的 `(root, id)`，拒绝投递时保留输入。
- 「关联工作区」入口在 composer 权限选择器右侧。`useLinkedRoots` 按工作区路径和正会话 id 隔离列表，挂载和打开时重读，忽略过期读取、写入与目录选择结果。`LinkedRootRow` 按宿主返回值显示生效权限和来源，双层同路径只显示一行，失效目录只能移除。新增目录默认限本会话，可在同一行切换为本工作区。写入失败提示原因并重读；读取失败保留最近确认的列表，并提示重新打开菜单。
- 通知中心（`lib/notifications.ts`）：循环通知投递到铃铛与系统通知；后台任务失败按会话记住已通知的任务 id，每个失败只通知一次，前台会话且窗口在前时交给页面 toast。`SystemMessage` 的非空反馈直接进入共享 toast，不投递收件箱、OS 通知或提示音，也不进入实时或回放的会话投影。
- 提示音（`lib/notification-sound.ts`）：agent loop 停下（回合结束 / 等审批或回答 / 失败）时用 Web Audio 合成一段短音，不受窗口可见性门控，也不依赖系统通知开关；`notification_sound` 偏好独立控制
- 通知点击导航：订阅后按序读取后端保留的点击目标，等待启动会话恢复完成再打开目标项目和会话，处理后确认消费。
- 指令面板与聊天流命令标签共用 `composer-bar/commands.ts`。裸 `/model`、`/diff`、`/skills`、`/memory` 只打开本地界面；没有改动时 `/diff` 提示空结果。`/model provider/id` 由宿主校验，当前会话的 `husk:model_changed` 触发模型刷新。
- 指令只在开头补全；选插件写入 `/id:name`，选技能写入 `$name`，正文里也能补全技能。面板按需读取一次技能和插件目录，在本地过滤，文件仍按查询读取。方向键、Tab 和 Enter 只操作已有候选，Shift+Enter 保留换行。失焦、提交或切换会话关闭面板。
- 指令格式或附件不合法时保留草稿。清空和撤销仅在空闲时确认提交；排队指令不能转为插话。收到 `husk:history_cleared` 时复位对应会话的消息、用量和翻页位置，保留队列、后台任务和 Code Mode 状态。
- 输入框底部工具栏按自身宽度分档（`composer-bar/toolbar-density.ts`：宽 / 中 / 窄），不靠元素被动收缩：中档模式按钮转图标，窄档代理模式与权限合并且一个菜单。**只有模型名允许截断**，其余控件一律不压缩

macOS 的 `MainLayout` 以 panel 外框包住透明的 `main-col` 排布层，聊天、右侧 `SessionDock` 和底部 `TerminalPanel` 各自绘制主题一致的不透明圆角工作面。`TitleBar` 是横跨主区的透明统一工具条，顶部与会话侧栏顶栏对齐；外框只在左右和底部留白。圆角取共享尺寸，面板间隙露出同一个外框；具体几何由 `app/layout/main-layout/index.tsx`、`features/chat/pages/chat/index.tsx` 和面板 owner 定义。Dock 的宽度与终端的高度偏好表示可见卡片尺寸，各自的 reveal wrapper 额外承担间隙，关闭时同时收回；拖动本地预览，释放后落盘。终端 reveal 的目标、拖动初值与最大高度都计入同一间隙预算。聊天卡片按可用高度约束内联命令菜单的滚动区，浮动 composer 保持原定位和键盘行为。侧栏开关及面板布局变化保持聊天与 renderer 的节点身份，其他平台继续使用平铺布局。

会话侧栏在各平台均可向两侧调宽，宽度由 `MainLayout` 的窗口私有 CSS 变量保存，导航外层、内层和 `SessionSidebar` 共享该值；收起只将可见宽度归零，展开恢复已提交宽度。最小宽度保留模式按钮与固定操作，macOS 顶栏始终不绘制 Husk 品牌图标、文字，保留原生交通灯占位和模式按钮；其他平台保留品牌。最大宽度受主区可用空间限制，窗口缩小时重新约束，默认值与边界定义在 MainLayout 的 resize owner 中。指针预览按帧合并且保留原输入焦点，释放提交到 DOM，取消、失焦、丢失捕获和卸载恢复已提交值；不写入 layout store 或持久化配置。拖动通过既有 layout resize token 抑制终端中间尺寸适配。左手柄从工具条下方开始，关闭侧栏时隐藏。

`MainLayout` 左侧调宽、`SessionDock` 右侧调宽、`TerminalPanel` 调高及 `SplitHandle` 的 columns/rows 五种入口共用 `index.css` 的 `.layout-resize-grip` 绘制中性胶囊。`aria-orientation` 决定横竖方向，指示位于各自命中区中央，默认隐藏，仅在 hover、真实键盘 focus-visible 或拖动时显示，并遵循 reduced motion。几何、边界、比例与尺寸提交仍由各控制器负责；终端鼠标拖动保留输入焦点，结束、取消、失焦、隐藏和卸载释放拖动状态及 capture。非 Mac 调高命中区与面板内实际可见范围对齐，macOS 使用面板间隙。

背景桥 `app/layout/main-layout/sidebar-glass.ts` 测量整个 MainLayout 根矩形，并将当前主题的 `--husk-panel` 传给原生着色，合并帧更新并在单次在途调用期间保留最新值；根尺寸不变的侧栏开关不更新原生几何。原生准备成功后，`data-sidebar-glass` 打开根节点、布局与侧栏结构表面的透明链；侧栏和外框通过 `--husk-shell-surface` 保留 panel 底色，桌面画面从侧栏及工作面间隙透出，内部顶栏、底栏及项目/产物分组保持透明。业务工作面与卡片保持实色；回退恢复 panel 表面，内嵌几何不变。启动主题、运行时外观及加载层共用壳表面，`WorkspaceLoadingVeil` 隐藏已挂载界面而不卸载会话。卸载恢复当前主题并清理观察器、事件、动画帧和原生视图。真实组件验收入口为 `scripts/terminal-reveal/check.mjs --panels` 和 `scripts/terminal-reveal/sidebar-glass-check.mjs`，原生命令使用 mock IPC。

设置页以同一 WebView 中的覆盖页呈现，工作区保持挂载。macOS 的 `features/settings/pages/index.tsx` 复用 `main-workspace-frame` 作为整页外框，导航与标题条透明。固定外框绘制实色圆角卡片，内层 `[data-settings-content]` 滚动。卡片四边留白，间距和圆角由组件中的共享样式控制。绝对定位的窗口拖动层与 `WindowControls` 保留。原生材质激活且覆盖页存在时，`index.css` 仅关闭下层 MainLayout 的绘制和指针命中，根矩形、私有侧栏宽度与玻璃 owner 保持。关闭设置恢复工作区，其他平台保持平铺表面。设置导航、表单与共享控件沿用各自 owner，覆盖页和 portal 的层级保持 `App.tsx` 与共享菜单定义；真实组件 mock 验收入口见 `scripts/terminal-reveal/README.md`。

侧栏顶部在「会话」之前提供 `新对话`（编程与工作模式共用），编程模式另提供 `自动任务` 与 `插件`，均带快捷键提示（`new-session`、`automations` `mod+shift+a`、`plugins` `mod+shift+p`）：`新对话` 无工作区时回退到创建/选择项目，`自动任务` 打开复用 `.settings-layout` 并计入 `workspaceCovered` 的 `features/automations/` 覆盖页（标题独立一行，「添加」位于工具栏右侧，任务与运行记录均复用可展开 `ItemRow` + `ItemDetail`），`插件` 打开独立的 `features/plugins/` 覆盖页，只包含「发现插件」和「已安装」。MCP 连接器由「设置 → 智能体 → 连接器」单独管理。插件和自动任务复用 `ManagementLayout`。下方保留全局置顶与跨项目非归档最近 6 条「会话」区，「会话」、「项目」与工作模式「产物」分组标题均在文字右侧带旋转箭头并支持平滑折叠（默认展开），编程项目行左侧仅显示随展开状态切换的文件夹/打开文件夹图标。

初始引导覆盖页（`features/onboarding/`）在欢迎阶段以全屏 `GradientASCII` WebGL2 画布（随 `.dark` 切换 `lightMode` 并遵循减少动态效果）配合 `motion/react` 分段入场动效，仅呈现图标、`Husk`、`欢迎使用` 与开始按钮；点击「开始配置」后卸载 `GradientASCII` 与全屏欢迎层，切回与设置页一致的 `.settings-layout`、原生玻璃外框（`framedShell`）、240px 左侧步骤栏与固定底部导航栏，依次复用共享组件完成外观主题、配置模型与安全默认设置。`App` 在 `wsReady` 且宿主返回 `should_show` 时自动打开，打开期间计入 `workspaceCovered` 并推迟启动更新检查；跳过后永不自动重弹，由 `WorkspaceWelcome` 在 `!model_info.configured` 时直达模型配置步，并可在「设置 → 关于」随时从欢迎页重开而不覆盖已有配置。

聊天和设置正文滚动时不显示边缘阴影。系统弹窗按上下两端分别显示阴影，内容全可见时两端都隐藏。表单弹窗的主滚动区延伸至左右内边框，滚动条贴右侧，阴影横跨正文宽度。表单字段保留内容留白，内嵌列表在自己的边界内滚动。会话与设置导航沿用边缘渐隐；模型选择器的模型列表也使用同一边缘渐隐，行从标题分隔线下淡出而不是被硬裁切。

`components/ui/scroll-edges.tsx` 监听滚动，并用 `ResizeObserver` 观察滚动区和内容尺寸。阴影由滚动区外的定位容器绘制，紧贴可视边界，触控板回弹时保持原位。阴影不接收指针事件。透明度过渡为 200 毫秒，启用减少动态效果时立即切换。

## 会话活动

「设置 → 外观 → 会话活动」通过 `SettingsCards` 选择「侧边栏」或「输入框内」。`app/layout/layout-store.ts` 在 `husk.layout.v1` 中保存位置与两个区块的显示偏好。默认使用侧边栏并显示任务清单和后台任务。输入框内模式使用原有的可折叠清单。两种位置都保留后台任务胶囊和工具侧栏入口。

`components/title-bar/session-activity.tsx` 观察左右侧栏之间的聊天区。可用宽度达到 58rem 时，有内容的会话自动显示右侧卡片，顶栏按钮控制收放。空间不足时，按钮打开共用同一内容的浮层。按钮操作与连续调整窗口大小共用 300 毫秒的宽度和透明度动画，正文随活动列的实际宽度同步收放。反向切换从当前帧继续，系统选择减少动态效果时直接切换。

卡片先显示当前任务、完成数和后台状态。点击概况在原处查看清单、子任务、备注和命令，返回时恢复概况。悬停和键盘焦点通过折叠箭头反馈。`AnimatedHeight` 处理内容高度变化，较长的详情在卡内滚动。

卡片、浮层和输入框清单共用 `todo-view` 的解析、状态标记和进度条。任务名、备注和后台命令各自保持单行。`TruncatedText` 只在文字被截断时显示 Husk Tooltip，提示中的长文本按可用空间换行并可滚动查看。

## 聊天图片

用户已发送的图片和工具返回的图片默认使用同一个 `ImageLightbox`，在当前窗口全屏查看。点击缩略图从该图打开，复用本条消息的附件数据与原文件名；加载失败时保留文件名。普通工具和 Code Mode 外层结果通过 `tool.images` 或历史 `images` 在工具行显示图片数量，入口独立于文件路径和工具详情。工具图片按需调用 `workspace_preview_file`，沿用工作区和关联目录边界、图片格式及 8 MiB 上限。

图片菜单、左右方向键和箭头只在同条消息或同次工具结果内切换；可选择倍率、拖动放大图或另存。关闭后焦点回到触发预览的缩略图或工具行图片按钮。

## 上下文压缩

聊天流只在当前运行状态行显示压缩 Orb 和「正在压缩上下文」。压缩成功时，`AssistantStatus` 在发生位置显示「上下文已压缩」完成行，`Compacted` 同步刷新用量。历史回放沿用同一完成行，摘要仅供模型使用。失败与无需压缩沿用系统提示。

单击带统计的完成行展开手动或自动压缩详情。节省比例以压缩前估算占用为分母，窗口剩余量按当时 `context_window` 减去压缩后估算占用计算，最低为零。旧记录缺少窗口时只显示已知统计；没有前后计数时保留静态完成行。

## 状态栏与共享控件

模块、默认可见集合、排序、隐藏与恢复默认由 `components/title-bar/strip.tsx` 定义。工作区栏只展示状态；外观页将同一个 `TitleBar` 放入 `StripPreview` 的仿真窗口，用非零示例数据呈现状态与未显示托盘。拖动在释放时提交一次，Escape 取消；布局保存经 `APPEARANCE_CHANGED` 刷新常驻栏，[AppearanceSettings](../crates/ipc/src/appearance.rs) 由 `husk-ipc` 定义，Core 负责合并和保存。

可点击的状态栏统计项在图标、文字和留白处均显示手形指针。禁用项、只读文本、输入和拖动区域保留各自的指针。详情卡共享 `StatPopoverGroup`，悬浮可替换固定卡，关闭后恢复触发器焦点。共享浮层及浮动胶囊使用 `lib/theme.ts` 的磨砂 surface；思考等级词直接使用 `lib/thinking.ts` 的语义色。composer 外框随换肤立即切色，Todo 内层保留折叠动画。

模型选择器根据 `ModelInfo.configured` 引导空配置到模型设置。活动投影在同一父子范围内按 `call_id` 关联工具行；缺少调用身份的结束事件只匹配已启动的同名行。排队调用可直接以取消结果结束，根工具与嵌套工具的时间线投影都保留 `queued` 状态，由共享工具卡呈现等待态。后台子代理在父回合结束后保持自己的活动状态。

格式化规则及按文件写入、检查的命令分别由前端 `.prettierrc` 与 `package.json` 定义；生成的 lockfile 由包管理器维护格式。

## 不做

- 不含内核行为；只经 Tauri IPC 与后端交互
- 新增摘要解析器时不另立工具清单：把工具加进 `WRITE_TOOLS` / `ARTIFACT_*`，`SUMMARY_TOOLS` 自动跟随
- 不判断某个目录能否关联：拒绝列表在后端，界面只显示后端给的理由
- 不在设置页重复一个会话级入口：许可跟着会话走，配置就放在会话的输入框旁
- 不解释 `action` 的语义：它只被原样回传
- 不在组件里写死颜色：思考强度等语义色走 `index.css` 的 `--husk-*` 令牌，亮暗各一套，取用统一走 `lib/thinking.ts` 这类单点函数
