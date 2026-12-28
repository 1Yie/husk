+++
owns = ["apps/desktop/*", "apps/desktop/{backend,capabilities,examples,icons,linux,third-party}/**", "crates/terminal/**"]
forbidden_deps = ["ratatui*", "agent-plugin", "agent-computer", "agent-kernel", "husk-host", "husk-store", "husk-llm", "husk-context", "tauri-frontend"]
invariants = ["桌面只持有窗口订阅和导航，不直接开业务存储", "写请求携带会话目标，异步重连不重发，审批卡按实例和连接失效", "原生设备执行需要当前窗口、有效回合和会话授权", "终端系统字体 IPC 仅向本地应用 WebView 返回已安装字体的真实 family 与等宽标识，不暴露字体路径或文件内容，系统枚举在阻塞线程执行，不扩大权限或 CSP"]
+++

[husk-desktop](../apps/desktop/Cargo.toml) 的 Tauri 2 后端负责 [Core 客户端](husk-core.md)、原生能力和打包配置。正式依赖包括 [husk-ipc](../crates/ipc/)、[husk-device](husk-device.md) 和 [husk-terminal](../crates/terminal/)。宿主只供原生集成测试使用。

关键词：tauri, ipc commands, desktop shell, kernel bridge, tray, system notification, packaging, capabilities, changes feed, linked workspaces, approval action

## 职责

- `ipc/forwarder` 区分意外掉线、安装升级和系统停机。收到 `shutdown` 后只探测已存在的服务。用户再次主动操作时按需恢复服务。外观变更在各桌面窗口转发，重连时重新读取。

- `ipc/browser` 在主窗口内管理无应用权限的临时网页子视图。页面由系统引擎渲染，受限动作只发给获准标签。应用 IPC 按调用视图身份和来源校验，窗口级操作按原生窗口定位。

- `KernelState` 持有 `husk_ipc::window::Window`。事件走长连接，控制走独立 RPC。配置校验、密钥恢复、路由、侧栏投影和历史读取都由 [Core 窗口服务](../apps/core/src/service/shell.rs)处理。桌面只传递掩码数据和版本。`ModelInfo` 返回 `orch_configured` 和 `active_orch`。`orch.route` 与 `orch.usage` 传递实际角色、部署、Token 和缓存统计。
- `get_onboarding_state`、`set_onboarding_state` 与 `test_provider_config` 通过 Core 获取状态、保存引导进度或执行提供商探测。`open_config` 使用 Core 返回的模型配置路径。`prepare_profile` 在启用日志之前处理[旧资料迁移](../apps/core/README.md#首次迁移与恢复)。所有桌面版本从 `~/.husk/native/` 读取 `settings.toml` 并记录日志。渲染崩溃时展示该文件和日志的实际路径。
- [命令桥](../apps/desktop/backend/ipc/commands.rs)校验前端参数，通过 `husk_ipc::command::UiCommand` 提交操作。[事件转发器](../apps/desktop/backend/ipc/forwarder.rs)把 Core 订阅事件送到对应窗口。
- `decide_tool` 携带 `action`。客户端先把窗口内审批句柄解析到当前实例，Core 核对目标后交给审批槽。换实例或重连后拒绝旧卡片。
- 子代理控制：`active_children` 回传内核活跃子代理的 `background` 状态；会话取消与全局取消先设置句柄的后台取消标记并终止所属子代理，再投递回合取消命令，所以父回合空闲时也能停止后台子代理。
- `agent_session` 以 `path` 和正 `id` 定位会话，新建只需工作区；显式跨项目的元数据操作保留目标根。`workspace_info` 的 `root`、`active` 来自同一次读取。所有 `agent_cmd` 携带 `target: { root, id }`，由 Core 核对窗口、工作区、会话和实例。可产生外部效果的消息先持久化请求编号，连接结果不明时查询回执。
- `git_info` 在管理器锁外读取分支与完整状态项数，返回前复核工作区。非仓库返回 `repo: false`，扫描错误拒绝请求。
- `agent_cmd` 拒绝将斜杠指令和首部技能当作插话，拒绝清空、撤销入队或在运行中执行。转发 `husk:history_cleared` 时按工作区和会话清除侧栏中的旧回复预览。
- `open`、`recover_view` 和 `history_page` 按行数与编码后字节数分页，展示页保留对应的工具调用和结果。原始历史续页需核对同一前缀的锚点。单条记录或不可拆分的工具组可超过 8 MiB 页目标，最终响应仍受窗口 32 MiB 限制。
- [会话运行与回收](../crates/host/README.md#会话运行与回收)：事件桥核验实例归属；Git 扫描、历史分页和文件枚举在管理器锁外执行。
- [Core 工具记录](../apps/core/src/service/shell/feeds.rs)通过 `SessionStore::tool_feed_page` 分批读取整个会话内匹配 `payload.tools` 的记录。`changes_feed` 只含成功结果，`tool_rows_feed` 保留失败标记与消息位置。游标绑定工作区、会话、操作、筛选条件、历史版本和下一条位置。
- 工作区 Git 改动 `workspace_changes`：仅 `GitError::NotARepo` 返回 `repo:false`；扫描/读取失败以 `workspace_changes_failed: ...` 拒绝 IPC，没有活动工作区也明确拒绝，不能把失败当作空仓库成功结果。成功行与子目录投影保持旧契约；仍调用旧 Git 扫描路径，不保证消除 gix status 阻塞或提升文件读取安全性
- 关联工作区：`linked_roots`、`link_root`、`unlink_root`、`set_link_access` 以工作区路径和正会话 id 为目标。成功返回 `SessionManager::linked_entries` 的管理列表，路径只出现一次：`workspace` 包含工作区独有及双层记录，`session` 只含本会话独有记录。每行的 `scope` 为 `workspace`、`session` 或 `both`，`access` 为实际生效的 `read`、`readwrite` 或失效时的 `null`。修改权限和移除同时作用于匹配的两层；宿主同步运行中会话的授权句柄。读取失败返回错误。`pick_link_dir` 只打开系统目录选择器，不持内核锁，取消返回 `null`。
- 后台任务操作（`bg_list` / `bg_logs` / `bg_control`）：列表与操作结果都是宿主的完整列表（恢复的记录 + 活任务）；`remove` 先尝试记录条目，未命中再交给活注册表
- 偏好透传：`get_default_prefs` / `set_default_prefs` 承载语义召回开关（`semantic_recall`）；`memory_overview` 另外报 `semantic_ready`（开着但模型还在加载），设置页据此把描述从「下载中」换成「已就绪」
- 窗口、托盘、系统通知投递和打包配置。正式版普通启动复用已有实例，`--new-window`、`--core-workspace` 和 `--connect-stable` 可独立打开窗口。
- macOS 原生应用菜单：`backend/main.rs` 在首次安装前通过 `backend/macos_menu.rs` 校验并翻译 Tauri 默认项，保留预定义角色、快捷键和原生菜单关联。`Info.plist` 声明本应用的简体中文资源语言，由 Tauri 在开发构建中嵌入、打包时合并，AppKit 据此本地化系统附加项；其他平台使用 Tauri 默认菜单。
- 系统通知的点击回传：唤起主窗口，把发送时附带的 `target` 经 `husk://notification-click` 交还前端；Linux/Windows 经 `notify-rust` 投递；macOS 11+ 直接使用 `UNUserNotificationCenter`，处理异步权限与持久通知的 delegate 回调，不依赖已弃用的 `NSUserNotificationCenter` 或借用 Terminal 身份。
- 点击队列通过 `peek_notification_click` / `ack_notification_click` 与前端交接，界面就绪前或重挂载期间的点击保留到导航处理完成。
- [构建钩子](../scripts/prepare-core-bundle.mjs)准备同平台的 Core、ACP 和独立 Worker，Linux 另带 `agent-sandbox-launcher`。Tauri 通过 `externalBin` 将这些程序打包到 `husk` 旁边。macOS 先签名外部程序，再签主程序和应用包。OfficeCLI 在 macOS 下通过 `macOS.files` 保留原签名。
- [设备执行](../crates/device/src/native.rs)按窗口和回合授权创建 `NativeTurn`，调用前检查目标环境与取消状态。终端 IPC 通过 [husk-terminal](../crates/terminal/src/lib.rs) 控制当前所有者的 PTY。

主窗口的原生背景由 `backend/ipc/sidebar_glass.rs` 和其 macOS 模块承载：命令限定当前 `main` 窗口，校验有限几何与颜色，并将前端可见矩形裁剪、换算为 WebView 本地点坐标。macOS 26+ 且 `NSGlassEffectView` 可用时在单个 WKWebView 下方维护覆盖整个应用外壳的一个窗口私有视图，以低不透明度的前端 panel 色为玻璃着色，透出桌面画面而由不透明工作面遮住内部区域；减少透明度时返回实色状态，其他平台返回未启用。原生对象和辅助功能、窗口通知在主线程管理，版本戳拒绝迟到的更新与释放。

macOS 交通灯的初始 inset 来自 `tauri.macos.conf.json`；`backend/macos_traffic_lights.rs` 根据原生控件的实际窗口坐标维护与顶栏的对齐。观察器由主窗口持有，只保存窗口和原生视图的弱引用，响应 AppKit 与 Tao 的视图 frame 更新，视图替换时重绑定，销毁时注销。全屏系统工具栏由 AppKit 管理。原生重布局回归见 `backend/macos_traffic_lights_test.rs`。

[Core 偏好模块](../apps/core/src/service/shell/sessions/preferences.rs)收到 `agent_session.set_appearance` 后按 [husk_ipc::appearance::AppearanceSettings](../crates/ipc/src/appearance.rs) 的已知顶层字段合并补丁，再反序列化为同一类型。未提供字段保留，无法解码的补丁返回错误并保留当前设置。布局、主题、字体和货币设置共用保存路径。

## 不做

- 不复制内核逻辑；行为变更先落在 kernel
- 不渲染界面（属于 tauri-frontend）
- 不解析 diff：`changes_feed` 只转发行，diff 的解读留给前端的同一套解析器
- 不维护工具清单：哪些工具进 feed 由前端的 `SUMMARY_TOOLS` 决定
- 语义召回和 WASM 由 [Core 构建特性](../apps/core/Cargo.toml)决定。桌面展示运行状态，不加载语义模型。
- 不自己校验关联目录：拒绝列表在 `husk_host::link_policy`，本层只转达它的理由
- 不丢弃 `action`：少传一个字段，用户点「关联」就退化成「批准」，而没有任何报错
