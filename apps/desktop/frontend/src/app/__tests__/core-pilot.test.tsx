import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from '@testing-library/react';
import { afterEach, expect, test, vi } from 'vitest';
import { Pilot } from '../core-pilot';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));
afterEach(() => {
	cleanup();
	invoke.mockReset();
});

test('editor transcripts stay read-only and the next prompt targets the selected desktop session', async () => {
	invoke.mockImplementation(async (command, { action }) => {
		expect(command).toBe('core_request');
		switch (action.op) {
			case 'info':
				return { pid: 123 };
			case 'tick':
				return 'one';
			case 'list':
				return [
					{ id: 1, title: '[ACP] Test' },
					{ id: 2, title: 'Other' },
				];
			case 'inspect':
				return {
					session: action.id,
					generation: 'abc',
					editor_active: action.id === 1,
					history: [{ role: 'assistant', content: 'Reply ' + action.id }],
				};
			case 'prompt':
				return true;
			default:
				throw Error(action.op);
		}
	});
	render(<Pilot />);
	await screen.findByText('Reply 1');
	expect(screen.queryByRole('textbox')).toBeNull();
	fireEvent.click(screen.getByText('Other'));
	await screen.findByText('Reply 2');
	fireEvent.change(screen.getByRole('textbox'), {
		target: { value: 'second' },
	});
	fireEvent.click(screen.getByLabelText('发送'));
	await waitFor(() =>
		expect(invoke).toHaveBeenCalledWith('core_request', {
			action: {
				op: 'prompt',
				id: 2,
				text: 'second',
				generation: 'abc',
				request_id: expect.any(String),
			},
		})
	);
});

test('tool decisions include the observed session, actor and approval ids', async () => {
	invoke.mockImplementation(async (_, { action }) => {
		if (action.op === 'tick') return 'abc-1';
		if (action.op === 'info') return { pid: 123 };
		if (action.op === 'list') return [{ id: 7, title: 'Task', running: true }];
		if (action.op === 'inspect')
			return {
				session: 7,
				generation: 'abc',
				status: { instance: 13, running: true },
				history: [],
				approval: {
					ApprovalRequested: {
						request_id: 91,
						tool_name: 'apply_patch',
						diff: 'example',
					},
				},
			};
		return true;
	});
	render(<Pilot />);
	fireEvent.click(await screen.findByText('拒绝'));
	await waitFor(() =>
		expect(invoke).toHaveBeenCalledWith('core_request', {
			action: {
				op: 'decide',
				generation: 'abc',
				id: 7,
				instance: 13,
				request_id: 91,
				approved: false,
			},
		})
	);
});

test('managed MCP needs a separate confirmation bound to the reviewed manifest', async () => {
	const item = {
		source: '/project/mcp/test',
		id: 'test',
		revision: 'abc',
		enabled: false,
		supported: true,
		command: '/bin/test',
	};
	invoke.mockImplementation(async (_, { action }) => {
		if (action.op === 'list') return [];
		if (action.op === 'tick') return 'one';
		if (action.op === 'connectors')
			return { generation: 'g', epoch: 3, items: [item] };
		if (action.op === 'change_connector') return true;
	});
	render(<Pilot />);
	fireEvent.click(screen.getByText('插件与 MCP'));
	fireEvent.click(await screen.findByText('启用'));
	expect(screen.getByText('/bin/test')).toBeTruthy();
	expect(
		invoke.mock.calls.some(([, r]) => r.action.op === 'change_connector')
	).toBe(false);
	fireEvent.click(screen.getByText('确认启动'));
	await waitFor(() =>
		expect(invoke).toHaveBeenCalledWith('core_request', {
			action: {
				op: 'change_connector',
				action: 'enable',
				epoch: 3,
				generation: 'g',
				source: item.source,
				revision: 'abc',
			},
		})
	);
});

test('device requests need local confirmation and switching sessions drops the native grant', async () => {
	invoke.mockImplementation(async (channel, { action }) => {
		if (channel === 'managed_device') {
			if (action.op === 'start') return { key: -7, browser: false };
			if (action.op === 'poll')
				return {
					pending: {
						request: 15,
						name: 'ui_snapshot',
						args: { app: 'Fixture' },
					},
				};
			return true;
		}
		if (action.op === 'info') return { managed: true };
		if (action.op === 'tick') return 'g-1';
		if (action.op === 'list')
			return [
				{ id: 1, title: 'First' },
				{ id: 2, title: 'Second' },
			];
		if (action.op === 'inspect')
			return { session: action.id, generation: 'g', history: [] };
	});
	render(<Pilot />);
	fireEvent.change(await screen.findByRole('textbox'), {
		target: { value: '/computer test' },
	});
	fireEvent.click(screen.getByLabelText('发送'));
	await screen.findByText(/Fixture/);
	expect(invoke.mock.calls.some(([, r]) => r.action.op === 'decide')).toBe(
		false
	);
	fireEvent.click(screen.getByText('在本机执行一次'));
	expect(invoke).toHaveBeenCalledWith('managed_device', {
		action: { op: 'decide', request: 15, key: -7, approved: true },
	});
	fireEvent.click(screen.getByText('Second'));
	await waitFor(() =>
		expect(invoke).toHaveBeenCalledWith('managed_device', {
			action: { op: 'stop', key: -7 },
		})
	);
	expect(screen.queryByText(/Fixture/)).toBeNull();
});

test('paging counts every returned message including hidden system and tool rows', async () => {
	const cursors: Array<number | undefined> = [];
	invoke.mockImplementation(async (_, { action }) => {
		if (action.op === 'tick') return 'g-1';
		if (action.op === 'list') return [{ id: 1, title: 'History' }];
		if (action.op === 'inspect') {
			cursors.push(action.before);
			const history =
				action.before === undefined
					? [
							{ role: 'user', content: 'latest' },
							{ role: 'assistant', content: 'done' },
						]
					: action.before === 4
						? [
								{ role: 'assistant' },
								{ role: 'tool', content: 'result' },
								{ role: 'assistant', content: 'middle' },
							]
						: [{ role: 'system', content: 'hidden' }];
			return {
				session: 1,
				generation: 'g',
				revision: 'r',
				total: 6,
				turn_offset: 1,
				history,
			};
		}
	});
	render(<Pilot />);
	fireEvent.click(await screen.findByText('加载更早的对话'));
	await screen.findByText('middle');
	fireEvent.click(screen.getByText('加载更早的对话'));
	await waitFor(() => expect(screen.queryByText('加载更早的对话')).toBeNull());
	expect(cursors).toEqual([undefined, 4, 1]);
	expect(screen.queryByText('hidden')).toBeNull();
});

test.each([0, 1, null])(
	'shows interrupted progress only for recovered drafts (%s)',
	async (unknown) => {
		invoke.mockImplementation(async (_, { action }) => {
			if (action.op === 'tick') return 'abc-1';
			if (action.op === 'info') return { pid: 123 };
			if (action.op === 'list') return [{ id: 7, title: 'Task' }];
			if (action.op === 'inspect')
				return {
					session: 7,
					generation: 'abc',
					recovery_unknown_tools: unknown,
					history: [{ role: 'assistant', content: 'Saved progress' }],
				};
			throw Error(action.op);
		});
		render(<Pilot />);
		await screen.findByText('Saved progress');
		expect(!!screen.queryByText(/上次任务中断/)).toBe(unknown !== null);
		expect(!!screen.queryByText(/1 项工具操作的执行结果待确认/)).toBe(
			unknown === 1
		);
	}
);
