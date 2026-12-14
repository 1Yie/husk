# 文档索引

本项目遵循 `docs-engineering`。本文件是文档位置与分类的 profile，不重复描述模块行为。

## 当前文档

- 根 `README.md`：项目入口、构建与运行方式。
- 各包的 `README.md`：包契约、使用方式、验证入口和能力边界。
- `.blueprint/<模块>.md`：当前模块设计与依赖边界。

当前文档只陈述现状；实现或约束改变时直接改写相应事实。同一事实只在一个位置维护，
其余位置使用链接；代码或配置已有的事实引用其来源，不再复制一份清单。

## 记录

`docs/research/` 保存调研资料。调研记录描述其日期时的发现，不随系统现状改写。
`docs/proposals/` 保存请求变更的记录，按 `proposed/`、`implemented/`、`archived/` 分状态。
`docs/` 中已有的 handoff、summary 等文件保持现有路径；再次涉及其内容时先判断它属于
当前文档还是记录，不为统一布局批量搬迁。

当前提案：

- [`code-mode`](./proposals/proposed/2026-11-12-code-mode/proposal.md)：受限 JavaScript 执行策略、共享内核调用入口与安全前置范围；[调查报告](./research/code-mode/README.md)记录执行链路与 Runtime 比较。
- [`code-mode-session-view`](./proposals/proposed/2026-11-13-code-mode-session-view/proposal.md)：会话共享执行视图保留跨调用服务，服务停止后进入工作区发布流程。
- [`windows-native-backdrop`](./proposals/proposed/2026-11-01-windows-native-backdrop/proposal.md)：在 Windows 11 上启用内嵌外框与原生窗外材质。
- [`agent-activity`](./proposals/proposed/2026-11-01-agent-activity/proposal.md)：todo 增加进行中状态与一层子任务、子代理可后台运行、工具调用排队时即显示卡片。
- [`status-strip`](./proposals/proposed/2026-11-01-status-strip/proposal.md)：标题栏统计区改成可配置的状态栏，模块可开关、可拖动排序，并补 todo/子代理/权限/成本模块。

已实施提案：

- [`linked-workspaces`](./proposals/implemented/2026-12-14-linked-workspaces/proposal.md)：关联目录选择、两层存储与菜单同步。
- [`session-navigation`](./proposals/implemented/2026-12-14-session-navigation/proposal.md)：桌面端工作区切换、会话归属与消息投递一致性。

- [`delegate-wait`](./proposals/implemented/2026-11-03-delegate-wait/proposal.md)：父代理通过显式等待动作接收后台子代理的问题或报告，避免重复读文件填充等待时间。

新增指南、参考、ADR 或提案时，先按 `docs-engineering` 确认分类和位置，再扩展此索引。
ADR 与已加载的代理指令仍须经所有者批准后修改。

## 工作区与维护

草稿、探针和临时验证材料放在 Git 忽略的 `.husk/scratch/`，不作为项目事实来源。
正式文档不引用临时文件、会话记录或工作区材料。
