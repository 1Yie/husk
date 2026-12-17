+++
owns = ["scripts/**", "docs/**"]
forbidden_deps = ["agent-kernel", "agent-coding", "husk-host"]
+++
仓库级工具与文档：依赖律脚本与解耦接力记录，不属于任何 crate。

关键词：dependency law, check-deps, ratchet, handoff docs, workspace tooling

## 职责
- `scripts/check-deps.sh`：核对锁定解析中内核和扩展各自唯一的 Git 修订；新增 workspace crate 必须在表里声明其允许的依赖
- `scripts/check-local-korei.sh`：只在临时副本中覆盖显式选择的本地仓库，参数见[构建说明](../README.md#架构)
- `docs/`：阶段解耦与宿主抽取的接力记录（未跟踪，不纳入提交）

## 不做
- 不含可执行产品代码，不参与构建
