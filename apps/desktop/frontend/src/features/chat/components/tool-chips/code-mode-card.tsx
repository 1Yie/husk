import { displayToolLabel } from '@/features/chat/components/tool-chips/display-label';
import { mixedOperations } from './tool-activity';
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { ActivityChevron } from '../activity-chevron';
import { Orb } from '@/features/chat/components/agent-orb/index';
import { Button } from '@/components/ui/button';
import { RowDetail } from '@/features/chat/components/tool-chips/row-detail';
import {
	codeModeStageLabel,
	codeModeTerminal,
	reduceCodeMode,
	type CodeModeTrace,
} from '@/features/chat/components/tool-chips/code-mode-trace';
import {
	readCodeModeEvents,
	readCodeModeOutput,
	codeModeSessionId,
	type CodeModeProgram,
	type CodeModeResponse,
	type ExecutionOwner,
	type OperationDisplay,
} from '@/lib/agent-ipc/code-mode';
import { useAgentStore } from '@/stores/agent-store';
import { cn } from '@/lib/utils';
import { ScrollShadowsX } from '@/components/ui/scroll-edges';

function clock(ms: number): string {
	const seconds = Math.max(0, Math.round(ms / 1000));
	return seconds < 60
		? `${seconds}s`
		: `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

function ArtifactText({ children }: { children: ReactNode }) {
	const ref = useRef<HTMLPreElement>(null);
	return (
		<div className="relative">
			<pre
				ref={ref}
				tabIndex={0}
				role="region"
				aria-label="执行输出"
				className="text-text-primary max-h-72 overflow-auto font-mono text-xs
					whitespace-pre select-text"
			>
				{children}
			</pre>
			<ScrollShadowsX scrollRef={ref} />
		</div>
	);
}

function OperationResult({
	owner,
	operation,
}: {
	owner?: ExecutionOwner;
	operation: OperationDisplay;
}) {
	const [open, setOpen] = useState(false);
	const [value, setValue] = useState<string>();
	const [error, setError] = useState<string>();
	useEffect(() => {
		if (!open || !owner || !operation.result) return;
		let active = true;
		setValue(undefined);
		setError(undefined);
		void readCodeModeOutput(owner, operation.result, () => active)
			.then((result) => {
				if (active) setValue(JSON.stringify(result, null, 2));
			})
			.catch((reason) => {
				if (active) setError(String(reason));
			});
		return () => {
			active = false;
		};
	}, [open, owner, operation.result]);
	return (
		<div className="text-text-secondary min-w-0 text-xs">
			<button
				type="button"
				aria-expanded={open}
				className="inline-flex min-h-6 max-w-full items-center gap-1.5
					text-left"
				onClick={() => setOpen((current) => !current)}
			>
				<span className="min-w-0 break-words">
					{operation.operation}
					{operation.name ? ` ${operation.name}` : ''}{' '}
					{operation.state === 'accepted'
						? '进行中'
						: operation.error_kind
							? '操作失败'
							: '完成'}
					{operation.duration_ms != null
						? ` ${clock(operation.duration_ms)}`
						: ''}
				</span>
				<ActivityChevron open={open} />
			</button>
			{open && (
				<div className="py-1">
					{error ? (
						<p role="alert">{error}</p>
					) : operation.result ? (
						value != null ? (
							<ArtifactText>{value}</ArtifactText>
						) : (
							<p>正在读取操作结果</p>
						)
					) : (
						<p>{operation.error_kind || '没有操作结果'}</p>
					)}
				</div>
			)}
		</div>
	);
}

function OperationFailureGroup({
	owner,
	operations,
}: {
	owner?: ExecutionOwner;
	operations: OperationDisplay[];
}) {
	const [open, setOpen] = useState(false);
	const first = operations[0]!;
	const failureText =
		first.error_kind === 'native'
			? '本地操作失败'
			: first.error_kind === 'tool'
				? '外部工具失败'
				: '操作失败';
	return (
		<div className="text-text-secondary min-w-0 text-xs">
			<button
				type="button"
				aria-expanded={open}
				className="inline-flex min-h-6 max-w-full items-center gap-1.5
					text-left"
				onClick={() => setOpen((current) => !current)}
			>
				<span className="min-w-0 break-words">
					{first.operation}
					{first.name ? ` ${first.name}` : ''} {failureText} ×{' '}
					{operations.length}
				</span>
				<ActivityChevron open={open} />
			</button>
			{open && (
				<div className="ml-3 flex min-w-0 flex-col gap-1">
					{operations.map((operation) => (
						<OperationResult
							key={operation.id}
							owner={owner}
							operation={operation}
						/>
					))}
				</div>
			)}
		</div>
	);
}

function groupOperations(operations: OperationDisplay[]) {
	const groups = new Map<string, OperationDisplay[]>();
	for (const operation of operations) {
		const key = operation.error_kind
			? JSON.stringify([
					'failure',
					operation.operation,
					operation.name,
					operation.error_kind,
					operation.state,
				])
			: JSON.stringify(['operation', operation.id]);
		const group = groups.get(key);
		if (group) group.push(operation);
		else groups.set(key, [operation]);
	}
	return [...groups].map(([key, operations]) => ({ key, operations }));
}

export function CodeModeCard({
	trace,
	detail,
	startedAt,
	running,
	failed,
	partialCount,
	tools,
	approvals,
	workspaceRoot,
	sessionKey,
	renderSource,
}: {
	trace: CodeModeTrace;
	detail?: string;
	startedAt?: number;
	running: boolean;
	failed: boolean;
	partialCount?: number;
	tools?: ReactNode;
	approvals?: ReactNode;
	workspaceRoot?: string;
	sessionKey?: string;
	renderSource: (code: string, targetLine?: number) => ReactNode;
}) {
	const [open, setOpen] = useState(false);
	const [detailsOpen, setDetailsOpen] = useState(false);
	const [now, setNow] = useState(() => Date.now());
	const [replay, setReplay] = useState<CodeModeTrace>();
	const [eventsError, setEventsError] = useState<string>();
	const [program, setProgram] = useState<CodeModeProgram>();
	const [response, setResponse] = useState<CodeModeResponse>();
	const [programError, setProgramError] = useState<string>();
	const [responseError, setResponseError] = useState<string>();
	const [copyState, setCopyState] = useState('复制源码');
	const [targetLine, setTargetLine] = useState<number>();
	const source = useRef<HTMLDivElement>(null);
	const identity = trace.identity;
	const sessionId = codeModeSessionId(identity?.session_id);
	const owner = useMemo<ExecutionOwner | undefined>(
		() =>
			workspaceRoot &&
			identity &&
			sessionId !== undefined &&
			identity.agent_id &&
			(sessionKey === undefined ||
				sessionKey === `${workspaceRoot}:${sessionId}`)
				? {
						root: workspaceRoot,
						sessionId,
						agentId: identity.agent_id,
						executionId: identity.execution_id,
					}
				: undefined,
		[
			workspaceRoot,
			sessionId,
			sessionKey,
			identity?.agent_id,
			identity?.execution_id,
		]
	);
	const ownerKey = owner ? JSON.stringify(owner) : '';
	const activeOwner = useRef(ownerKey);
	activeOwner.current = ownerKey;
	const display = trace.display ?? replay?.display;
	const current = trace.display ? trace : (replay ?? trace);
	const publication = useAgentStore((state) =>
		owner
			? state.views.get(`${owner.root}:${owner.sessionId}`)?.codeMode
			: undefined
	);
	const matchingView =
		display?.view_id != null && publication?.view_id === display.view_id;
	const draining = matchingView && publication?.drain_pending;
	const pendingPublication =
		matchingView && publication?.view.publication === 'pending';
	const executionError = display?.error ?? response?.error;
	const live = running && !codeModeTerminal(current.stage);
	const elapsed =
		live && startedAt != null
			? Math.max(current.elapsedMs, now - startedAt)
			: current.elapsedMs;
	const statusText = draining
		? '正在清理'
		: executionError?.kind === 'timeout'
			? '超时'
			: current.stage === 'queued'
				? '排队中'
				: current.stage === 'execution.timed_out'
					? '超时'
					: current.stage === 'execution.cancelled'
						? '已取消'
						: current.stage === 'unavailable'
							? failed
								? '执行失败'
								: '执行详情不可用'
							: current.ok === false || current.stage === 'execution.failed'
								? '执行失败'
								: codeModeStageLabel(current.stage);
	const validLine =
		executionError?.source &&
		Number.isSafeInteger(executionError.source.line) &&
		executionError.source.line > 0 &&
		program &&
		executionError.source.line <= program.code.split('\n').length
			? executionError.source.line
			: undefined;
	useEffect(() => {
		if (!live) return;
		const timer = window.setInterval(() => setNow(Date.now()), 1000);
		return () => window.clearInterval(timer);
	}, [live]);
	useEffect(() => {
		setOpen(false);
		setDetailsOpen(false);
		setReplay(undefined);
		setEventsError(undefined);
		setProgram(undefined);
		setResponse(undefined);
		setProgramError(undefined);
		setResponseError(undefined);
		setTargetLine(undefined);
		setCopyState('复制源码');
	}, [ownerKey]);
	useEffect(() => {
		if (!open || !owner) return;
		let active = true;
		const isActive = () => active && activeOwner.current === ownerKey;
		void readCodeModeEvents(owner, isActive)
			.then((payloads) => {
				if (!isActive()) return;
				let next: CodeModeTrace | undefined;
				for (const payload of payloads) next = reduceCodeMode(next, payload);
				setReplay(next);
			})
			.catch((reason) => {
				if (isActive()) setEventsError(String(reason));
			});
		return () => {
			active = false;
		};
	}, [open, owner, ownerKey]);
	useEffect(() => {
		if (!open) return;
		setProgram(undefined);
		setProgramError(undefined);
		setTargetLine(undefined);
		if (!owner || !display?.program) return;
		let active = true;
		const isActive = () => active && activeOwner.current === ownerKey;
		void readCodeModeOutput(owner, display.program, isActive)
			.then((value) => {
				const result = value as CodeModeProgram;
				if (
					!result ||
					typeof result.code !== 'string' ||
					!Object.prototype.hasOwnProperty.call(result, 'params')
				)
					throw new Error('程序 artifact 格式损坏');
				if (isActive()) setProgram(result);
			})
			.catch((reason) => {
				if (isActive()) setProgramError(String(reason));
			});
		return () => {
			active = false;
		};
	}, [open, owner, ownerKey, display?.program?.output_id]);
	useEffect(() => {
		if (!open) return;
		setResponse(undefined);
		setResponseError(undefined);
		if (!owner || !display?.response) return;
		let active = true;
		const isActive = () => active && activeOwner.current === ownerKey;
		void readCodeModeOutput(owner, display.response, isActive)
			.then((value) => {
				const result = value as CodeModeResponse;
				if (
					!result ||
					result.execution_id !== owner.executionId ||
					!Object.prototype.hasOwnProperty.call(result, 'output') ||
					!Array.isArray(result.console) ||
					!result.console.every(
						(line) =>
							['stdout', 'stderr'].includes(line.stream) &&
							typeof line.text === 'string'
					) ||
					!Array.isArray(result.calls)
				)
					throw new Error('执行响应 artifact 格式损坏或身份不匹配');
				if (isActive()) setResponse(result);
			})
			.catch((reason) => {
				if (isActive()) setResponseError(String(reason));
			});
		return () => {
			active = false;
		};
	}, [open, owner, ownerKey, display?.response?.output_id]);
	useEffect(() => {
		if (!targetLine) return;
		const line = source.current?.querySelector<HTMLElement>(
			`[data-code-line="${targetLine}"]`
		);
		line?.focus({ preventScroll: true });
		line?.scrollIntoView({ block: 'nearest' });
	}, [targetLine]);
	const operations = new Map(
		(replay?.operations ?? []).map((op) => [op.id, op])
	);
	for (const op of trace.operations ?? []) operations.set(op.id, op);
	const items = [...operations.values()];
	const operationGroups = groupOperations(items);
	const count = mixedOperations(items)?.failed ?? partialCount;
	const partial =
		count &&
		!live &&
		!draining &&
		executionError?.kind !== 'timeout' &&
		current.stage !== 'execution.timed_out' &&
		current.stage !== 'execution.cancelled';
	return (
		<div
			role="group"
			aria-label={displayToolLabel('codemode')}
			className="w-full min-w-0 overflow-hidden rounded-xl border
				border-[color-mix(in_srgb,var(--husk-n200)_80%,transparent)]
				bg-[color:var(--code-bg)]
				[--code-bg:color-mix(in_srgb,var(--husk-n100)_45%,var(--husk-bg))]"
		>
			<button
				type="button"
				aria-expanded={open}
				className="flex min-h-9 w-full min-w-0 items-center gap-2 px-2.5 py-2
					text-left hover:bg-neutral-100"
				onClick={() => setOpen((value) => !value)}
			>
				{live || draining ? (
					<Orb
						variant="G2"
						size={14}
						label={statusText}
						className="shrink-0 text-violet-600 dark:text-violet-400"
					/>
				) : (
					<span
						aria-hidden="true"
						className={cn(
							'h-1.5 w-1.5 shrink-0 rounded-full',
							partial
								? 'bg-amber-500'
								: current.ok === false || failed
									? 'bg-rose-500'
									: 'bg-emerald-500'
						)}
					/>
				)}
				<span className="text-text-primary shrink-0 text-xs font-medium">
					{displayToolLabel('codemode')}
				</span>
				<span className="text-text-secondary min-w-0 flex-1 truncate text-xs">
					{current.summary}
				</span>
				<span
					data-code-mode-status
					className="text-text-secondary shrink-0 text-xs"
				>
					{partial ? `${count} 个失败` : statusText}
					{live && elapsed >= 1000 ? (
						<span aria-hidden="true"> {clock(elapsed)}</span>
					) : null}
				</span>
				<ActivityChevron open={open} />
			</button>
			{!open && executionError?.kind === 'timeout' && (
				<p
					role="alert"
					className="px-2.5 pb-2 text-xs text-rose-600 dark:text-rose-400"
				>
					执行超时：{executionError.message}
				</p>
			)}
			{pendingPublication && (
				<p role="status" className="text-text-secondary px-2.5 pb-2 text-xs">
					改动待发布
				</p>
			)}
			{approvals}
			<RowDetail open={open}>
				<div inert={!open} className="flex min-w-0 flex-col gap-3 px-2.5 pb-2">
					<div className="min-w-0 space-y-0.5">
						<p
							className="text-text-primary text-sm leading-5 font-medium
								break-words"
						>
							{current.summary}
						</p>
						{current.expectedEffect ? (
							<p className="text-text-secondary text-xs leading-5 break-words">
								预期：{current.expectedEffect}
							</p>
						) : null}
					</div>
					{executionError && (
						<div
							role="alert"
							className="text-xs break-words text-rose-600 dark:text-rose-400"
						>
							{executionError.kind}：{executionError.message}
							{validLine != null && (
								<Button
									variant="ghost"
									size="sm"
									onClick={() => setTargetLine(validLine)}
								>
									定位第 {validLine} 行
									{Number.isSafeInteger(executionError.source?.column) &&
									executionError.source?.column &&
									executionError.source.column > 0
										? `，第 ${executionError.source.column} 列`
										: ''}
								</Button>
							)}
						</div>
					)}
					{!display && (
						<p role="alert" className="text-text-secondary text-xs">
							缺少结构化执行详情，保留此执行记录。
							{detail && !detail.trim().startsWith('{') ? detail : ''}
						</p>
					)}
					{!owner && (
						<p role="alert" className="text-text-secondary text-xs">
							执行来源缺失，无法读取程序和输出。
						</p>
					)}
					{eventsError && (
						<p role="alert" className="text-xs break-words text-rose-600">
							{eventsError}
						</p>
					)}
					<section className="min-w-0">
						<div
							className="text-text-primary mb-1 flex items-center
								justify-between gap-2 text-xs font-medium"
						>
							<h4>程序</h4>
							{program && (
								<Button
									variant="ghost"
									size="sm"
									onClick={() => {
										void navigator.clipboard
											.writeText(program.code)
											.then(() => setCopyState('已复制'))
											.catch(() => setCopyState('复制失败，请选择源码'));
									}}
								>
									{copyState}
								</Button>
							)}
						</div>
						{programError ? (
							<p role="alert" className="text-xs break-words text-rose-600">
								{programError}
							</p>
						) : program ? (
							<div className="relative">
								<div
									ref={source}
									tabIndex={0}
									role="region"
									aria-label="程序源码"
									className="max-h-80 overflow-auto px-[var(--code-inset)]
										font-mono text-xs [--code-inset:0.25rem]"
								>
									<div className="@container [--line-bg:var(--code-bg)]">
										<div className="min-w-max">
											{renderSource(program.code, targetLine)}
										</div>
									</div>
								</div>
								<ScrollShadowsX scrollRef={source} />
							</div>
						) : (
							<p className="text-text-secondary text-xs">
								{owner && display?.program
									? '正在读取程序'
									: '程序 artifact 不可用'}
							</p>
						)}
						{program && (
							<details className="text-text-secondary mt-1 text-xs">
								<summary className="min-h-6 cursor-pointer">参数</summary>
								<ArtifactText>
									{JSON.stringify(program.params, null, 2)}
								</ArtifactText>
							</details>
						)}
					</section>
					<section className="text-text-secondary min-w-0 text-xs">
						{responseError ? (
							<p role="alert" className="break-words text-rose-600">
								{responseError}
							</p>
						) : response ? (
							<>
								<h4 className="text-text-primary mb-1 font-medium">Console</h4>
								{response.console.length ? (
									<ArtifactText>
										{response.console
											.map((line) => `${line.stream}: ${line.text}`)
											.join('\n')}
									</ArtifactText>
								) : (
									<p>没有 Console 输出</p>
								)}
								<h4 className="text-text-primary mt-2 mb-1 font-medium">
									返回值
								</h4>
								<ArtifactText>
									{JSON.stringify(response.output, null, 2)}
								</ArtifactText>
							</>
						) : (
							<p>
								{owner && display?.response
									? '正在读取执行输出'
									: codeModeTerminal(current.stage)
										? '响应 artifact 不可用'
										: '等待执行输出'}
							</p>
						)}
					</section>
					<div className="min-w-0 border-t border-neutral-200 pt-1">
						<button
							type="button"
							aria-expanded={detailsOpen}
							className="text-text-primary inline-flex min-h-6 items-center
								gap-1.5 text-xs font-medium"
							onClick={() => setDetailsOpen((value) => !value)}
						>
							<span>执行详情</span>
							<ActivityChevron open={detailsOpen} />
						</button>
						<RowDetail open={detailsOpen}>
							<div inert={!detailsOpen} className="flex min-w-0 flex-col gap-1">
								{operationGroups.map(({ key, operations: group }) =>
									group.length > 1 && group[0]!.error_kind ? (
										<OperationFailureGroup
											key={key}
											owner={owner}
											operations={group}
										/>
									) : (
										group.map((operation) => (
											<OperationResult
												key={operation.id}
												owner={owner}
												operation={operation}
											/>
										))
									)
								)}
								{tools}
								<ol className="text-text-secondary text-xs">
									{current.stages.map((step, index) => (
										<li
											key={`${step.stage}-${index}`}
											className="flex justify-between gap-2"
										>
											<span>{codeModeStageLabel(step.stage)}</span>
											<span className="tabular-nums">
												{clock(step.elapsedMs)}
											</span>
										</li>
									))}
								</ol>
							</div>
						</RowDetail>
					</div>
				</div>
			</RowDetail>
		</div>
	);
}
