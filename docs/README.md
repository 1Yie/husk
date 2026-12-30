# 文档索引

本项目遵循 `docs-engineering`。本文件是文档位置与分类的 profile，不重复描述模块行为。

## 当前文档

- [项目入口](../README.md)说明安装、配置、开发与构建。
- `apps/` 与 `crates/` 下各包的 `README.md` 说明包契约、使用方式与验证入口。
- [工程结构与依赖](../.blueprint/workspace-tooling.md)说明进程入口、内部库和外部代码的归属。各模块的设计位于 `.blueprint/`。

当前文档只陈述现状；实现或约束改变时直接改写相应事实。同一事实只在一个位置维护，
其余位置使用链接；代码或配置已有的事实引用其来源，不再复制一份清单。

- [桌面后端](../.blueprint/tauri-backend.md)和[前端](../.blueprint/tauri-frontend.md)共用 `apps/desktop/`。前端验证见 [TESTING.md](../apps/desktop/frontend/TESTING.md)。
- [宿主](../crates/host/README.md)说明会话、编排器与 [Code Mode](../crates/host/README.md#code-mode-runtime)。[会话存储](../crates/store/README.md)、[上下文与记忆](../crates/context/README.md)、[编码策略](../crates/coding/README.md)和[模型接入](../.blueprint/husk-llm.md)各自记录契约。
- [设备与浏览器](../.blueprint/husk-device.md)记录窗口与宿主的分工。[侧栏浏览器](../crates/host/README.md#侧栏浏览器)说明同页操作、中断和附件限制。[husk-browser](../crates/browser/README.md)记录实现和测试。

## 架构决策与目标

`docs/adr/` 记录架构选择、理由和代价，`docs/goals/` 持续跟踪目标、阶段进度和验收证据。

- Husk Core Daemon · [运行、迁移和恢复](../apps/core/README.md) · [架构](../.blueprint/husk-core.md) · [验收记录](./goals/husk-core-daemon.md)
- 编排器与普通会话的职责 · [ADR 0002](./adr/0002-orch-session-routing.md) · [配置与使用](../crates/host/README.md#编排器) · [目标与验收](./goals/orch.md)

## 记录

`docs/research/` 保存调研资料。调研记录描述其日期时的发现，不随系统现状改写。
`docs/proposals/` 保存请求变更的记录，按 `proposed/`、`implemented/`、`archived/` 分状态。
`docs/` 中已有的 handoff、summary 等文件保持现有路径；再次涉及其内容时先判断它属于
当前文档还是记录，不为统一布局批量搬迁。

[系统提示词 v3 验证记录](./research/2026-12-18-prompt-context-v3.md)包含首次请求成本对照、行为验证和测量范围。

当前提案：

- [`cognitive-memory`](./proposals/proposed/2026-12-15-cognitive-memory/proposal.md) 区分事实生效时间与获知时间，按证据修订记忆、复核依赖，并在发送前检查权限和有效性。
- [`code-mode`](./proposals/proposed/2026-11-12-code-mode/proposal.md)：受限 JavaScript 执行策略、共享内核调用入口与安全前置范围；[调查报告](./research/code-mode/README.md)记录执行链路与 Runtime 比较。
- [`code-mode-session-view`](./proposals/proposed/2026-11-13-code-mode-session-view/proposal.md)：会话共享执行视图保留跨调用服务，服务停止后进入工作区发布流程。
- [`windows-native-backdrop`](./proposals/proposed/2026-11-01-windows-native-backdrop/proposal.md)：在 Windows 11 上启用内嵌外框与原生窗外材质。
- [`agent-activity`](./proposals/proposed/2026-11-01-agent-activity/proposal.md)：todo 增加进行中状态与一层子任务、子代理可后台运行、工具调用排队时即显示卡片。
- [`status-strip`](./proposals/proposed/2026-11-01-status-strip/proposal.md)：标题栏统计区改成可配置的状态栏，模块可开关、可拖动排序，并补 todo/子代理/权限/成本模块。

已实施提案：

- [侧边栏导航与自动任务](./proposals/implemented/2026-12-30-automations/proposal.md) 记录编程模式顶部 `新对话` / `自动任务` / `插件` 入口、Core 单实例调度器与无人值守权限边界。
- [初始引导](./proposals/implemented/2026-12-21-onboarding/proposal.md) 记录全新安装 3 步引导、模型预设与真实链路连通探测、欢迎页兜底与设置页重开验收。
- [husk-browser](./proposals/implemented/2026-12-18-agent-browser/proposal.md) 统一用户与智能体使用的侧栏标签和内置网页工具。
- 会话与执行：[会话身份和存储结果](./proposals/implemented/2026-12-17-session-targets/proposal.md)、[宿主命令提交](./proposals/implemented/2026-12-17-host-command-ownership/proposal.md)。
- 展示：[部署用量](./proposals/implemented/2026-12-17-deployment-usage/proposal.md)、[Git 状态计数](./proposals/implemented/2026-12-17-git-status-count/proposal.md)。

- [斜杠指令](./proposals/implemented/2026-12-17-slash-commands/proposal.md)记录面板选中、会话分发、控制操作与结果反馈的验收。

- [dock 视觉语法](./proposals/implemented/2026-12-16-dock-visual-grammar/proposal.md)记录改动/文件/产物/后台/子代理统一工具条、行、药丸与内嵌面，以及固定工具条的验收。

- [独立构建及跨仓联调](./proposals/implemented/2026-12-17-reproducible-build/proposal.md)记录内核与扩展版本、锁定构建和本地覆盖的验收。
- [会话运行与回收](./proposals/implemented/2026-12-17-session-runtime/proposal.md)记录实例隔离、资源占用、恢复代价和慢查询期间的控制回归。

- [会话标题](./proposals/implemented/2026-12-15-session-titles/proposal.md)记录回合结束后的自动命名、手动命名保护和侧栏刷新验收。
- [Ultra Fast](./proposals/implemented/2026-12-15-ultra-fast/proposal.md)记录模型加速配置、会话选择与闪电动效的验收。
- [`codemode-tool-parity`](./proposals/implemented/2026-12-15-codemode-tool-parity/proposal.md) 让脚本和普通会话共享角色权限、工具参数与编排反馈，支持排队提问、长时间等待、大结果和多图。
- [`responses-item-arguments`](./proposals/implemented/2026-12-15-responses-item-arguments/proposal.md)：入站 SSE 修补为缺 `arguments` 的工具调用起始项补空串，避免该帧被当作协议错误结束整轮。
- [弹窗滚动阴影](./proposals/implemented/2026-12-17-dialog-scroll-shadows/proposal.md)记录聊天与设置正文移除顶部阴影的范围；[滚动边缘阴影](./proposals/implemented/2026-12-15-scroll-edge-shadows/proposal.md)记录固定边缘与回弹验证。
- [可点击控件指针](./proposals/implemented/2026-12-15-click-cursors/proposal.md)记录状态栏按钮及各类控件的鼠标反馈。
- [会话活动概况](./proposals/implemented/2026-12-15-activity-summary/proposal.md)、[显示位置](./proposals/implemented/2026-12-15-activity-placement/proposal.md)与[自适应侧卡](./proposals/implemented/2026-12-15-adaptive-session-activity/proposal.md)记录聊天区侧卡、外观偏好和收放动效的选择。

- [`orch-observations`](./proposals/implemented/2026-12-15-orch-observations/proposal.md) 结合当前工作和已完成的工具结果选模，区分临时查询、持续探索和多份材料分析。
- [`orch-session-routing`](./proposals/implemented/2026-12-14-orch-session-routing/proposal.md) 普通会话负责执行和收尾，编排器按任务需要切换模型，减少重复输入。
- [`model-settings`](./proposals/implemented/2026-12-14-model-settings/proposal.md) 模型管理和编排器各用一个标签，切换时保留角色草稿。
- [`orch-picker`](./proposals/implemented/2026-12-14-orch-picker/proposal.md) 精简聊天中的编排器入口，隐藏逐次路由和计费提示。
- [`orch-runtime`](./proposals/implemented/2026-12-14-orch-runtime/proposal.md) 记录编排器首版实现。现行职责与完成规则见 [ADR 0002](./adr/0002-orch-session-routing.md)。
- [`delegation-ownership`](./proposals/implemented/2026-12-14-delegation-ownership/proposal.md)：子代理按父会话实例隔离，等待结果与通知交付同步。
- [`extension-settings`](./proposals/implemented/2026-12-14-extension-settings/proposal.md)：按来源编辑和删除配置，保留混合插件能力与连接器参数。
- [`workspace-plugin-runtime`](./proposals/implemented/2026-12-14-workspace-plugin-runtime/proposal.md)：插件与钩子按工作区恢复，连接器重连和工具刷新更新实际调用。
- [`linked-workspaces`](./proposals/implemented/2026-12-14-linked-workspaces/proposal.md)：关联目录选择、两层存储与菜单同步。
- [`session-navigation`](./proposals/implemented/2026-12-14-session-navigation/proposal.md)：桌面端工作区切换、会话归属与消息投递一致性。

- [`delegate-wait`](./proposals/implemented/2026-11-03-delegate-wait/proposal.md)：父代理通过显式等待动作接收后台子代理的问题或报告，避免重复读文件填充等待时间。

新增指南、参考、ADR 或提案时，先按 `docs-engineering` 确认分类和位置，再扩展此索引。
ADR 与已加载的代理指令仍须经所有者批准后修改。

## 工作区与维护

草稿、探针和临时验证材料放在 Git 忽略的 `.husk/scratch/`，不作为项目事实来源。
正式文档不引用临时文件、会话记录或工作区材料。
