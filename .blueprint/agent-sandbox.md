+++
owns = ["vendor/korei-ext/sandbox/**"]
forbidden_deps = ["agent-kernel", "husk-llm"]
invariants = ["环境变量走白名单，*_KEY/*_TOKEN/*_SECRET 永不透传（manifest 的显式 trusted_env 授权除外）", "强制 deny_write（.git 内部、rc 文件、IDE 任务目录）覆盖每一个可写根，不只主工作区", "请求 Cow 或 Required 而后端不支持真实快照时，run_command 在启动任何子进程前报错，wrap_spawn 返回 None", "声明沙盒的持久进程只能使用显式报告文件系统和网络约束能力的后端；none、Job Object 和不支持网络约束的 Landlock 不满足此契约"]
+++

[Korei-ext](https://github.com/1Yie/korei-ext) 在 `korei-ext/crates/sandbox` 维护 `agent-sandbox`。Husk 独立构建使用[同步副本](../vendor/korei-ext/sandbox/)，详见[依赖说明](workspace-tooling.md#工程结构)。

L2 进程沙箱负责受限进程、私有快照和平台隔离。

关键词：sandbox, snapshot, fail closed, bwrap, landlock, seatbelt, capabilities, network policy, process limits

## 职责
- `SandboxBackend`、平台后端、shell 审计、环境净化、资源与网络约束。
- `capabilities` 明示文件系统、网络与真实快照能力；默认不声明任何能力，tier/id 不是能力证明。
- `validate_config` 在执行入口校验快照请求；当前内置后端均没有真实 CoW，Cow/Required 一律拒绝，而不是忽略。
- `wrap_spawn_sandboxed` 为声明沙盒的调用方提供 fail-closed 包装入口；不允许把裸宿主 Command 当作沙盒。
- 多根审计与 `apply_limits` 对每个可写根计算强制 deny_write。
- 普通命令和持久进程先隐藏宿主私有目录，再按从父到子的顺序应用工作区和挂载权限，最后应用显式拒绝规则。私有执行视图和第三方插件保留独立的隔离策略。

## 不做
- 工具审批、会话执行策略与发布决定由 Husk 宿主管理。沙箱提供私有目录、快照、受限启动和发布检查，脚本执行由 `agent-code-mode` 实现。
- 不把工作目录切换、普通拷贝或 clone 文件本身当成隔离。

## 对外契约
- 保留 `run_command` / `wrap_spawn` 签名；不支持快照时分别返回错误 / None，不能启动后才拒绝。
- 当前只有 bwrap / Seatbelt 声明 fs+network 能力；Landlock 仅 fs，Job Object/none 均不满足声明沙盒。
