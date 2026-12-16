# husk-host

Husk session assembly, persistence, plugin adapters and delegation.

## 会话标题

新会话先用首条用户消息的前 40 个字符作临时标题。每次用户回合成功保存并有最终文本回复后，宿主会在后台另发一次可能计费的模型请求。标题按用户的语言概括当前话题与结果，最多 40 个字符。请求只带经过脱敏和截短的原始标题、本轮需求与最终回复。侧栏在刷新时显示新标题，排序和回复预览保持原样。

手选模型沿用当前提供商和模型。编排器会话使用给出最终回复的部署。宿主从 `Minimal` 起选择最低可用的非关闭思考等级，按模型配置映射到提供商的实际值。没有可用档位时省略推理参数。请求关闭工具和加速，独立于主对话的历史、思考设置与用量显示。

手动命名的会话会跳过生成。清空自定义名称后，从下一次成功的用户回合恢复自动命名。通知唤醒、取消和失败的回合也会跳过。若生成失败、超过 30 秒或返回空白或多行文本，保留现有标题。切换会话后，结果仍归原会话，写入受[会话存储校验](../agent-store/README.md#automatic-session-titles)保护。

## 编排器

在「设置 → 模型」的「模型」标签管理提供商、模型和降级链。切到「编排器」，展开浏览、推理、执行或调度，选择提供商、模型、推理等级、工具权限和可选的备用模型。「为未配置角色使用此模型」可填充空缺。切换标签保留草稿，点「保存」后新任务使用已校验的配置。每个主备目标都可能接收任务上下文，请确认提供商有权处理这些材料。

在聊天输入框的模型按钮中选择「编排器」即可启用。未配置时可直接打开设置。选择「模型」进入「模型与思考」，选择具体模型会恢复手动模式。思考等级和[加速档位](../agent-llm/FAST_MODE.md)仅用于手选模型。编辑模型时可以分别配置 Fast 和 Ultra Fast。进入「模型与思考」的「思考」，通过闪电按钮切换当前模型可用的档位。

### 如何选择下一次请求的模型

[宿主](src/orch/routing.rs)根据当前模式、正在做的工作和已完成的工具组选择下一次请求的模型。一次普通回复可以直接结束。缺少其他依据时使用执行模型。

临时列一次目录或搜一次关键词，通常沿用当前角色。直接调用和 `batch_execute` 内的子调用都按网关实际授权并成功完成的操作判断。钩子改写参数后，以实际读取的文件为准。读取同一文件的不同范围只算一份材料，失败或被拒绝的子项保留在工具结果中，供模型处理。

| 角色 | 常见依据 |
| --- | --- |
| 浏览 | 尚未读到源文件，已完成多项不同的目录查询或搜索。重复同一查询只算一次 |
| 推理 | 同一次调查中读到了多个不同文件，或需要分析执行失败、处理图片或计划模式的工作 |
| 执行 | 实施修改、运行命令、继续核对执行结果、响应新指令，或当前材料超出其他角色的能力 |
| 调度 | 普通待办中建立了父子关系，或独立委派已返回结果 |

例如，先列目录再读取两个不同文件，无论分开调用还是放在同一批次，都可以转入推理。用过的选模依据随即清除，原始内容仍在会话历史中。接着定点读取单个文件时，可以回到执行角色继续修改。修改后的连续读取和搜索保留执行能力。新指令会清除上一次调查或核对的临时判断依据。

浏览、推理或调度需要可用的工具。设为「不使用工具」的角色会跳过，Plan 和 Goal 还要求这些角色的工具权限为「跟随会话」。执行角色按自身权限工作。目标必须能处理本次请求的必要附件、窗口和推理等级。

先尝试角色的主模型，必要时按配置顺序选择合格的备用模型。同一角色继续工作时沿用可用的当前部署。若模型已经开始输出，宿主保留收到的内容并报告中断，防止自动重放。

### 会话与权限

[普通会话](src/session.rs)管理工具、授权、审批、取消、检查点和答复。工具错误会随结果进入后续请求。新指令可使未执行的旧调用失效。Plan、Goal 和项目检查按会话规则处理。工具权限可设为不使用工具、只读或跟随会话。角色的权限始终受当前会话及工作区授权约束。

独立委派默认关闭。调度角色设为「跟随会话」后可单独开启。前台子任务使用当前调度部署和独立历史，不能继续委派。角色切换始终在原会话内进行。

### 上下文与用量

[请求视图](src/orch/context.rs)按目标窗口选择完整工具组，保留当前指令、最新结果和必要附件。重复且内容一致的纯读取可以在请求中去重。权威历史保留原始调用和结果，大窗口仍可读取较早的原文。复用读取结果前要核对实际路径、当前授权和文件或目录状态。私有推理及协议状态只在来源匹配时回放。

会话状态 `husk:orch` 保存开关，`husk:orch_rounds` 保存最近一次任务的请求报告。`orch.route` 和 `orch.usage` 记录实际角色、目标、Token、缓存及请求耗时。聊天顶部按父任务实际模型显示用量。前缀估算与提供商报告的缓存命中分别记录。不同部署之间的原生 KV 缓存不能直接转移。

运行 `nice -n 10 cargo test --locked -p husk-host --lib orch` 验证会话边界。对照方法见[目标与验收](../../docs/goals/orch.md)。

## Context-aware kernel callbacks

[`SessionActor`](src/session.rs) retains the same `Arc<ToolCtx>` passed to its
engine and supplies it to `HookChain::observe`. Tool/state hook implementations
accept the executing context. Ordinary sessions retain their existing command
hook behavior.

[`CommandAgentHook`](src/plugins.rs) refuses a matching scoped tool hook while
its execution-specific sandbox/profile binding is unavailable. A matching scoped
state hook reports that missing binding and skips the command. This is a safety
gate; scoped command-hook execution and session-mirror suppression require the
host's execution-service integration. Input and response hooks remain session
lifecycle callbacks.

The installed `ScopeGrant` returns an owned boxed future. Its caller awaits
`ToolCtx::grant_scope(...)`; unsupported actions and link-hub errors remain
errors. The link hub retains grant validation, persistence and live linked-root
refresh; sandbox capability checks remain in tool dispatch.
The callback owns its captured handles and strings and holds no synchronous
mutex guard across an await.

The session installs the [coding policy factory](../agent-coding/README.md#turn-policy)
without a captured workspace root. The installed scoped-child service factory
reads the current invocation's trusted private-view marker and builds an
independent Code Mode handler. Ordinary unscoped delegation uses ReAct.

## Legacy session execution views

[`SessionExecutionView`](src/execution_view.rs) owns a private snapshot of a
workspace and its prepared linked roots. A later pure addition is admitted
through the sandbox's checked root batch before the next owned execution.
Rejection leaves the existing snapshot and its leases unchanged. Revocation
still takes effect through the shared grant list. Bound contexts retain their
logical workspace path and shared Host services; workspace file capabilities
operate on the private view. The storage root must exist and satisfy the
sandbox's private-directory requirements.

Every bound context and open file retains a lease. Sealing waits for all leases
to be released. `try_seal` distinguishes pending leases from validation errors.
`publication_blockers` reports the current view's persistent shell services,
background jobs and Serena server with explicit stop operations. Inspection
does not stop healthy services or start Serena; all remaining invocation and
file leases must still be released before sealing.

Views retained after an invocation failure require explicit user authorization
to publish. Later private edits keep that requirement in place. The Host passes
the publication approval source explicitly; user approval still requires current
write access and conflict checks. Failed publication retains the decision state.

After review, publication checks current write authorization
for the entire diff and rechecks it at publication cancellation checkpoints.
Concurrent original-workspace edits remain conflicts in the publication report.
Callers retain the report's recovery material whenever publication is partial.

The view is exercised by the [execution-view tests](tests/execution_view.rs).
On macOS, these include three real isolated services, blocker inspection,
explicit stops, confirmed cleanup and publication into the original workspace.
## Code Mode runtime

Programming sessions keep the normal agent loop and expose an additional
`codemode` tool when the installed worker and preference allow it. Office
sessions and sessions without a worker retain direct tools. The persisted
`execution_strategy` values `code_mode` and `react` enable and disable this
extra tool. Existing session settings take priority over defaults.

The tool takes a single `code` string containing an async JavaScript body.

```js
const files = await Promise.all(["README.md", "Cargo.toml"].map(
    path => tools.smart_read({ path })
))
return files.map(file => file.split("\n").slice(0, 3))
```

The [worker bridge](src/code_mode/script.rs) uses a tools-only QuickJS worker
in an empty isolated directory. Calls go through the active registry, plugin
router, permissions, approvals, hooks, and workspace write tracker. Completed
effects survive subsequent exceptions and cancellation. Calls still running
at exit receive cancellation and drain before the script settles.

Use `ALL_TOOLS`, `await searchTools(query)`, `await describeTool(name)`, or
`await api(name)` for the active role's tools and public parameters. The gateway
checks permissions again at invocation. Successful calls inform the round router
once, including individual reads within a batch. Concurrent questions share one
visible card. Each timeout starts when its question is shown.

Filter large text inside the script. `image(result)` emits a single image or
a whole group. A group carries `result.note` and an ordered `result.images`
array of host-owned handles. Use `image(result.images[0])` to select the first.
An unknown handle or more than 16 emitted images fails the projection.
Only explicit `text`, `return`, `image` and console output,
duration and errors reach the model. The live chat shows the source and
nested operations. Checkpoints and replay redact the source. `exit()` ends
successfully. `store(key, value)` and `load(key)` share up to 16 KiB of JSON
in session state. Only successful scripts commit changes to this store.

The app gives each script 30 seconds of cumulative execution time. The clock
pauses while the worker blocks on a host tool, including questions, approvals
and delegated work. Computation still counts while a tool runs in parallel.
Tool timeouts, parent deadlines and cancellation apply throughout. The script
runtime has no ambient filesystem,
process or network access. Direct command sandbox settings apply to tools
called by a script.

### Compatibility with retained views

Only older private views require publication or discard. The chat shows the
recovery controls near the composer when such a view is pending. New scripts
do not create views or consume the legacy journal budget.

Tauri's `code_mode_state`, `execution_strategy_set` and `code_mode_resolve`
address an idle actor by root/session and await its actual result. Publication
decisions also match the view identity and revision. Host-only command messages
have no deserializable `UiCommand` representation. `code_mode.publication`
and `execution_strategy.changed` carry Host state independently of program
`code_mode.finished`.
Resolve results include the full publication report in `resolution`; status
exposes the durable `publication_report` and control phase. Applied paths,
conflicts, cancellation and native recovery locations remain available after
handler restart. Recovery-required publication keeps its effects and recovery
material until host reconciliation.

`cargo tauri dev` compiles `husk-code-mode-worker` beside `husk`. Startup
copies that file under the app data directory before installing the runtime,
so a dev build inside an open workspace is not used as the isolated
executable. Linux still has no trusted launcher or delegated cgroup, so Code
Mode stays unavailable there.

The session view control and immutable manifests live in
[`agent-store`](../agent-store/README.md#session-execution-views). Dropping an
unresolved handler retains the private directory by container and root identity.
The next handler reopens that directory when every identity still matches. A
mismatch is recovery required and is not deleted. A legacy view records the execution before launching its worker. After it exits, a read-only process-table
query must show that the recorded identity is gone. An unprovable result,
including another platform or a changed boot session, stays a recovery record
and is not signalled. Orphaned directories are not deleted automatically.
Retained manifests include the original file identities and permissions.
Manifests without that inventory require recovery. User publish/discard actions
use the store's user-decision authority and close the durable control before a
new view can take ownership. A sealed conflict or permission refusal permits a
new user decision; an interrupted publication remains recovery required.

The [runtime tests](tests/code_mode_runtime.rs) exercise real macOS isolation,
Engine gateway dispatch, successful publication, failure retention, real human
refusal and cancellation audit, exact actor controls and explicit service stops.
The same suite can exercise a prepared app sidecar:

```sh
node crates/app-tauri/prepare-code-mode-worker.mjs
HUSK_TEST_CODE_MODE_WORKER=/absolute/path/to/husk-code-mode-worker \
  CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=2 nice -n 10 \
  cargo test --locked -p husk-host --test code_mode_runtime
```

## Verification

From the workspace root:

```sh
CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 nice -n 10 cargo test --locked -p husk-host
```

The suite includes scope grants, plugin hooks, delegation, approvals and
cancellation.
