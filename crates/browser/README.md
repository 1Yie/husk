# husk-browser

Husk 的共享网页控制核心。每个对话对应一份 [BrowserSession](src/lib.rs)，真实标签由桌面端创建并保留。新建同一网址两次会得到两个不同的标签。宿主核对会话和页面来源。Husk Core 的设备调用通过会话权限检查后，由持有[本回合授权](../../apps/core/README.md#原生设备)的桌面窗口执行。

已知新网址时直接 `browser_open`，读取已有可见网页时先调用 `browser_snapshot`。不确定当前网页时，可通过 `browser_tabs` 核对。

`browser_tabs` 的 `list` 在没有可见网页时返回 `[]`，`all=true` 可列出同一对话的其他标签。`status` 区分 `blank`、`hidden`、`covered`、`loading` 和 `ready`。列举不读取页面或使元素引用失效，选择、关闭和网页交互仍需可见网页。

`browser_wait` 在调用方的 `timeoutMs` 内等待网页挂载、导航和目标条件。网页弹窗切换标签后，如果回执没有新页面快照，先等待再用 `browser_snapshot` 或 `browser_find` 重新观察。旧批次不会移交新页面。浏览器工具生成的固定结果和错误使用英文，网页原文、文件名和结构化状态码按原值返回。

- [工具定义](src/tools.rs)限制调用参数。操作目标使用最近一次快照或查找返回的 `target.ref`。可选字段为 `null` 时视为未提供；附带的 `role`、`name` 必须与引用指向的控件一致。查找和等待可使用文字条件。模型不能传入脚本、审批结果或本机路径。
- `browser_act` 的 `press` 给指定网页控件派发 DOM 键盘事件，支持 Enter、Tab、Escape、ArrowUp 和 ArrowDown。它不发送系统按键，也不保证触发浏览器默认行为。普通表单可用 `submit` 向表单字段或提交按钮请求校验和提交。先核对操作结果，避免回车后重复提交。
- [BrowserDriver](src/actions.rs)逐步调用页面。用户输入或旧引用中断一批操作后，执行器只重新观察。点击、按键或提交确认派发后若页面切换或自动观察失败，返回 `interrupted`、`actionDispatched` 和已执行、丢弃的步数。点击还会返回 `clickDispatched`。宿主在 900 毫秒内尝试附上新页面快照。调用方应先核对实际页面结果；失去写操作回执时禁止自动重放。
- [页面脚本](src/scripts/page.js)在主文档初始化时安装。快照、查找、等待、表单操作和提取都在当前页面执行。游标只适用于原文档、原查询及原视口。
- [宿主](../host/src/device.rs)在 Core 侧维护当前回合授权、调用和撤销。[原生设备模块](../device/src/browser/mod.rs)管理标签、页面任务与附件。[Tauri 驱动](../../apps/desktop/backend/ipc/browser/native.rs)持有子视图，接收加载事件，并按需截取网页。

## 验证

在仓库根目录运行以下命令。原生窗口测试需要图形桌面，会启动临时 Tauri 窗口，用本机测试页、脚本模型和模拟的布局响应验证父会话工具、网页截图、前进后退状态和跨来源子框架加载后的标签绑定。Windows 上可在 PowerShell 设置 `$env:HUSK_TEST_NATIVE_BROWSER = "1"` 后运行 `cargo test --locked -p husk-desktop --test native_browser`。脚本测试需要开发环境已安装 Playwright 的 WebKit 与 Chromium，两者均不打进应用。

```sh
nice -n 10 cargo test --locked -p husk-browser
nice -n 10 cargo test --locked -p husk-device --lib browser::
nice -n 10 cargo test --locked -p husk-host --lib browser::
nice -n 10 cargo test --locked -p husk-desktop --bin husk ipc::browser
HUSK_TEST_NATIVE_BROWSER=1 nice -n 10 cargo test --locked -p husk-desktop --test native_browser
npm --prefix apps/desktop/frontend run test -- browser
node apps/desktop/frontend/scripts/browser-page.mjs
```

[使用说明](../host/README.md#侧栏浏览器) · [设计和验收记录](../../docs/proposals/implemented/2026-12-18-agent-browser/proposal.md)
