import { displayToolLabel } from '@/features/chat/components/tool-chips/display-label';
import type {
	CodeModeEventPayload,
	CodeModeIdentity,
	ExecutionDisplay,
	OperationDisplay,
} from '@/lib/agent-ipc/code-mode';
export type { CodeModeEventPayload } from '@/lib/agent-ipc/code-mode';

export interface CodeModeStage {
	stage: string;
	elapsedMs: number;
}

export interface CodeModeTrace {
	executionId: string;
	identity?: CodeModeIdentity;
	display?: ExecutionDisplay;
	operations?: OperationDisplay[];
	summary: string;
	expectedEffect: string;
	stage: string;
	elapsedMs: number;
	stages: CodeModeStage[];
	ok?: boolean;
	requestId?: number;
}

const TERMINAL = new Set([
	'execution.completed',
	'execution.failed',
	'execution.cancelled',
	'execution.timed_out',
]);

const LABELS = {
	'execution.started': '请求已接收',
	'snapshot.preparing': '正在准备 Snapshot',
	'snapshot.committed': 'Snapshot 已提交',
	'runtime.initializing': '正在启动 Runtime',
	'execution.running': 'JavaScript 正在执行',
	'tool.started': '正在调用工具',
	'tool.completed': '工具已返回',
	'operation.accepted': '正在执行操作',
	'operation.completed': '操作已返回',
	'collecting.results': '正在收集结果',
	'execution.completed': '执行完成',
	'execution.failed': '执行失败',
	'execution.cancelled': '已取消',
	'execution.timed_out': '执行超时',
	'execution.drain_pending': '正在清理',
	drain_pending: '正在清理',
	queued: '排队中',
	unavailable: '执行详情不可用',
} satisfies Record<string, string>;

export function codeModeTerminal(stage: string): boolean {
	return TERMINAL.has(stage);
}

function hasStageLabel(stage: string): stage is keyof typeof LABELS {
	return Object.prototype.hasOwnProperty.call(LABELS, stage);
}

export function codeModeStageLabel(stage: string): string {
	return hasStageLabel(stage) ? LABELS[stage] : stage;
}

export function codeModeTraceFromResult(
	detail: string | undefined,
	current?: CodeModeTrace,
	callId?: string
): CodeModeTrace | undefined {
	if (!detail) return current;
	try {
		const result = JSON.parse(detail) as { ui?: CodeModeEventPayload };
		if (callId && result.ui?.identity?.call_id !== callId) return current;
		return result.ui ? reduceCodeMode(current, result.ui) : current;
	} catch {
		return current;
	}
}

export function reduceCodeMode(
	current: CodeModeTrace | undefined,
	payload: CodeModeEventPayload
): CodeModeTrace | undefined {
	const identity = payload?.identity;
	const display = payload?.display;
	if (!identity?.execution_id || display?.version !== 1 || !display.stage)
		return current;
	if (current && current.executionId !== identity.execution_id) return current;
	if (current && TERMINAL.has(current.stage) && display.stage !== current.stage)
		return current;
	if (
		current &&
		JSON.stringify(current.display) === JSON.stringify(display) &&
		(payload.request_id === undefined ||
			payload.request_id === current.requestId) &&
		(typeof payload.ok !== 'boolean' || payload.ok === current.ok)
	)
		return current;
	const stages = [...(current?.stages ?? [])];
	if (stages.at(-1)?.stage !== display.stage)
		stages.push({ stage: display.stage, elapsedMs: display.elapsed_ms });
	const operations = [...(current?.operations ?? [])];
	const operation = display.operation;
	if (operation) {
		const index = operations.findIndex((item) => item.id === operation.id);
		if (index < 0) operations.push(operation);
		else operations[index] = { ...operations[index], ...operation };
	}
	let ok = current?.ok;
	if (codeModeTerminal(display.stage)) {
		ok =
			typeof payload.ok === 'boolean'
				? payload.ok
				: display.stage === 'execution.completed';
	}
	return {
		executionId: identity.execution_id,
		identity,
		display,
		operations,
		summary:
			display.summary ||
			current?.summary ||
			`执行 ${displayToolLabel('codemode')} 程序`,
		expectedEffect: display.expected_effect || current?.expectedEffect || '',
		stage: display.stage,
		elapsedMs: display.elapsed_ms,
		stages,
		ok,
		requestId: payload.request_id ?? current?.requestId,
	};
}
