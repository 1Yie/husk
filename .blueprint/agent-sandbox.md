+++
owns = ["crates/agent-sandbox/**"]
forbidden_deps = ["agent-kernel", "agent-llm"]
invariants = ["环境变量走白名单，*_KEY/*_TOKEN/*_SECRET 永不透传（manifest 的显式 trusted_env 授权除外）", "强制 deny_write（.git 内部、rc 文件、IDE 任务目录）覆盖每一个可写根，不只主工作区", "请求 Cow 或 Required 而后端不支持真实快照时，run_command 在启动任何子进程前报错，wrap_spawn 返回 None", "声明沙盒的持久进程只能使用显式报告文件系统和网络约束能力的后端；none、Job Object 和不支持网络约束的 Landlock 不满足此契约"]
+++

L2 进程沙箱集成边界；实现位于关联仓库 korei-ext/crates/agent-sandbox。

关键词：sandbox, snapshot, fail closed, bwrap, landlock, seatbelt, capabilities, network policy, process limits

## 职责
- `SandboxBackend`、平台后端、shell 审计、环境净化、资源与网络约束。
- `capabilities` 明示文件系统、网络与真实快照能力；默认不声明任何能力，tier/id 不是能力证明。
- `validate_config` 在执行入口校验快照请求；当前内置后端均没有真实 CoW，Cow/Required 一律拒绝，而不是忽略。
- `wrap_spawn_sandboxed` 为声明沙盒的调用方提供 fail-closed 包装入口；不允许把裸宿主 Command 当作沙盒。
- 多根审计与 `apply_limits` 对每个可写根计算强制 deny_write。

## 不做
- 不决定权限审批；不实现 Code Mode、快照创建、审批后合并或跨平台 CoW。
- 不把工作目录切换、普通拷贝或 clone 文件本身当成隔离。

## 对外契约
- 保留 `run_command` / `wrap_spawn` 签名；不支持快照时分别返回错误 / None，不能启动后才拒绝。
- 当前只有 bwrap / Seatbelt 声明 fs+network 能力；Landlock 仅 fs，Job Object/none 均不满足声明沙盒。
- 本节点的 crates/** owns 保留抽取前的概念路径；关联仓库拥有真实实现，本节点记录 Husk 集成契约，不声称已验证跨仓库所有权。
