+++
owns = ["crates/app-tauri/*", "crates/app-tauri/{backend,capabilities,icons,linux}/**"]
forbidden_deps = ["ratatui*", "agent-plugin", "agent-computer", "tauri-frontend"]
invariants = ["侧栏专用sidebar/ sidebar_page IPC默认每页30、最大30；cursor不透明并绑定root、归档筛选与snapshot generation，失效明确拒绝；旧projects/list完整列表接口保持兼容", "侧栏缓存仅在Tauri一处持有轻量会话投影，不持有完整SessionMeta/JournalIndex/history；首读、强制刷新、本地结构修改或工作区集合变化重建，跨进程更新每60秒reconcile；普通轮询只更新live与已加载行，发现新增/删除/归档成员变化立即废弃旧枚举并在摘要重建", "缓存扫描、单项meta读取与非活动store打开在manager锁外，事件转发线程不执行全量IO；只保留一个当前排序快照，旧代际cursor明确失效，不累积历史快照", "侧栏页响应不隐含全量sessions；新前端pick/switch请求使用bounded响应选项，旧调用仍保留原sessions形状；存在性查询独立于分页结果", "侧栏投影/缓存（含live覆盖）的title与preview各最多512个Unicode标量；不改持久meta与旧完整列表；全部global pins数量不设总字节上限，重命名按需session_title单项详情读取完整标题", "终端系统字体 IPC 仅向本地应用 WebView 返回已安装字体的真实 family 与等宽标识，不暴露字体路径/文件内容；系统枚举在阻塞线程执行，不读取原生终端外观配置、不扩大权限或 CSP"]
+++

Husk 桌面端 Tauri 2 后端：内核之上的适配层与打包配置。

关键词：tauri, ipc commands, desktop shell, kernel bridge, tray, system notification, packaging, capabilities, changes feed, linked workspaces, approval action

## 职责

- `ipc/browser` 在主窗口内管理无应用权限的临时网页子视图。页面由系统引擎渲染，受限动作只发给获准标签。应用 IPC 按调用视图身份和来源校验，窗口级操作按原生窗口定位。

- `validate_config_payload` 恢复已掩码的提供商密钥，校验编排器角色的主备目标与权限。`ModelInfo` 返回 `orch_configured` 和 `active_orch`。`set_orch` 只切换目标会话，手选模型独立保存。`orch.route` 与 `orch.usage` 透传实际角色、部署、Token 和缓存统计。
- 初始引导 IPC：`get_onboarding_state` 在锁外汇总配置文件、工作区与持久化状态返回 `should_show`；`set_onboarding_state` 写入状态；`test_provider_config` 直接在 `agent_session` 异步路径运行（不持 `SessionManager` 锁），必要时按 `provider_id` 还原已掩码密钥后调用 `agent_llm::probe::probe_provider`。
- IPC 命令桥（`backend/ipc`）：把前端调用转成 `UiCommand`、把 `UiEvent` 推给前端
- 审批透传：`decide_tool` 把 `action` 一起送进 `ToolDecision`。判决仍然直写引擎的槽（绕过命令泵），因为卡住的那次调用等的是槽、不是命令队列
- 子代理控制：`active_children` 回传内核活跃子代理的 `background` 状态；会话取消与全局取消先设置句柄的后台取消标记并终止所属子代理，再投递回合取消命令，所以父回合空闲时也能停止后台子代理。
- `agent_session` 以 `path` 和正 `id` 定位会话，新建只需工作区；显式跨项目的元数据操作保留目标根。`workspace_info` 的 `root`、`active` 来自同一次读取。所有 `agent_cmd` 携带 `target: { root, id }`，由宿主 `SessionManager::submit` 核对并分发。
- `git_info` 在管理器锁外读取分支与完整状态项数，返回前复核工作区。非仓库返回 `repo: false`，扫描错误拒绝请求。
- `agent_cmd` 拒绝将斜杠指令和首部技能当作插话，拒绝清空、撤销入队或在运行中执行。转发 `husk:history_cleared` 时按工作区和会话清除侧栏中的旧回复预览。
- 会话历史分页：`open` / `history_page` 只回最新一页（`HISTORY_PAGE`），长会话靠滚动续读
- [会话运行与回收](../crates/husk-host/README.md#会话运行与回收)：事件桥核验实例归属；Git 扫描、历史分页和文件枚举在管理器锁外执行。
- 会话变更摘要 `changes_feed`：经 `SessionStore::tool_results` 从**整份**持久日志里取出 `payload.tools` 所列工具的成功结果，连同工具名与调用参数；按索引只读这些行，不读整份日志。工具清单由前端传入——它是解析这些结果的一方，清单只存在一处。改动面板与产物栏必须是会话级摘要，只按页重建会让重开的长会话少文件
- 工作区 Git 改动 `workspace_changes`：仅 `GitError::NotARepo` 返回 `repo:false`；扫描/读取失败以 `workspace_changes_failed: ...` 拒绝 IPC，没有活动工作区也明确拒绝，不能把失败当作空仓库成功结果。成功行与子目录投影保持旧契约；仍调用旧 Git 扫描路径，不保证消除 gix status 阻塞或提升文件读取安全性
- 关联工作区：`linked_roots`、`link_root`、`unlink_root`、`set_link_access` 以工作区路径和正会话 id 为目标。成功返回 `SessionManager::linked_entries` 的管理列表，路径只出现一次：`workspace` 包含工作区独有及双层记录，`session` 只含本会话独有记录。每行的 `scope` 为 `workspace`、`session` 或 `both`，`access` 为实际生效的 `read`、`readwrite` 或失效时的 `null`。修改权限和移除同时作用于匹配的两层；宿主同步运行中会话的授权句柄。读取失败返回错误。`pick_link_dir` 只打开系统目录选择器，不持内核锁，取消返回 `null`。
- 后台任务操作（`bg_list` / `bg_logs` / `bg_control`）：列表与操作结果都是宿主的完整列表（恢复的记录 + 活任务）；`remove` 先尝试记录条目，未命中再交给活注册表
- 偏好透传：`get_default_prefs` / `set_default_prefs` 承载语义召回开关（`semantic_recall`）；`memory_overview` 另外报 `semantic_ready`（开着但模型还在加载），设置页据此把描述从「下载中」换成「已就绪」
- 窗口、托盘、单实例、系统通知投递（`notify` op）与打包配置
- macOS 原生应用菜单：`backend/main.rs` 在首次安装前通过 `backend/macos_menu.rs` 校验并翻译 Tauri 默认项，保留预定义角色、快捷键和原生菜单关联。`Info.plist` 声明本应用的简体中文资源语言，由 Tauri 在开发构建中嵌入、打包时合并，AppKit 据此本地化系统附加项；其他平台使用 Tauri 默认菜单。
- 系统通知的点击回传：唤起主窗口，把发送时附带的 `target` 经 `husk://notification-click` 交还前端；Linux/Windows 经 `notify-rust` 投递；macOS 11+ 直接使用 `UNUserNotificationCenter`，处理异步权限与持久通知的 delegate 回调，不依赖已弃用的 `NSUserNotificationCenter` 或借用 Terminal 身份。
- 点击队列通过 `peek_notification_click` / `ack_notification_click` 与前端交接，界面就绪前或重挂载期间的点击保留到导航处理完成。
- 构建特性：`default = ["semantic"]`——语义召回是主流程的一部分，默认关闭的是那道开关本身，不是构建；关成本的构建用 `--no-default-features`。库 crate 自己仍保持默认关闭

主窗口的原生背景由 `backend/ipc/sidebar_glass.rs` 和其 macOS 模块承载：命令限定当前 `main` 窗口，校验有限几何与颜色，并将前端可见矩形裁剪、换算为 WebView 本地点坐标。macOS 26+ 且 `NSGlassEffectView` 可用时在单个 WKWebView 下方维护覆盖整个应用外壳的一个窗口私有视图，以低不透明度的前端 panel 色为玻璃着色，透出桌面画面而由不透明工作面遮住内部区域；减少透明度时返回实色状态，其他平台返回未启用。原生对象和辅助功能、窗口通知在主线程管理，版本戳拒绝迟到的更新与释放。

macOS 交通灯的初始 inset 来自 `tauri.macos.conf.json`；`backend/macos_traffic_lights.rs` 根据原生控件的实际窗口坐标维护与顶栏的对齐。观察器由主窗口持有，只保存窗口和原生视图的弱引用，响应 AppKit 与 Tao 的视图 frame 更新，视图替换时重绑定，销毁时注销。全屏系统工具栏由 AppKit 管理。原生重布局回归见 `backend/macos_traffic_lights_test.rs`。

`agent_session.set_appearance` 按 `husk_host::prefs::AppearanceSettings` 的已知顶层字段合并补丁，再反序列化为同一类型；未提供字段保留，无法解码的补丁保留当前设置。布局、主题、字体和货币设置共用保存路径。

## 不做

- 不复制内核逻辑；行为变更先落在 kernel
- 不渲染界面（属于 tauri-frontend）
- 不解析 diff：`changes_feed` 只转发行，diff 的解读留给前端的同一套解析器
- 不维护工具清单：哪些工具进 feed 由前端的 `SUMMARY_TOOLS` 决定
- 不实现嵌入：模型与开关都在 agent-context，本层只搬运状态
- 不区分「构建有没有模型」：产品默认带上，界面不为此分叉
- 不自己校验关联目录：拒绝列表在 `husk_host::link_policy`，本层只转达它的理由
- 不丢弃 `action`：少传一个字段，用户点「关联」就退化成「批准」，而没有任何报错
