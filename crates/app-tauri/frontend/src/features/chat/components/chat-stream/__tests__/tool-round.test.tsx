import { applyEvents } from '@/features/chat/hooks/apply-event';
import { fireEvent, screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import { emptyView, type StreamItem } from '@/features/chat/hooks/stream-view';
import { renderWithProviders } from '@/test/render';
import { ChatStream } from '../index';

const thought = (text: string, startedAt: number): StreamItem => ({
	kind: 'thinking',
	text,
	startedAt,
	done: true,
	ts: startedAt + 1000,
});
const tool = (id: string, startedAt: number): StreamItem => ({
	kind: 'tool',
	name: 'smart_read',
	args: id,
	callId: id,
	startedAt,
	content: 'ok',
	ok: true,
	ts: startedAt + 2000,
});
const renderTurn = (items: StreamItem[], streaming = false) => (
	<ChatStream
		sessionKey="tool-round"
		view={{ ...emptyView(), items, streaming, turnStartedAt: Date.now() }}
	/>
);
const round: StreamItem[] = [
	{ kind: 'user', text: '查看结构' },
	thought('first trace', 1000),
	tool('one.ts', 2000),
	thought('second trace', 4000),
	tool('two.ts', 5000),
];

test('replayed tool rounds use one clock and reveal the original order', () => {
	renderWithProviders(renderTurn(round));
	const summary = screen.getByRole('button', {
		name: /已思考并调用 2 次工具.*6s/,
	});
	expect(screen.queryByRole('button', { name: /思考过程/ })).toBeNull();
	fireEvent.click(summary);
	const rows = screen.getAllByRole('button', { name: /思考过程|读取文件/ });
	expect(rows.map((row) => row.textContent)).toEqual(
		['first trace', 'one.ts', 'second trace', 'two.ts'].map((value) =>
			expect.stringContaining(value)
		)
	);
	fireEvent.click(summary);
	expect(screen.queryByRole('button', { name: /思考过程/ })).toBeNull();
});

test('the turn clock persists while the activity header describes only the current phase', () => {
	const thinking: StreamItem = {
		kind: 'thinking',
		text: 'second trace',
		done: false,
	};
	const { rerender } = renderWithProviders(renderTurn([thinking], true));
	const clock = document.getElementById('chat-reply-wait');
	expect(clock).toHaveTextContent('正在回复');
	expect(screen.getByRole('button', { name: /思考中/ })).toHaveAccessibleName(
		/second trace/
	);
	rerender(renderTurn([...round.slice(0, 3), thinking], true));
	const group = screen.getByRole('button', { name: /思考中/ });
	expect(group).toHaveAccessibleName(/second trace/);
	expect(group).not.toHaveAccessibleName(/次工具|读取文件/);
	const running: StreamItem = {
		kind: 'tool',
		name: 'smart_read',
		args: 'two.ts',
		callId: 'two.ts',
	};
	rerender(renderTurn([...round.slice(0, 4), running], true));
	expect(screen.getByRole('button', { name: /正在读取.*two.ts/ })).toBe(group);
	expect(group).not.toHaveAccessibleName(/次工具|one.ts/);
	expect(document.getElementById('chat-reply-wait')).toBe(clock);
	fireEvent.click(group);
	rerender(renderTurn(round, true));
	expect(
		screen.getByRole('button', {
			name: /已思考并调用 2 次工具/,
			expanded: true,
		})
	).toBe(group);
	expect(document.getElementById('chat-reply-wait')).toBe(clock);
	rerender(renderTurn(round));
	expect(document.getElementById('chat-reply-wait')).toBeNull();
});

test('prose and new prompts separate rounds', () => {
	renderWithProviders(
		renderTurn([
			...round,
			{ kind: 'assistant', text: '已检查目录', streaming: false },
			tool('next.ts', 9000),
			...round,
		])
	);
	expect(screen.getAllByRole('button', { name: /次工具|已读取/ })).toHaveLength(
		3
	);
	expect(screen.getByText('已检查目录')).toBeInTheDocument();
});

test('live previews follow the latest line and batch item while expanded', () => {
	const start = round.slice(0, 3);
	const thinking: StreamItem = {
		kind: 'thinking',
		text: '上一行\n**检查配置**\n',
		done: false,
	};
	const { rerender } = renderWithProviders(
		renderTurn([...start, thinking], true)
	);
	const header = screen.getByRole('button', { name: /思考中.*检查配置/ });
	expect(header).not.toHaveAccessibleName(/上一行|次工具/);
	fireEvent.click(header);
	rerender(
		renderTurn([...start, { ...thinking, text: '检查配置\n读取清单' }], true)
	);
	expect(header).toHaveAccessibleName(/思考中.*读取清单/);
	const batch = {
		kind: 'tool',
		name: 'batch_execute',
		callId: 'batch',
		args: '2 calls',
	} as const;
	const read = {
		kind: 'tool',
		name: 'smart_read',
		parent: 'batch',
		args: 'Cargo.toml',
		callId: 'read',
	} as const;
	const shell = {
		kind: 'tool',
		name: 'bash',
		parent: 'batch',
		args: '{"command":"cargo check"}',
		callId: 'cmd',
	} as const;
	const checked = { ...shell, content: 'ok', ok: true };
	rerender(renderTurn([...start, batch, read, shell], true));
	expect(header).toHaveAccessibleName(/正在运行.*cargo check.*2 项并行/);
	expect(header).not.toHaveTextContent('·');
	expect(screen.queryByText(/Batch Execute|2 calls/)).toBeNull();
	rerender(renderTurn([...start, batch, read, checked], true));
	expect(header).toHaveAccessibleName(/正在读取.*Cargo.toml/);
	expect(header).not.toHaveAccessibleName(/并行|cargo check/);
	const failed = { ...read, content: 'no file', ok: false };
	rerender(renderTurn([...start, batch, failed, checked], true));
	expect(header).toHaveAccessibleName(/正在汇总批量结果/);
	const report = '[batch_execute — 2 calls · 1 ok · 1 failed · 1.0s]';
	rerender(
		renderTurn([
			...start,
			{ ...batch, content: report, ok: true },
			failed,
			checked,
		])
	);
	expect(header).toHaveAccessibleName(/已思考并调用 3 次工具.*1 个失败/);
	const batchRow = screen.getByRole('button', {
		name: /批量结果.*2 项.*1 个失败/,
	});
	expect(batchRow).toHaveAttribute('aria-expanded', 'false');
	fireEvent.click(batchRow);
	expect(batchRow.parentElement).toHaveTextContent(report);
	fireEvent.click(batchRow);
	fireEvent.click(screen.getByRole('button', { name: /Cargo.toml.*已中断/ }));
	expect(
		screen.getByRole('button', { name: /Cargo.toml.*已中断/ }).parentElement
	).toHaveTextContent('no file');
});

test('reply clock persists through parent prefill, decode, tools and the next request', () => {
	let view = applyEvents(emptyView(), [
		{ UserPrompt: '检查' },
		{ StateChanged: 'Reasoning' },
	]);
	const render = () => <ChatStream sessionKey="stages" view={view} />;
	const { rerender } = renderWithProviders(render());
	const clock = screen.getByRole('button', {
		name: /^正在处理/,
	});
	const advance = (
		events: Parameters<typeof applyEvents>[1],
		expected: string
	) => {
		view = applyEvents(view, events);
		rerender(render());
		expect(document.querySelector('#chat-reply-wait button')).toBe(clock);
		expect(clock).not.toHaveTextContent(/Prefill|Decode|预填充|正在回复正在|·/);
		expect(clock).toHaveTextContent(expected);
	};
	advance([{ ReasoningDelta: { text: '分析目录' } }], '正在回复');
	advance(
		[
			{
				ToolCallStarted: {
					name: 'smart_read',
					args_preview: 'Cargo.toml',
					call_id: 'read',
				},
			},
		],
		'正在执行工具'
	);
	advance(
		[
			{
				StateChanged: {
					AwaitingToolConfirmation: {
						tool_name: 'smart_read',
						diff_summary: '',
					},
				},
			},
		],
		'等待确认'
	);
	advance(
		[
			{
				ToolCallFinished: {
					name: 'smart_read',
					content: 'ok',
					ok: true,
					call_id: 'read',
				},
			},
			{ StateChanged: 'Reasoning' },
		],
		'正在处理'
	);
	advance([{ StateChanged: 'Compacting' }], '正在压缩上下文');
	advance([{ StateChanged: 'Reasoning' }], '正在处理');
	advance([{ TextDelta: { text: '检查完成' } }], '正在回复');
});

test('cancelling during reasoning unmounts both orbs and keeps the partial trace', () => {
	let view = applyEvents(emptyView(), [
		{ UserPrompt: '检查' },
		{ StateChanged: 'Reasoning' },
		{ ReasoningDelta: { text: '分析目录' } },
	]);
	const render = () => <ChatStream sessionKey="cancel" view={view} />;
	const { rerender } = renderWithProviders(render());
	expect(screen.getAllByRole('img')).toHaveLength(2);
	view = applyEvents(view, [
		{ StateChanged: { Failed: 'turn cancelled by user' } },
		{ SystemMessage: '已被用户中断' },
	]);
	rerender(render());
	expect(screen.queryAllByRole('img')).toHaveLength(0);
	expect(screen.getByRole('button', { name: /思考过程/ })).toHaveTextContent(
		'分析目录'
	);
	view = applyEvents(view, [
		{ UserPrompt: '继续' },
		{ StateChanged: 'Reasoning' },
	]);
	rerender(render());
	expect(screen.getAllByRole('img')).toHaveLength(1);
});

test('interleaved batch events keep their own children and counts', () => {
	const batch = (call_id: string) => ({
		name: 'batch_execute',
		call_id,
		args_preview: '2 calls',
	});
	const child = (parent: string, path: string) => ({
		name: 'smart_read',
		call_id: path,
		parent,
		args_preview: path,
	});
	const view = applyEvents(emptyView(), [
		{ UserPrompt: '读取文件' },
		{ ToolCallStarted: batch('a') },
		{ ToolCallStarted: batch('b') },
		...['a', 'b', 'a', 'b'].flatMap((parent, i) => {
			const call = child(parent, parent + i + '.ts');
			return [
				{ ToolCallQueued: call },
				{ ToolCallStarted: call },
				{ ToolCallFinished: { ...call, ok: true, content: 'ok' } },
			];
		}),
		...['b', 'a'].map((id) => ({
			ToolCallFinished: {
				...batch(id),
				ok: true,
				content: '[batch_execute — 2 calls · 2 ok · 0 failed · 0.1s]',
			},
		})),
	]);
	renderWithProviders(renderTurn(view.items));
	fireEvent.click(screen.getByRole('button', { name: /4 次工具调用/ }));
	const batches = screen.getAllByRole('button', { name: /批量结果.*2 项/ });
	expect(batches).toHaveLength(2);
	expect(batches[0].parentElement).toHaveTextContent(/a0.ts.*a2.ts/);
	expect(batches[0].parentElement).not.toHaveTextContent('b1.ts');
	expect(batches[1].parentElement).toHaveTextContent(/b1.ts.*b3.ts/);
});
