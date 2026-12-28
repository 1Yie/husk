+++
owns = []
forbidden_deps = ["agent-kernel", "husk-llm", "tokio"]
invariants = ["只含可序列化的数据类型"]
+++

[Korei](https://github.com/1Yie/korei) 在 `korei/crates/ipc` 维护 `agent-ipc`。

## 事件和命令

`agent-ipc` 定义内核的 `AgentState`、`UiEvent` 和编码器。Husk 的进程连接、握手、会话命令及窗口绑定由 [husk-ipc](../crates/ipc/src/lib.rs) 提供。

- 内核的命令通道接受宿主提供的命令类型。桌面发送[可序列化命令](../crates/ipc/src/command.rs)，[宿主内部指令](../crates/host/src/command.rs)仅在 Core 内传递，不能从客户端反序列化。
- `ApprovalRequested.actions` 提供附加审批动作，旧记录缺少该字段时按空列表读取。桌面将所选动作的 `id` 原样放入 `ToolDecision.action`。未选择附加动作时只返回普通审批结果。
- `link:session` 和 `link:workspace` 等动作的含义与授权范围由宿主解释。Core 核验窗口、会话、实例和审批句柄。
