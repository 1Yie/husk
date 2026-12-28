+++
owns = ["crates/llm/**"]
forbidden_deps = ["agent-kernel", "agent-ipc"]
invariants = ["密钥不以明文进入请求体或日志", "StreamChunk::Keepalive 只表示上游还活着：不携带内容，不得进入会话历史、检查点草稿或 UI 事件"]
+++

LLM provider 层：把各家协议归一为 StreamChunk。

关键词：provider, streaming, openai, anthropic, gemini, rig bridge, api key, keyring, masking, sampler, reasoning summary, keepalive

## 职责

- 只有供应商返回的结构化工具调用会产生工具事件。普通回复中的调用示例完整保留在流和历史中。
- `rig_bridge` 将 `NoticeKind::Host` 的报告正文包在 `host-notice` 围栏中，转义正文里的结束标签，随附图片复用用户消息编码。报告和图片均以用户权限发送。

- `AppConfig.orch` 保存浏览、推理、执行、调度的主备目标、推理等级和工具权限。`OrchConfig::validate` 校验目标及委派授权，`Target::resolve` 合并模型兼容配置并保护受控请求字段。`PromptCache::active_lifetime` 给出当前保留策略下的前缀有效期。
- `FastTier` 在默认、Fast 和 Ultra Fast 中选择一档。`WireSettings::resolve` 只应用当前模型对应的[请求配置](../crates/llm/FAST_MODE.md)，保留逻辑模型和思考等级。
- `rig_bridge` 是唯一的 provider 实现，按 `ProviderKind`（openai_completions / openai_responses / openai_codex_responses / anthropic / gemini）分发，方言差异由 `ProviderCompat` 处理
- 配置加载、密钥解析（env:/keyring:）、出站脱敏（`EgressMasker`）、重试与续写
- 连通探测（`probe::probe_provider`）：用独立短超时 HTTP 客户端经真实 `RigProvider` 发最小单轮请求，首块有效响应或完成即止，并在返回错误前脱敏已解析密钥（含 URL 编码形式）
- 客户端标识：[Core 入口](../apps/core/src/main.rs)启动时通过 `set_client_user_agent` 设置 `User-Agent`，使用工作区产品版本，单个 provider 可用 `userAgent` 覆盖——按客户端路由或计量的网关要求客户端自报名称，而非挂 SDK 名
- 提示词缓存：请求侧断点与 `prompt_cache_key`/粘性路由头（`HUSK_CACHE_RETENTION`），路由键由调用方传入的会话身份经 SHA-256 截断派生（`build_with_conversation`），同一会话内重建 provider 不换键；`cache_warm` 按模型 `promptCache` 寿命与价格在过期前重放上一次请求保活（`HUSK_CACHE_WARMING`）
- 会话亲缘头（`x-session-affinity` / `x-session-id` / `x-opencode-session`，方言由 `sessionAffinityFormat` 选择）：未设开关时对网关端点默认发送，对第一方厂商端点（api.openai.com / api.anthropic.com / generativelanguage.googleapis.com）默认不发；显式 `sendSessionAffinityHeaders = true` 或自报 `sessionAffinityHeaders` 则任何端点都发，显式 `false` 任何端点都不发；未知网关可用 `sessionAffinityHeaders` 自报头名（列表或逗号分隔字符串），优先于方言；与 `HUSK_CACHE_RETENTION` 解耦
- 推理摘要：思考开启且不是严格回放后端时，三条线路请求可见的推理摘要（Responses `reasoning.summary`、Anthropic `thinking.display`、Gemini `includeThoughts`）；请求在流开始前被 400/422 拒绝，就去掉摘要字段重发一次。完整推理块只取 `Text` 与 `Summary`——加密与 redacted 载荷是回放令牌，不是给用户看的文字
- 存活信号：四条线路的响应体都经同一个包装客户端，每收到一段字节记一次脉搏；上游静默超过一个周期、而这期间仍有字节到达（保活 ping、SSE 注释、不外显的事件），就向调用方送一个 `StreamChunk::Keepalive`。采样器据此重置空闲计时，不外显的长思考不会被当成卡死而整段重发；上游真的一个字节都不发时，空闲计时照旧生效
- 入站修补：同一个包装客户端在 Rig 解码前逐帧修补网关偏差——给缺 `created_at` 的 `response.*` 帧补 0，给缺 `arguments` 的 `function_call` 起始项补空串；其余行逐字节原样透传，工具参数仍由后续 delta 帧给出

- 推理来源由 `ProviderState` 随已完成的响应保存，按协议、端点、账户、实际请求头及生效模型核对。切回手选模型也走 `model_history`。跨来源请求去掉私有推理与原生回放数据，保留可见答复和工具组。Responses 原生状态与 Gemini 签名优先使用各自的回放格式。
- 模型消息投影：`to_rig_messages_with_plan` 在四种协议转换前跳过 `NoticeKind::System` 反馈和 UI-only 元数据；真实 system 指令、用户任务、assistant 回复和 host 结果仍进入模型上下文。旧记录的 UI 反馈由展示层独立处理。

## 不做

- 不知道工具语义与会话状态

## 对外契约

- `LlmProvider` 和 `StreamChunk` 的定义位于 Korei 的 `agent-llm-core`，由 [husk-llm](../crates/llm/src/lib.rs) 再导出。厂商协议转换由本包处理。
- 流成功以协议完成事件为准。HTTP 响应体读取中断属于传输错误，允许重放时按采样器的重试策略处理。HTTP 正常结束但缺少完成事件、JSON 解析失败和响应协议错误均保留部分输出并停止本次请求，不触发传输重试。
- Codex WS 的普通响应事件（含 `response.created`）构成 started 边界。首事件前的传输失败可在同一请求内用完整历史、原生状态、参数及 HTTP 头进行一次 SSE 恢复；started 后、恢复再次失败、协议或显式服务错误均结束该请求并保留已有输出。取消通过丢弃流释放 socket 与会话锁；每个独立请求按原 transport 政策重新选择。分类与有限恢复由 `codex_transport` 和 `rig_bridge` 管理，request-local 状态经 Responses exchange 跨过 Rig 错误格式化边界，向 Sampler 返回 `NonRetryableProviderError`；其余 provider 保留各自重试策略。
- Gemini 工具调用签名通过 `ProviderState` 随 assistant 消息持久化；`rig_bridge` 校验来源、模型和对应调用后回放。签名只用于协议回放，不进入可见输出。
- Gemini 原生请求与原生流读取使用局部空 subscriber，保护 payload 中的签名；Husk 的错误、用量和 Sampler 日志保持原有路径，其他协议的日志保持启用。
- `StreamChunk::Keepalive` 不带内容、不是输出：采样器吸收它，不会转给回合循环；任何直接消费 provider 流的一方（如检查点）都不得把它当作第一块内容或写进草稿
- `ProviderFactory` 接受一个不透明的会话身份字符串（宿主给出且须含本机私有盐，本层只做哈希），未提供时按实例生成随机路由键
