import { useCodeMode } from '@/features/chat/hooks/use-code-mode';
import {
	scriptToolStatus,
	type CodeModeState,
} from '@/lib/agent-ipc/code-mode';
import {
	displayToolLabel,
	toolCondition,
	toolCatalogLabel,
} from '@/features/chat/components/tool-chips/display-label';
import { useState } from 'react';
import type { ToolInspection } from '@/features/chat/hooks/stream-view';

function ToolName({ name }: { name: string }) {
	return (
		<span className="flex min-w-0 flex-wrap items-baseline gap-x-2 text-left">
			<span>{toolCatalogLabel(name)}</span>
			<code className="text-text-muted text-[11px] [overflow-wrap:anywhere]">
				{name}
			</code>
		</span>
	);
}

function Schema({ tool }: { tool: ToolInspection['sent'][string] }) {
	return (
		<div className="border-hairline space-y-2 border-l pb-2 pl-2 select-text">
			<p className="[overflow-wrap:anywhere] whitespace-pre-wrap">
				{tool.description}
			</p>
			<details>
				<summary className="text-text-primary cursor-pointer">参数定义</summary>
				<pre
					className="bg-hover mt-1 max-h-52 overflow-auto rounded p-2
						text-[11px]"
				>
					{JSON.stringify(tool.parameters, null, 2)}
				</pre>
			</details>
		</div>
	);
}

function ScriptToolSwitch({
	snapshot,
	running,
}: {
	snapshot: CodeModeState;
	running: boolean;
}) {
	const { state, busy, error, toggleScriptTool } = useCodeMode(
		snapshot.root,
		snapshot.session_id,
		running
	);
	const current = state ?? snapshot;
	const { requested, enabled } = scriptToolStatus(current);
	const pending = current.view.publication !== 'none';
	const reason = pending
		? '请先处理待确认的工作区改动'
		: current.fallback_reason === 'office'
			? '办公模式下暂不可用'
			: !current.runtime_available
				? '脚本运行时不可用'
				: running
					? '会话空闲后可更改'
					: enabled
						? '已启用'
						: '已关闭';
	return (
		<div className="border-hairline space-y-1 border-b pb-2">
			<label className="flex items-center justify-between gap-2">
				<span>脚本工具（{displayToolLabel('codemode')}）</span>
				<input
					type="checkbox"
					role="switch"
					checked={requested}
					disabled={
						running ||
						busy ||
						pending ||
						(!requested && !current.runtime_available)
					}
					onChange={(event) => void toggleScriptTool(event.target.checked)}
				/>
			</label>
			<p className="text-text-muted text-[11px]">
				{reason} · 更改从下次请求生效
			</p>
			{error && (
				<p role="alert" className="text-error">
					{error}
				</p>
			)}
		</div>
	);
}

export function ToolInspector({
	inspection: main,
	child,
	routed,
	execution,
	running = false,
}: {
	inspection: ToolInspection;
	child?: ToolInspection;
	routed?: Record<string, ToolInspection>;
	execution?: CodeModeState;
	running?: boolean;
}) {
	const [scope, setScope] = useState('main');
	const ids = Object.keys(routed ?? {});
	const selected = scope === 'child' ? child : routed?.[scope];
	const inspectingChild = !!selected;
	const inspection = selected ?? main;
	const [open, setOpen] = useState(false);
	const [query, setQuery] = useState('');
	const [expanded, setExpanded] = useState<string | null>(null);
	const filter = query.trim().toLowerCase();
	const match = (name: string) =>
		name.toLowerCase().includes(filter) ||
		toolCatalogLabel(name).toLowerCase().includes(filter);
	const sent = Object.entries(inspection.sent)
		.filter(([name]) => match(name))
		.sort(([, a], [, b]) => b.tokens - a.tokens);
	const deferred = inspection.deferred.filter(match);
	const omitted = Object.entries(inspection.omitted).filter(([name]) =>
		match(name)
	);
	return (
		<details
			className="text-text-secondary mx-3 mb-2 text-xs"
			onToggle={(event) => setOpen(event.currentTarget.open)}
		>
			<summary className="text-text-primary cursor-pointer py-1 font-medium">
				工具检查器
			</summary>
			{open && (
				<div className="space-y-2 pt-1">
					{(child || ids.length > 0) && (
						<select
							aria-label="检查请求"
							value={inspectingChild ? scope : 'main'}
							className="border-hairline bg-background w-full rounded border
								p-1"
							onChange={(event) => {
								setScope(event.target.value);
								setExpanded(null);
								setQuery('');
							}}
						>
							<option value="main">主会话 · 最近请求</option>
							{child && <option value="child">未标识子代理 · 最近请求</option>}
							{ids.map((id) => (
								<option key={id} value={id}>
									子代理 #{id} · 最近请求
								</option>
							))}
						</select>
					)}
					{!inspectingChild && execution && (
						<ScriptToolSwitch
							key={JSON.stringify([execution.root, execution.session_id])}
							snapshot={execution}
							running={running}
						/>
					)}
					<input
						type="search"
						aria-label="筛选工具名称"
						placeholder="搜索中文名称或工具 ID"
						className="border-hairline w-full rounded-md border bg-transparent
							px-2 py-1.5 select-text"
						value={query}
						onChange={(event) => setQuery(event.target.value)}
					/>
					{!sent.length && !deferred.length && !omitted.length && (
						<p>没有匹配的内置工具</p>
					)}
					{sent.length > 0 && (
						<div>
							<p className="text-text-muted mb-1 flex justify-between">
								<span>已发送 · {sent.length}</span>
								<span>估算 tokens</span>
							</p>
							{sent.map(([name, tool]) => (
								<div key={name}>
									<button
										type="button"
										aria-expanded={expanded === name}
										onClick={() => setExpanded(expanded === name ? null : name)}
										className="hover:bg-hover flex w-full items-center
											justify-between gap-2 rounded py-1 font-mono text-[11px]"
									>
										<ToolName name={name} />
										<span>{tool.tokens}</span>
									</button>
									{expanded === name && <Schema tool={tool} />}
								</div>
							))}
						</div>
					)}
					{deferred.length > 0 && (
						<div>
							<p className="text-text-muted mb-1">
								按需加载 · {deferred.length}
							</p>
							<ul className="space-y-1">
								{deferred.map((name) => (
									<li key={name}>
										<ToolName name={name} />
									</li>
								))}
							</ul>
							<p className="mt-1 text-[11px]">
								模型调用「搜索工具」后，本轮后续请求会带上匹配的定义。
							</p>
						</div>
					)}
					{omitted.length > 0 && (
						<details open={query.trim().length > 0}>
							<summary className="text-text-muted cursor-pointer">
								未发送 · {omitted.length} · 查看可用条件
							</summary>
							{omitted.map(([name, condition]) => (
								<div
									key={name}
									className="mt-1 flex justify-between gap-2 text-[11px]"
								>
									<ToolName name={name} />
									<span className="max-w-[45%] shrink-0 text-right">
										{inspection.excluded?.[name]
											? '原因 · ' + toolCondition(inspection.excluded[name])
											: '条件 · ' + toolCondition(condition)}
									</span>
								</div>
							))}
						</details>
					)}
					{inspection.external > 0 && (
						<p className="text-text-muted text-[11px]">
							另有 {inspection.external} 个外部工具
							{inspection.external_tokens != null &&
								'，约 ' + inspection.external_tokens + ' tokens'}
							，已隐藏其定义。
						</p>
					)}
				</div>
			)}
		</details>
	);
}
