import { expect, test } from 'vitest';
import { codeModeTraceFromResult, reduceCodeMode } from '../code-mode-trace';
import type { CodeModeEventPayload } from '@/lib/agent-ipc/code-mode';
import { applyEvents } from '@/features/chat/hooks/apply-event';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { viewFromHistory } from '@/features/chat/hooks/view-from-history';
import type { UiEvent } from '@/types';

const event = (
	stage: string,
	patch: Partial<CodeModeEventPayload> = {}
): CodeModeEventPayload => ({
	identity: {
		execution_id: 'exec-1',
		call_id: 'call-1',
		control_request_id: 17,
		parent_call_id: null,
		session_id: '7',
		agent_id: 'agent-1',
		trace_id: null,
	},
	display: {
		version: 1,
		stage,
		summary: '分析当前工作区',
		expected_effect: '返回目录树',
		elapsed_ms: 12,
		program: null,
		response: null,
		error: null,
		view_id: 'view-1',
	},
	...patch,
});
const started: UiEvent = {
	ToolCallStarted: {
		name: 'code_mode',
		args_preview: '',
		call_id: 'call-1',
		parent: null,
		child_id: null,
	},
};
const progress = (payload: CodeModeEventPayload): UiEvent => ({
	Custom: { kind: 'code_mode.progress', payload },
});

test('structured display preserves same-stage operations and absorbs late progress', () => {
	const first = event('execution.running');
	const initial = reduceCodeMode(undefined, first);
	expect(reduceCodeMode(initial, first)).toBe(initial);
	const op = {
		id: 1,
		operation: 'fs.readText',
		name: null,
		state: 'accepted' as const,
		tool_call_id: 'inner-1',
	};
	const accepted = reduceCodeMode(initial, {
		...first,
		display: { ...first.display!, operation: op },
	});
	const completed = reduceCodeMode(accepted, {
		...first,
		display: { ...first.display!, operation: { ...op, state: 'completed' } },
	});
	expect(completed?.operations).toHaveLength(1);
	expect(completed?.operations?.[0].state).toBe('completed');
	const done = reduceCodeMode(
		completed,
		event('execution.completed', { ok: true })
	);
	expect(reduceCodeMode(done, event('execution.running'))).toBe(done);
	expect(done?.summary).toBe('分析当前工作区');
});

test('console JSON is not used as a display fallback', () => {
	expect(
		reduceCodeMode(undefined, {
			...event('execution.running'),
			display: undefined,
			console: JSON.stringify({ stage: 'execution.running' }),
		} as CodeModeEventPayload)
	).toBeUndefined();
});

test('an internal operation rejection can be handled without failing the program', () => {
	const accepted = reduceCodeMode(
		undefined,
		event('operation.completed', { ok: false })
	);
	expect(accepted?.ok).toBeUndefined();
	const complete = reduceCodeMode(
		accepted,
		event('execution.completed', { ok: true })
	);
	expect(complete?.ok).toBe(true);
});

test('a same-stage approval request keeps its exact request id', () => {
	const initial = reduceCodeMode(undefined, event('execution.running'));
	expect(
		reduceCodeMode(initial, event('execution.running', { request_id: 42 }))
			?.requestId
	).toBe(42);
});

test('ui is restored from persisted tool result and its call identity survives history replay', () => {
	const payload = event('execution.completed', { ok: true });
	const detail = JSON.stringify({ ui: payload });
	expect(codeModeTraceFromResult(detail)?.identity?.session_id).toBe('7');
	const view = viewFromHistory(
		[
			{ role: 'user', content: '检查程序' },
			{
				role: 'assistant',
				content: '',
				tool_calls: [
					{
						id: 'call-1',
						type: 'function',
						function: { name: 'code_mode', arguments: '{}' },
					},
				],
			},
			{ role: 'tool', tool_call_id: 'call-1', content: detail },
		],
		null,
		0
	);
	const item = view.items.find((row) => row.kind === 'tool');
	expect(item?.kind === 'tool' && item.codeMode?.stage).toBe(
		'execution.completed'
	);
	expect(item?.kind === 'tool' && item.callId).toBe('call-1');
});

test('host settlement closes interrupted Code Mode calls rather than skipping all of them', () => {
	const view = applyEvents(emptyView(), [
		started,
		progress(event('execution.running')),
		{ StateChanged: 'Finished' },
	]);
	const item = view.items.find((row) => row.kind === 'tool');
	expect(item?.kind === 'tool' && item.content).toBe('已中断');
	expect(item?.kind === 'tool' && item.codeMode?.stage).toBe(
		'execution.cancelled'
	);
});

test('pending cleanup stays pending after a turn ends and only the matching view controls it', () => {
	const base = emptyView();
	base.codeMode = {
		root: '/project',
		session_id: 7,
		execution_strategy: 'code_mode',
		runtime_available: true,
		view_id: 'view-1',
		revision: 1,
		view: { publication: 'pending' },
		drain_pending: true,
	};
	const view = applyEvents(base, [
		started,
		progress(event('collecting.results')),
		{ StateChanged: 'Finished' },
	]);
	const item = view.items.find((row) => row.kind === 'tool');
	expect(item?.kind === 'tool' && item.content).toBeUndefined();
	const other = applyEvents(
		{ ...base, codeMode: { ...base.codeMode, view_id: 'view-2' } },
		[
			started,
			progress(event('collecting.results')),
			{ StateChanged: 'Finished' },
		]
	);
	expect(other.items.find((row) => row.kind === 'tool')).toMatchObject({
		content: '已中断',
	});
});

test('duplicate events land on one exact call; a different execution cannot overwrite it', () => {
	const custom = progress(event('execution.started'));
	const view = applyEvents(emptyView(), [
		started,
		custom,
		custom,
		progress({
			...event('execution.failed'),
			identity: { ...event('').identity, execution_id: 'foreign' },
		}),
	]);
	expect(view.items.filter((row) => row.kind === 'tool')).toHaveLength(1);
	const item = view.items.find((row) => row.kind === 'tool');
	expect(item?.kind === 'tool' && item.codeMode?.executionId).toBe('exec-1');
});

test('Code Mode approval request id wins over a same-name child call', () => {
	const view = applyEvents(emptyView(), [
		started,
		progress(event('execution.running', { request_id: 42 })),
		{
			ToolCallStarted: {
				name: 'process.run',
				args_preview: '{}',
				call_id: 'operation-1',
				parent: 'call-1',
				child_id: null,
			},
		},
		{
			ApprovalRequested: {
				request_id: 42,
				tool_name: 'process.run',
				diff: 'patch',
				fuzzy: false,
				child_id: null,
			},
		},
	]);
	const codeMode = view.items.find(
		(item) => item.kind === 'tool' && item.name === 'code_mode'
	);
	const operation = view.items.find(
		(item) => item.kind === 'tool' && item.callId === 'operation-1'
	);
	expect(codeMode?.kind === 'tool' && codeMode.approval?.requestId).toBe(42);
	expect(operation?.kind === 'tool' && operation.approval).toBeUndefined();
});

test('a display arriving before ToolCallStarted still produces one main record', () => {
	const view = applyEvents(emptyView(), [
		progress(event('execution.started')),
		started,
	]);
	expect(view.items.filter((item) => item.kind === 'tool')).toHaveLength(1);
});

test('a real interrupt result closes a running card even when its final ui is missing', () => {
	const view = applyEvents(emptyView(), [
		started,
		progress(event('execution.running')),
		{
			ToolCallFinished: {
				name: 'code_mode',
				call_id: 'call-1',
				content: '已中断',
				ok: false,
				parent: null,
				child_id: null,
			},
		},
	]);
	const item = view.items.find((row) => row.kind === 'tool');
	expect(item?.kind === 'tool' && item.codeMode?.stage).toBe(
		'execution.cancelled'
	);
});
