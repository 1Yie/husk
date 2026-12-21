import { fireEvent, screen, within, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { ToolChips, type ToolChipRow } from '../index';
import { reduceCodeMode } from '../code-mode-trace';
import type {
	CodeModeEventPayload,
	ExecutionReadResult,
} from '@/lib/agent-ipc/code-mode';
import { invoke } from '@tauri-apps/api/core';
import { applyEvents } from '@/features/chat/hooks/apply-event';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { ChatStream } from '@/features/chat/components/chat-stream';
import { renderWithProviders } from '@/test/render';
import type { UiEvent } from '@/types';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
beforeEach(() => vi.resetAllMocks());
const payload = (id = '1'): CodeModeEventPayload => ({
	identity: {
		execution_id: `exec-${id}`,
		call_id: `call-${id}`,
		control_request_id: 17,
		parent_call_id: null,
		session_id: '7',
		agent_id: 'agent-1',
		trace_id: `trace-${id}`,
	},
	display: {
		version: 1,
		stage: 'execution.completed',
		summary: `分析工作区 ${id}`,
		expected_effect: '返回目录树',
		elapsed_ms: 20,
		program: null,
		response: null,
		error: null,
		view_id: null,
	},
	ok: true,
});
const row = (patch: Partial<ToolChipRow> = {}): ToolChipRow => ({
	id: 'code-1',
	label: 'code_mode',
	chip: '',
	status: 'done',
	codeMode: reduceCodeMode(undefined, payload()),
	...patch,
});

test('running status stays readable without announcing each elapsed tick', () => {
	const event = payload();
	const display = event.display;
	if (!display) throw new Error('execution display fixture is required');
	event.display = {
		...display,
		stage: 'execution.running',
		elapsed_ms: 1200,
	};
	renderWithProviders(
		<ToolChips
			rows={[
				row({
					status: 'running',
					codeMode: reduceCodeMode(undefined, event),
				}),
			]}
		/>
	);
	const toggle = screen.getByRole('button', { name: /Code Mode/ });
	expect(toggle).toHaveTextContent('JavaScript 正在执行');
	expect(toggle.querySelector('[role="status"]')).toBeNull();
	expect(toggle.querySelector('[aria-hidden="true"]')).toHaveTextContent('1s');
});

test.each(['host', '0', '-1', '1.5', '01', '1e2', '9007199254740992', 7])(
	'invalid session identity %s never starts an IPC read',
	(session) => {
		const p = payload();
		p.identity.session_id = session as string;
		renderWithProviders(
			<ToolChips
				workspaceRoot="/project"
				rows={[row({ codeMode: reduceCodeMode(undefined, p) })]}
			/>
		);
		fireEvent.click(screen.getByRole('button', { name: /Code Mode/ }));
		expect(screen.getByText(/执行来源缺失/)).toBeVisible();
		expect(invoke).not.toHaveBeenCalled();
	}
);

test('a valid identity for another visible session cannot read artifacts', () => {
	renderWithProviders(
		<ToolChips
			workspaceRoot="/project"
			sessionKey="/project:8"
			rows={[row()]}
		/>
	);
	fireEvent.click(screen.getByRole('button', { name: /Code Mode/ }));
	expect(screen.getByText(/执行来源缺失/)).toBeVisible();
	expect(invoke).not.toHaveBeenCalled();
});

test('missing ui stays as a visible main record with an explicit source error', () => {
	renderWithProviders(
		<ToolChips rows={[row({ codeMode: undefined, status: 'aborted' })]} />
	);
	const card = screen.getByRole('group', { name: 'Code Mode' });
	fireEvent.click(within(card).getByRole('button', { name: /Code Mode/ }));
	expect(within(card).getByText(/缺少结构化执行详情/)).toBeVisible();
	expect(within(card).getByText(/执行来源缺失/)).toBeVisible();
});

test('internal tools default to collapsed, while approvals remain visible outside the detail', () => {
	renderWithProviders(
		<ToolChips
			rows={[
				row({
					children: [
						{ id: 'tool', label: 'list_dir', chip: 'crates', status: 'done' },
						{
							id: 'approval',
							label: 'smart_read',
							chip: 'docs',
							status: 'running',
							approval: { requestId: 9, diff: '' },
						},
					],
				}),
			]}
		/>
	);
	const card = screen.getByRole('group', { name: 'Code Mode' });
	expect(within(card).getByText('待批准')).toBeVisible();
	expect(within(card).queryByText('查看目录')).toBeNull();
	fireEvent.click(within(card).getByRole('button', { name: /Code Mode/ }));
	expect(within(card).queryByText('查看目录')).toBeNull();
	fireEvent.click(within(card).getByRole('button', { name: '执行详情' }));
	expect(within(card).getByText('查看目录')).toBeVisible();
});

test('counts individual failures in a mixed group of repeated operations', () => {
	const trace = reduceCodeMode(undefined, payload())!;
	trace.operations = [1, 2, 3].map((id) => ({
		id,
		operation: 'fs.readDir',
		name: null,
		state: 'completed',
		error_kind: id === 1 ? null : 'native',
	}));
	renderWithProviders(<ToolChips rows={[row({ codeMode: trace })]} />);
	expect(screen.getByRole('button', { name: /Code Mode/ })).toHaveTextContent(
		'2 个失败'
	);
});

test('repeated failed operations collapse into a group and retain individual details', () => {
	let trace: ReturnType<typeof reduceCodeMode>;
	for (const id of [1, 2, 3]) {
		const event = payload();
		event.display = {
			...event.display!,
			stage: 'execution.failed',
			operation: {
				id,
				operation: 'fs.readDir',
				name: null,
				state: 'completed',
				error_kind: 'native',
			},
		};
		trace = reduceCodeMode(trace!, event);
	}
	renderWithProviders(<ToolChips rows={[row({ codeMode: trace! })]} />);

	const card = screen.getByRole('group', { name: 'Code Mode' });
	fireEvent.click(within(card).getByRole('button', { name: /Code Mode/ }));
	fireEvent.click(within(card).getByRole('button', { name: '执行详情' }));

	const group = within(card).getByRole('button', {
		name: 'fs.readDir 本地操作失败 × 3',
	});
	expect(group).toHaveAttribute('aria-expanded', 'false');
	expect(
		within(card).queryAllByRole('button', { name: /fs\.readDir 操作失败/ })
	).toHaveLength(0);

	fireEvent.click(group);
	expect(group).toHaveAttribute('aria-expanded', 'true');
	expect(
		within(card).getAllByRole('button', { name: /fs\.readDir 操作失败/ })
	).toHaveLength(3);
});

test('parent deadline failures are identified as timeouts in the collapsed card', () => {
	const event = payload();
	event.display = {
		...event.display!,
		stage: 'execution.failed',
		error: { kind: 'timeout', message: 'parent execution deadline exceeded' },
	};
	renderWithProviders(
		<ToolChips rows={[row({ codeMode: reduceCodeMode(undefined, event) })]} />
	);

	const card = screen.getByRole('group', { name: 'Code Mode' });
	expect(within(card).getByText('超时')).toBeVisible();
	expect(
		within(card).getByText('执行超时：parent execution deadline exceeded')
	).toBeVisible();
});

test('concurrent same-name tools attach by call identity instead of the latest program name', () => {
	const events: UiEvent[] = [{ UserPrompt: '并发执行' }];
	for (const id of ['1', '2']) {
		const p = payload(id);
		p.display = {
			...p.display!,
			stage: 'execution.running',
			operation: {
				id: 1,
				operation: 'tools.call',
				name: 'list_dir',
				state: 'accepted',
				tool_call_id: `inner-${id}`,
			},
		};
		events.push(
			{
				ToolCallStarted: {
					name: 'code_mode',
					args_preview: '',
					call_id: `call-${id}`,
					parent: null,
					child_id: null,
				},
			},
			{ Custom: { kind: 'code_mode.progress', payload: p } }
		);
	}
	for (const id of ['1', '2'])
		events.push({
			ToolCallStarted: {
				name: 'list_dir',
				args_preview: `folder-${id}`,
				call_id: `inner-${id}`,
				parent: 'code_mode',
				child_id: null,
			},
		});
	renderWithProviders(
		<ChatStream
			view={applyEvents(emptyView(), events)}
			sessionKey="/project:7"
		/>
	);
	const cards = screen.getAllByRole('group', { name: 'Code Mode' });
	for (const [index, card] of cards.entries()) {
		fireEvent.click(within(card).getByRole('button', { name: /Code Mode/ }));
		fireEvent.click(within(card).getByRole('button', { name: '执行详情' }));
		expect(within(card).getByText(`folder-${index + 1}`)).toBeVisible();
		expect(within(card).queryByText(`folder-${2 - index}`)).toBeNull();
	}
});

test('artifacts load only on expansion and keep JSON null separate from Console', async () => {
	const p = payload();
	const program = JSON.stringify({
		code: 'console.log("你好");\nreturn null;',
		params: { path: '.' },
	});
	const response = JSON.stringify({
		execution_id: 'exec-1',
		output: null,
		error: null,
		console: [{ stream: 'stdout', text: '你好' }],
		calls: [],
		duration_ms: 20,
	});
	const outputs = new Map([
		['program', program],
		['response', response],
	]);
	const ref = (output_id: string) => ({
		output_id,
		total_bytes: new TextEncoder().encode(outputs.get(output_id)!).length,
		media_type: 'application/json',
	});
	p.display = {
		...p.display!,
		program: ref('program'),
		response: ref('response'),
	};
	vi.mocked(invoke).mockImplementation(async (_command, args) => {
		const read = (
			args as {
				payload: { read: { kind: string; output_id: string; offset: number } };
			}
		).payload.read;
		if (read.kind === 'events')
			return {
				kind: 'events',
				events: [],
				next_sequence: 0,
				complete: true,
				status: 'completed',
			};
		const bytes = [...new TextEncoder().encode(outputs.get(read.output_id)!)];
		return {
			kind: 'output',
			output: ref(read.output_id),
			offset: read.offset,
			bytes: bytes.slice(read.offset),
			next_offset: bytes.length,
			complete: true,
		} satisfies ExecutionReadResult;
	});
	renderWithProviders(
		<ToolChips
			workspaceRoot="/project"
			rows={[row({ codeMode: reduceCodeMode(undefined, p) })]}
		/>
	);
	expect(invoke).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole('button', { name: /Code Mode/ }));
	expect(await screen.findByText('null', { selector: 'pre' })).toBeVisible();
	expect(screen.getByText('stdout: 你好')).toBeVisible();
	expect(screen.getByText(/console/)).toBeVisible();
	await waitFor(() =>
		expect(invoke).toHaveBeenCalledWith(
			'agent_session',
			expect.objectContaining({
				id: 7,
				path: '/project',
				payload: expect.objectContaining({
					agent_id: 'agent-1',
					execution_id: 'exec-1',
				}),
			})
		)
	);
});
