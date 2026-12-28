import { describe, expect, vi, test } from 'vitest';
import { sameComposerView } from '@/features/chat/components/composer-bar/composer-state';
import { applyEvent, applyEvents } from '@/features/chat/hooks/apply-event';
import {
	emptyView,
	pendingApprovalOf,
} from '@/features/chat/hooks/stream-view';
import type { UiEvent } from '@/types';

const delta = (text: string): UiEvent => ({
	ReasoningDelta: { text, parent: null },
});
const thinkingView = () =>
	applyEvents(emptyView(), [
		{ UserPrompt: '检查边界条件' },
		{ StateChanged: 'Reasoning' },
		delta('首先分析'),
	]);

describe('composer streaming boundary', () => {
	test('system feedback leaves the turn and its in-flight reasoning unchanged', () => {
		const before = thinkingView();
		const after = applyEvents(before, [
			{ SystemMessage: '当前上下文已足够小，无需压缩' },
		]);
		expect(after.items).toEqual(before.items);
		expect(after.items.at(-1)).toMatchObject({ kind: 'thinking', done: false });
		expect(sameComposerView(before, after)).toBe(true);
	});

	test('identical views and same-size unchanged items preserve the composer', () => {
		const view = thinkingView();
		expect(sameComposerView(view, view)).toBe(true);
		expect(sameComposerView(view, { ...view, items: [...view.items] })).toBe(
			true
		);
		expect(
			sameComposerView(view, { ...view, streaming: !view.streaming })
		).toBe(false);
	});
	test('reasoning and answer text do not invalidate the composer', () => {
		const before = thinkingView();
		const after = applyEvents(before, [
			delta('，然后验证'),
			delta('状态转换。'),
		]);
		expect(sameComposerView(before, after)).toBe(true);
		expect(before.items.at(-1)).toMatchObject({ text: '首先分析' });
		expect(after.items.at(-1)).toMatchObject({
			text: '首先分析，然后验证状态转换。',
		});
		const answer = applyEvents(after, [
			{ TextDelta: { text: '答案', parent: null } },
		]);
		expect(sameComposerView(after, answer)).toBe(false); // first answer row
		const answer2 = applyEvents(answer, [
			{ TextDelta: { text: '继续', parent: null } },
		]);
		expect(sameComposerView(answer, answer2)).toBe(true);
	});

	test('questions, queued prompts and turn completion always invalidate it', () => {
		const before = thinkingView();
		for (const event of [
			{ QueuedPrompts: { items: ['下一步'] } },
			{
				QuestionAsked: {
					request_id: 1,
					question: '选择范围',
					options: [{ label: '当前工作区' }],
				},
			},
			{ StateChanged: 'Finished' },
		] satisfies UiEvent[]) {
			expect(sameComposerView(before, applyEvents(before, [event]))).toBe(
				false
			);
		}
	});

	test('an earlier tool approval is updated while later reasoning streams', () => {
		const before = applyEvents(thinkingView(), [
			{ ToolCallStarted: { name: 'fuzzy_patch', args_preview: '修改文件' } },
			// The engine parks in this state before it asks — `pendingApprovalOf`
			// reads it as the "something is waiting" signal.
			{
				StateChanged: {
					AwaitingToolConfirmation: {
						tool_name: 'fuzzy_patch',
						diff_summary: 'patch preview',
					},
				},
			},
			delta('继续检查'),
		]);
		const requested = applyEvents(before, [
			{
				ApprovalRequested: {
					request_id: 7,
					tool_name: 'fuzzy_patch',
					diff: 'patch preview',
					fuzzy: false,
				},
			},
		]);
		expect(before.items.length).toBe(requested.items.length);
		expect(sameComposerView(before, requested)).toBe(false);
		expect(pendingApprovalOf(before)).toBeNull();
		expect(pendingApprovalOf(requested)?.requestId).toBe(7);
		const resolved = applyEvents(requested, [
			{ ToolCallFinished: { name: 'fuzzy_patch', ok: true, content: '完成' } },
		]);
		expect(sameComposerView(requested, resolved)).toBe(false);
		expect(pendingApprovalOf(resolved)).toBeNull();
	});

	test('todo/plan changes and a rewritten user row are not skipped', () => {
		const before = thinkingView();
		const todo = applyEvents(before, [
			{ ToolCallStarted: { name: 'todo', args_preview: '记录任务' } },
			{
				ToolCallFinished: {
					name: 'todo',
					ok: true,
					content: '[ ] #1 验证',
					ui_type: 'todo',
				},
			},
		]);
		expect(sameComposerView(before, todo)).toBe(false);
		const changed = {
			...todo,
			items: todo.items.map((item) =>
				item.kind === 'tool' ? { ...item, content: '[x] #1 验证' } : item
			),
		};
		expect(sameComposerView(todo, changed)).toBe(false);
		const plan = {
			...before,
			items: [
				{ kind: 'plan' as const, plan: { summary: '执行计划', steps: [] } },
			],
		};
		const revised = {
			...plan,
			items: [
				{ kind: 'plan' as const, plan: { summary: '修订计划', steps: [] } },
			],
		};
		expect(sameComposerView(plan, revised)).toBe(false);
		const user = {
			...before,
			items: before.items.map((item) =>
				item.kind === 'user' ? { ...item, text: '另一个问题' } : item
			),
		};
		expect(sameComposerView(before, user)).toBe(false);
	});
});

test('session costs are absolute across requests, model changes, compaction and history clearing', () => {
	const cost = (total: number): UiEvent => ({
		Custom: { kind: 'husk:session_cost', payload: { total, partial: false } },
	});
	const updated = applyEvents(emptyView(), [
		cost(0.125),
		{ UserPrompt: 'next' },
		{ Custom: { kind: 'usage.deployment', payload: { model: 'new' } } },
		{
			Usage: {
				prompt_tokens: 300,
				completion_tokens: 5,
				context_window: 2048,
				cached_tokens: 10,
			},
		},
		cost(0.25),
		cost(0.25),
		{ Custom: { kind: 'husk:usage_cache_write', payload: 40 } },
	]);
	expect(updated.sessionCost).toEqual({ total: 0.25, partial: false });
	expect(updated.usage).toMatchObject({
		model: 'new',
		prompt: 300,
		cacheWriteTokens: 40,
	});
	const compacted = applyEvent(updated, {
		Compacted: {
			before_tokens: 300,
			after_tokens: 20,
			removed_messages: 2,
			note: '',
			manual: true,
			context_window: 2048,
		},
	});
	expect(compacted.sessionCost).toEqual(updated.sessionCost);
	const cleared = applyEvent(compacted, {
		Custom: { kind: 'husk:history_cleared', payload: {} },
	});
	expect(cleared.sessionCost).toEqual(updated.sessionCost);
	expect(cleared.usage.prompt).toBe(0);
	const invalid = applyEvent(cleared, {
		Custom: {
			kind: 'husk:session_cost',
			payload: { total: 'bad', partial: true },
		},
	});
	expect(invalid.sessionCost).toEqual(updated.sessionCost);
});

test('compaction affects only estimated occupancy until a measured request replaces it', () => {
	const previous = applyEvents(emptyView(), [
		{
			Custom: {
				kind: 'usage.deployment',
				payload: { model: 'A', provider: 'P' },
			},
		},
		{
			Usage: {
				prompt_tokens: 900,
				completion_tokens: 12,
				cached_tokens: 700,
				context_window: 1000,
			},
		},
		{ Custom: { kind: 'husk:usage_cache_write', payload: 50 } },
		{ Custom: { kind: 'husk:context_breakdown', payload: { tools: 200 } } },
	]);
	const compacted = applyEvent(previous, {
		Compacted: {
			before_tokens: 900,
			after_tokens: 100,
			removed_messages: 3,
			note: '',
			manual: true,
			context_window: 2000,
		},
	});
	expect(compacted.compactedPrompt).toBe(100);
	expect(compacted.usage).toEqual(previous.usage);
	expect(compacted.contextBreakdown).toEqual(previous.contextBreakdown);
	const empty = applyEvent(compacted, {
		Usage: {
			prompt_tokens: 0,
			completion_tokens: 0,
			context_window: 2000,
			cached_tokens: 0,
		},
	});
	expect(empty.compactedPrompt).toBe(100);
	const stale = applyEvents(empty, [
		{ Custom: { kind: 'husk:usage_cache_write', payload: 99 } },
		{ Custom: { kind: 'husk:context_breakdown', payload: { tools: 1 } } },
	]);
	expect(stale.usage).toEqual(previous.usage);
	expect(stale.contextBreakdown).toEqual(previous.contextBreakdown);
	const next = applyEvent(empty, {
		Usage: {
			prompt_tokens: 140,
			completion_tokens: 10,
			context_window: 2000,
			cached_tokens: 0,
		},
	});
	expect(next.compactedPrompt).toBeUndefined();
	expect(next.contextBreakdown).toBeUndefined();
	expect(next.usage.prompt).toBe(140);
});

test('cache writes ride the product event after their Usage', () => {
	const usage: UiEvent = {
		Usage: {
			prompt_tokens: 1050,
			completion_tokens: 20,
			context_window: 1_000_000,
			cached_tokens: 900,
		},
	};
	const withUsage = applyEvents(emptyView(), [usage]);
	expect(withUsage.usage).toMatchObject({
		prompt: 1050,
		cachedTokens: 900,
		cacheWriteTokens: 0,
	});
	const withWrite = applyEvents(withUsage, [
		{ Custom: { kind: 'husk:usage_cache_write', payload: 50 } },
	]);
	expect(withWrite.usage.cacheWriteTokens).toBe(50);

	// A degraded/dead round can report all-zero usage; it must not wipe the
	// last real meter.
	const zero = applyEvents(withWrite, [
		{
			Usage: {
				prompt_tokens: 0,
				completion_tokens: 0,
				context_window: 1_000_000,
				cached_tokens: 0,
			},
		},
	]);
	expect(zero.usage.prompt).toBe(1050);
	expect(zero.usage.cachedTokens).toBe(900);

	// A later round without a write event must not inherit the old count.
	const next = applyEvents(withWrite, [usage]);
	expect(next.usage.cacheWriteTokens).toBe(0);
});

test('batched reasoning preserves control order and immutable snapshots', () => {
	vi.spyOn(Date, 'now').mockReturnValue(10000);
	const events: UiEvent[] = [
		{ UserPrompt: '验证事件顺序' },
		{ StateChanged: 'Reasoning' },
		delta('分析'),
		delta('问题'),
		{ TextDelta: { text: '答', parent: null } },
		delta('迟到的思考'),
		{ AssistantMessage: '答案' },
		{ QueuedPrompts: { items: ['后续问题'] } },
		{ StateChanged: 'Finished' },
	];
	const sequential = events.reduce(applyEvent, emptyView());
	expect(applyEvents(emptyView(), events)).toEqual(sequential);
	for (let split = 0; split <= events.length; split++) {
		const first = applyEvents(emptyView(), events.slice(0, split));
		const snapshot = structuredClone(first);
		const result = applyEvents(first, events.slice(split));
		expect(first).toEqual(snapshot);
		expect(result).toEqual(sequential);
	}
});

test('run/task counts advance live and re-base on the committed figure', () => {
	const base = { ...emptyView(), runTotal: 4, taskTotal: 2 };
	const usage: UiEvent = {
		Usage: {
			prompt_tokens: 10,
			completion_tokens: 2,
			context_window: 1000,
			cached_tokens: 0,
		},
	};
	const live = applyEvents(base, [
		{ ToolCallStarted: { name: 'read', args_preview: '{}', parent: null } },
		{
			ToolCallFinished: { name: 'read', ok: true, content: 'x', parent: null },
		},
		// Delegate children run in their own history.
		{
			ToolCallFinished: {
				name: 'grep',
				ok: true,
				content: 'y',
				parent: 'delegate',
				child_id: 1,
			},
		},
		usage,
	] as UiEvent[]);
	expect(live.taskTotal).toBe(3);
	expect(live.runTotal).toBe(5);

	// `/clear` or retry shrinks the persisted history — the header must
	// follow it down instead of keeping a stale maximum. `turns` rides along so
	// the card's 用户轮次 moves at every commit, not only on reopen.
	const committed = applyEvents(live, [
		{
			Custom: {
				kind: 'husk:session_counts',
				payload: { runs: 1, tasks: 0, turns: 2 },
			},
		},
	]);
	expect(committed.runTotal).toBe(1);
	expect(committed.taskTotal).toBe(0);
	expect(committed.turnTotal).toBe(2);

	// A payload without `turns` leaves the figure alone.
	const withoutTurns = applyEvents(live, [
		{ Custom: { kind: 'husk:session_counts', payload: { runs: 1, tasks: 0 } } },
	]);
	expect(withoutTurns.runTotal).toBe(1);
	expect(withoutTurns.turnTotal).toBe(live.turnTotal);

	// Snapshots without counts stay unknown (the header falls back to rows).
	const legacy = applyEvents(emptyView(), [usage]);
	expect(legacy.runTotal).toBeUndefined();
});

test('the live run tick is an upper bound; the commit snaps it to real rows', () => {
	// A quiet round whose `final_text` came back empty loops instead of pushing
	// an assistant row, but its `Usage` still lands. There is no per-round
	// "a row was written" event, so the live figure over-counts by those rounds
	// and the commit's authoritative `husk:session_counts` corrects it.
	const usage: UiEvent = {
		Usage: {
			prompt_tokens: 10,
			completion_tokens: 0,
			context_window: 1000,
			cached_tokens: 0,
		},
	};
	const view = applyEvents({ ...emptyView(), runTotal: 10, taskTotal: 0 }, [
		usage,
		usage,
	] as UiEvent[]);
	expect(view.runTotal).toBe(12);
	// Two rounds, one row.
	const committed = applyEvents(view, [
		{
			Custom: { kind: 'husk:session_counts', payload: { runs: 11, tasks: 0 } },
		},
	]);
	expect(committed.runTotal).toBe(11);
});

test('a steer is its own event, and retry rewinds past it', () => {
	const live = applyEvents(emptyView(), [
		{ UserPrompt: '检查边界条件' },
		{ StateChanged: 'Reasoning' },
		{ UserSteer: '先别改 config' },
	]);
	const users = live.items.filter((it) => it.kind === 'user');
	expect(users).toMatchObject([
		{ text: '检查边界条件' },
		{ text: '先别改 config', steer: true },
	]);
	expect(users[0]).not.toHaveProperty('steer', true);

	// After the turn settles, the next prompt opens a new turn.
	const next = applyEvents(live, [
		{ StateChanged: 'Finished' },
		{ UserPrompt: '下一步' },
	]);
	expect(next.items.at(-1)).not.toHaveProperty('steer', true);

	// Retry drops the whole turn — steer included — back to its opening prompt.
	const retried = applyEvents(live, ['TurnRetry']);
	expect(retried.items.filter((it) => it.kind === 'user')).toEqual([]);
});

test('a steer joins the running turn without restarting its clock or draft', () => {
	const before = applyEvents(emptyView(), [
		{ UserPrompt: '检查边界条件' },
		{ StateChanged: 'Reasoning' },
		{ TextDelta: { text: '正在看', parent: null } },
	]);
	const after = applyEvents(before, [{ UserSteer: '先别改 config' }]);
	expect(after.turnStartedAt).toBe(before.turnStartedAt);
	expect(after.turnOpen).toBe(true);
	expect(after.rate).toEqual(before.rate);
});

describe("pending steers retire on the host's echo", () => {
	const waiting = (pending: string[]) => ({
		...emptyView(),
		pendingSteers: pending,
	});

	test('a UserSteer retires one matching row, duplicates one at a time', () => {
		const before = waiting(['先别改 config', '先别改 config', '看下日志']);
		const after = applyEvent(before, { UserSteer: '先别改 config' });
		expect(after.pendingSteers).toEqual(['先别改 config', '看下日志']);
		// The echo is trimmed like the row is — a second one retires the duplicate.
		const again = applyEvent(after, { UserSteer: ' 先别改 config ' });
		expect(again.pendingSteers).toEqual(['看下日志']);
	});

	test('a steer too late to inject retires on the prompt it became', () => {
		const before = waiting(['看下日志']);
		const after = applyEvent(before, { UserPrompt: '看下日志' });
		expect(after.pendingSteers).toEqual([]);
		expect(after.items.at(-1)).toMatchObject({
			kind: 'user',
			text: '看下日志',
		});
	});

	test('an echo matching no row leaves the pending list untouched', () => {
		const before = waiting(['看下日志']);
		const after = applyEvent(before, { UserPrompt: '另一个提问' });
		expect(after.pendingSteers).toBe(before.pendingSteers);
	});
});

test('a prompt is a prompt even while a turn is open', () => {
	// Nothing about the open turn makes a `UserPrompt` a steer: the kernel says
	// so with `UserSteer`, so a queued prompt echoed mid-run still opens its turn.
	const live = applyEvents(emptyView(), [
		{ UserPrompt: '第一个' },
		{ StateChanged: 'Reasoning' },
		{ UserPrompt: '排队的第二个' },
	]);
	const users = live.items.filter((it) => it.kind === 'user');
	expect(users).toHaveLength(2);
	expect(users[1]).not.toHaveProperty('steer', true);
});

test('a card the turn left behind never becomes the click target', () => {
	// Approval requested, then the turn settles with no `ToolCallFinished` —
	// what a cancel between the request and the verdict does. The engine
	// discards a verdict for a request it is not waiting on, so the strip must
	// not offer the abandoned card as the next click target.
	const asked = applyEvents(emptyView(), [
		{ UserPrompt: '改文件' },
		{ ToolCallStarted: { name: 'fuzzy_patch', args_preview: 'a.ts' } },
		{
			StateChanged: {
				AwaitingToolConfirmation: {
					tool_name: 'fuzzy_patch',
					diff_summary: 'preview',
				},
			},
		},
		{
			ApprovalRequested: {
				request_id: 3,
				tool_name: 'fuzzy_patch',
				diff: 'preview',
				fuzzy: false,
			},
		},
	]);
	expect(pendingApprovalOf(asked)?.requestId).toBe(3);

	const settled = applyEvents(asked, [{ StateChanged: 'Finished' }]);
	expect(pendingApprovalOf(settled)).toBeNull();
	// Closed for good, not merely hidden behind the state gate.
	expect(
		settled.items.find((it) => it.kind === 'tool' && it.approval)
	).toMatchObject({
		approval: { resolved: true, approved: false },
	});
});

test('a verdict is only asked for while the engine is actually waiting', () => {
	// Same buffer, moved on to `ExecutingTool`: the click already landed and
	// the strip must not offer a second one.
	const executing = applyEvents(emptyView(), [
		{ UserPrompt: '改文件' },
		{ ToolCallStarted: { name: 'fuzzy_patch', args_preview: 'a.ts' } },
		{
			StateChanged: {
				AwaitingToolConfirmation: {
					tool_name: 'fuzzy_patch',
					diff_summary: 'preview',
				},
			},
		},
		{
			ApprovalRequested: {
				request_id: 4,
				tool_name: 'fuzzy_patch',
				diff: 'preview',
				fuzzy: false,
			},
		},
		{ StateChanged: { ExecutingTool: { tool_name: 'fuzzy_patch' } } },
	]);
	expect(pendingApprovalOf(executing)).toBeNull();
});

test('a tool result cannot land on a sibling call that is still running', () => {
	// Two calls open at once: a result is matched by name as well as position,
	// so it closes its own row and leaves the sibling open.
	const view = applyEvents(emptyView(), [
		{ ToolCallStarted: { name: 'smart_read', args_preview: 'a.ts' } },
		{ ToolCallStarted: { name: 'grep', args_preview: 'TODO' } },
		{ ToolCallFinished: { name: 'smart_read', ok: true, content: 'a' } },
	]);
	const tools = view.items.filter((it) => it.kind === 'tool');
	expect(tools[0]).toMatchObject({ name: 'smart_read', content: 'a' });
	expect(tools[1]).toMatchObject({ name: 'grep' });
	expect(tools[1]).not.toHaveProperty('content');
});

test('a cancelled batch leaves no child card spinning', () => {
	// Cancel drops the batch's dispatch: the engine settles the batch card,
	// but its children never get a `ToolCallFinished` of their own. A settled
	// turn has nothing in flight, so they close as interrupted.
	const view = applyEvents(emptyView(), [
		{ UserPrompt: '读几个文件' },
		{ StateChanged: 'Reasoning' },
		{ ToolCallStarted: { name: 'batch_execute', args_preview: '' } },
		{
			ToolCallStarted: {
				name: 'smart_read',
				args_preview: 'a.ts',
				parent: 'batch_execute',
			},
		},
		{
			ToolCallStarted: {
				name: 'smart_grep',
				args_preview: 'TODO',
				parent: 'batch_execute',
			},
		},
		{
			ToolCallFinished: {
				name: 'smart_read',
				ok: true,
				content: 'a',
				parent: 'batch_execute',
			},
		},
		{
			ToolCallFinished: {
				name: 'batch_execute',
				ok: false,
				content: '已被用户中断',
			},
		},
	]);
	const open = view.items.filter(
		(it) => it.kind === 'tool' && it.content === undefined
	);
	expect(open.map((it) => it.kind === 'tool' && it.name)).toEqual([
		'smart_grep',
	]);

	const settled = applyEvents(view, [
		{ StateChanged: { Failed: 'turn cancelled by user' } },
	]);
	const tools = settled.items.filter((it) => it.kind === 'tool');
	expect(
		tools.every((it) => it.kind === 'tool' && it.content !== undefined)
	).toBe(true);
	// The child that did finish keeps its own result.
	expect(
		tools.find((it) => it.kind === 'tool' && it.name === 'smart_read')
	).toMatchObject({
		ok: true,
		content: 'a',
	});
	expect(
		tools.find((it) => it.kind === 'tool' && it.name === 'smart_grep')
	).toMatchObject({ ok: false });
});

test('a delegate child outlives its parent turn until its own finish', () => {
	// A parallel `delegate` returns once one child parks, and its siblings keep
	// running detached. The kernel closes each child card itself, so a settled
	// turn must leave the card and its own nested rows open.
	const view = applyEvents(emptyView(), [
		{ UserPrompt: '并行检查' },
		{ StateChanged: 'Reasoning' },
		{ ToolCallStarted: { name: 'delegate', args_preview: '2 tasks' } },
		{
			ToolCallStarted: {
				name: 'subagent #2',
				args_preview: 'x',
				parent: 'delegate',
				child_id: 6,
			},
		},
		{
			ToolCallStarted: {
				name: 'list_dir',
				args_preview: '.',
				parent: 'subagent #2',
				child_id: 6,
			},
		},
		{ ToolCallStarted: { name: 'bash', args_preview: 'ls' } },
	]);

	const settled = applyEvents(view, [{ StateChanged: 'Finished' }]);
	const tool = (v: typeof settled, name: string) =>
		v.items.filter((it) => it.kind === 'tool').find((it) => it.name === name);
	expect(tool(settled, 'bash')).toMatchObject({ ok: false, content: '已中断' });
	expect(tool(settled, 'subagent #2')).toMatchObject({ childId: 6 });
	expect(tool(settled, 'subagent #2')?.content).toBeUndefined();
	expect(tool(settled, 'list_dir')?.content).toBeUndefined();

	const finished = applyEvents(settled, [
		{
			ToolCallFinished: {
				name: 'subagent #2',
				ok: true,
				content: 'done',
				parent: 'delegate',
				child_id: 6,
			},
		},
	]);
	expect(tool(finished, 'subagent #2')).toMatchObject({
		ok: true,
		content: 'done',
	});
});

test('a mid-turn compaction does not split the answer into two bubbles', () => {
	// The completion row must not interrupt the streaming answer.
	const view = applyEvents(emptyView(), [
		{ UserPrompt: '解释一下' },
		{ StateChanged: 'Reasoning' },
		{ TextDelta: { text: '前半段', parent: null } },
		{ CompactionStarted: { manual: false } },
		{
			Compacted: {
				before_tokens: 900,
				after_tokens: 100,
				removed_messages: 3,
				note: 'n',
				manual: false,
				context_window: 1000,
			},
		},
		{ TextDelta: { text: '，后半段。', parent: null } },
	]);
	const answers = view.items.filter((it) => it.kind === 'assistant');
	expect(answers).toHaveLength(1);
	expect(answers[0]).toMatchObject({
		text: '前半段，后半段。',
		streaming: true,
	});
	expect(view.usage.prompt).toBe(0);
	expect(view.compactedPrompt).toBe(100);
	expect(view.items.at(-1)).toMatchObject({
		kind: 'compaction',
		stats: { before: 900, after: 100, removed: 3, remaining: 900 },
	});
	expect(view.items.at(-1)).not.toHaveProperty('note');
	expect(view.items.map((it) => it.kind)).toEqual([
		'user',
		'assistant',
		'compaction',
	]);
});

test('each bg-jobs snapshot replaces the list rather than merging into it', () => {
	const job = (id: string) => ({
		id,
		command: `job ${id}`,
		state: { kind: 'running' },
		started_at_ms: 1,
		elapsed_ms: 0,
		notify: true,
		has_own_sink: false,
	});
	const snapshot = (...ids: string[]): UiEvent => ({
		Custom: { kind: 'husk:bg_jobs', payload: { jobs: ids.map(job) } },
	});
	const two = applyEvents(emptyView(), [snapshot('bg-1', 'bg-2')]);
	expect(two.bgJobs.map((j) => j.id)).toEqual(['bg-1', 'bg-2']);
	expect(two.bgJobsAt).toBeGreaterThan(0);
	// bg-1 was removed: it is simply absent from the next snapshot.
	const one = applyEvents(two, [snapshot('bg-2')]);
	expect(one.bgJobs.map((j) => j.id)).toEqual(['bg-2']);
	// A malformed payload leaves the list alone.
	const same = applyEvents(one, [
		{ Custom: { kind: 'husk:bg_jobs', payload: null } },
	]);
	expect(same.bgJobs).toBe(one.bgJobs);
});

test('a turn the host woke on its own opens without a user bubble', () => {
	// A background job finished while the session was idle: the host runs a
	// notice turn. No UserPrompt is echoed — the state transition is the only
	// opening signal, and the turn must still read as open (clock, artifacts,
	// inline notices) until it settles.
	const before = emptyView();
	const awake = applyEvent(before, { StateChanged: 'Reasoning' });
	expect(awake.turnOpen).toBe(true);
	expect(awake.streaming).toBe(true);
	expect(awake.turnStartedAt).toBeGreaterThan(0);
	expect(awake.items.filter((it) => it.kind === 'user')).toHaveLength(0);

	const answered = applyEvents(awake, [
		{ TextDelta: { text: '后台任务已结束', parent: null } },
		{ StateChanged: 'Finished' },
	]);
	expect(answered.turnOpen).toBe(false);
	expect(answered.turnStartedAt).toBeUndefined();
	expect(answered.items.filter((it) => it.kind === 'assistant')).toHaveLength(
		1
	);
});

test('a manual compaction between turns is not a wake-up turn', () => {
	const v = applyEvents(emptyView(), [
		{ StateChanged: 'Compacting' },
		{ CompactionStarted: { manual: true } },
	]);
	expect(v.streaming).toBe(true);
	expect(v.turnOpen).toBe(false);
	expect(v.items).toHaveLength(0);
	const stopped = applyEvent(v, { StateChanged: 'Idle' });
	expect(stopped.items).toHaveLength(0);
	expect(stopped.streaming).toBe(false);
});

describe('delegated child streams route by child_id', () => {
	// Two delegate calls in one turn both label their card "subagent" — only the
	// id tells them apart.
	const card = (childId: number): UiEvent => ({
		ToolCallStarted: {
			name: 'subagent',
			args_preview: '探索仓库',
			parent: 'delegate',
			child_id: childId,
		},
	});
	const twoCards = () =>
		applyEvents(emptyView(), [{ UserPrompt: '并行审查' }, card(1), card(2)]);
	const cardsOf = (v: ReturnType<typeof emptyView>) =>
		v.items.flatMap((it) => (it.kind === 'tool' ? [it] : []));

	test('text and tool runs land on the card their child_id names', () => {
		const v = applyEvents(twoCards(), [
			{ TextDelta: { text: '子一', parent: 'subagent', child_id: 1 } },
			{ TextDelta: { text: '子二', parent: 'subagent', child_id: 2 } },
			{
				ToolCallStarted: {
					name: 'smart_read',
					args_preview: 'a.rs',
					parent: 'subagent',
					child_id: 2,
				},
			},
		]);
		const [first, second] = cardsOf(v);
		expect(first).toMatchObject({ childId: 1, live: '子一' });
		expect(first?.segments).toEqual([{ kind: 'text', text: '子一' }]);
		expect(second).toMatchObject({ childId: 2, live: '子二' });
		// The nested run's index is that card's OWN tool count.
		expect(second?.segments).toEqual([
			{ kind: 'text', text: '子二' },
			{ kind: 'tool', index: 0 },
		]);
	});

	test("a child's own write does not touch the changes panel or the parent's thinking", () => {
		const before = applyEvents(emptyView(), [
			{ UserPrompt: '改文件' },
			card(1),
			{ ReasoningDelta: { text: '思考中', parent: null } },
			{
				ToolCallStarted: {
					name: 'fuzzy_patch',
					args_preview: 'a.rs',
					parent: 'subagent',
					child_id: 1,
				},
			},
		]);
		const after = applyEvents(before, [
			{
				ToolCallFinished: {
					name: 'fuzzy_patch',
					ok: true,
					content: 'patched a.rs (line 1)\n\n@@ -1 +1 @@\n-x\n+y',
					parent: 'subagent',
					child_id: 1,
				},
			},
		]);
		expect(after.changes).toBe(before.changes);
		expect(after.changes).toHaveLength(0);
		expect(after.items.find((it) => it.kind === 'thinking')).toMatchObject({
			done: false,
		});
		expect(
			after.items.find((it) => it.kind === 'tool' && it.name === 'fuzzy_patch')
		).toMatchObject({
			ok: true,
		});
	});

	test("the child's reasoning stays on its card, apart from the answer prose", () => {
		const v = applyEvents(twoCards(), [
			{ ReasoningDelta: { text: '先定位', parent: 'subagent', child_id: 1 } },
			{ TextDelta: { text: '找到了', parent: 'subagent', child_id: 1 } },
		]);
		// Two runs of one body, in the order they arrived: the card draws the
		// thinking where it happened, not as one block above everything.
		expect(cardsOf(v)[0]).toMatchObject({
			live: '找到了',
			segments: [
				{ kind: 'thinking', text: '先定位' },
				{ kind: 'text', text: '找到了' },
			],
		});
		expect(cardsOf(v)[1]?.segments).toBeUndefined();
		expect(cardsOf(v)[1]?.live).toBeUndefined();
	});

	test('waiting and resumed notes land on the card and clear the park', () => {
		const waiting = applyEvents(twoCards(), [
			{
				Custom: {
					kind: 'subagent:waiting',
					payload: { child_id: 2, label: 'subagent', question: '用哪个分支？' },
				},
			},
		]);
		expect(cardsOf(waiting)[1]).toMatchObject({ waiting: '用哪个分支？' });
		expect(cardsOf(waiting)[0]?.waiting).toBeUndefined();
		const resumed = applyEvents(waiting, [
			{
				Custom: {
					kind: 'subagent:resumed',
					payload: { child_id: 2, label: 'subagent', answer: 'main' },
				},
			},
		]);
		const card2 = cardsOf(resumed)[1];
		expect(card2?.waiting).toBeUndefined();
		expect(card2?.segments).toContainEqual({
			kind: 'text',
			text: '> 主代理回复：main',
			muted: true,
		});
		const notice = applyEvents(resumed, [
			{
				Custom: {
					kind: 'subagent:notice',
					payload: { child_id: 2, label: 'subagent', text: '已读取 3 个文件' },
				},
			},
		]);
		expect(cardsOf(notice)[1]?.segments).toContainEqual({
			kind: 'text',
			text: '已读取 3 个文件',
			muted: true,
		});
	});

	test("a live cancel settles the child card and the parent's marker", () => {
		// What a cancel between dispatch and result emits: the child's own card
		// closes as 已中断, and the parent's `delegate` result carries the kernel's
		// marker — both must fold like any other finished call.
		const v = applyEvents(emptyView(), [
			{ UserPrompt: '委派' },
			{ ToolCallStarted: { name: 'delegate', args_preview: '1 task' } },
			{
				ToolCallStarted: {
					name: 'subagent',
					args_preview: '探索仓库',
					parent: 'delegate',
					child_id: 5,
				},
			},
			{
				ToolCallFinished: {
					name: 'subagent',
					ok: false,
					content: '已中断',
					parent: 'delegate',
					child_id: 5,
				},
			},
			{
				ToolCallFinished: {
					name: 'delegate',
					ok: false,
					content: '[subagent cancelled — child_id 5]',
				},
			},
		]);
		const tools = cardsOf(v);
		expect(tools[0]).toMatchObject({
			name: 'delegate',
			ok: false,
			content: '[subagent cancelled — child_id 5]',
		});
		expect(tools[1]).toMatchObject({
			name: 'subagent',
			childId: 5,
			ok: false,
			content: '已中断',
		});
	});
});

describe('expired cards', () => {
	test('a timed-out question clears its card and leaves a notice', () => {
		const asked = applyEvents(emptyView(), [
			{ UserPrompt: '发布' },
			{
				QuestionAsked: {
					request_id: 9,
					question: '用哪个分支？',
					options: [{ label: 'main' }],
				},
			},
		]);
		const expired = applyEvent(asked, { QuestionTimedOut: { request_id: 9 } });
		expect(expired.pendingQuestion).toBeUndefined();
		// The turn carries on without a reply, so the stream has to say why.
		expect(expired.items.at(-1)).toMatchObject({
			kind: 'system',
			text: '提问已超时，代理将自行决定后续',
		});
	});

	test('a timeout naming another request leaves the live question untouched', () => {
		const asked = applyEvents(emptyView(), [
			{
				QuestionAsked: { request_id: 9, question: '用哪个分支？', options: [] },
			},
		]);
		// Not even a notice: a stale id must not speak for the card still open.
		expect(applyEvent(asked, { QuestionTimedOut: { request_id: 4 } })).toBe(
			asked
		);
		expect(asked.pendingQuestion?.requestId).toBe(9);
	});

	test('a timed-out approval is marked apart from a refusal and keeps the mark', () => {
		const asked = applyEvents(emptyView(), [
			{ UserPrompt: '改文件' },
			{ ToolCallStarted: { name: 'fuzzy_patch', args_preview: 'a.ts' } },
			{
				StateChanged: {
					AwaitingToolConfirmation: {
						tool_name: 'fuzzy_patch',
						diff_summary: 'preview',
					},
				},
			},
			{
				ApprovalRequested: {
					request_id: 11,
					tool_name: 'fuzzy_patch',
					diff: 'preview',
					fuzzy: false,
				},
			},
		]);
		expect(pendingApprovalOf(asked)?.requestId).toBe(11);

		const expired = applyEvent(asked, { ApprovalTimedOut: { request_id: 11 } });
		expect(pendingApprovalOf(expired)).toBeNull();
		expect(
			expired.items.find((it) => it.kind === 'tool' && it.approval)
		).toMatchObject({
			approval: { resolved: true, approved: false, timedOut: true },
		});

		// The kernel follows the timeout with the call's own failed result; the
		// mark has to survive it or the card falls back to reading as 已中断.
		const finished = applyEvent(expired, {
			ToolCallFinished: {
				name: 'fuzzy_patch',
				ok: false,
				content: '审批超时，已自动拒绝',
			},
		});
		expect(
			finished.items.find(
				(it) => it.kind === 'tool' && it.name === 'fuzzy_patch'
			)
		).toMatchObject({
			ok: false,
			approval: { resolved: true, approved: false, timedOut: true },
		});
	});

	test('a timed-out approval with no tool row of its own is marked too', () => {
		const asked = applyEvents(emptyView(), [
			{ UserPrompt: '关联目录' },
			{
				ApprovalRequested: {
					request_id: 12,
					tool_name: 'associate_directory',
					diff: '',
					fuzzy: false,
				},
			},
		]);
		const expired = applyEvent(asked, { ApprovalTimedOut: { request_id: 12 } });
		expect(pendingApprovalOf(expired)).toBeNull();
		expect(expired.items.find((it) => it.kind === 'approval')).toMatchObject({
			resolved: true,
			approved: false,
			timedOut: true,
		});
	});
});

describe("a child's approval card", () => {
	/// The parent and a child can both be running `bash`; the verdict names only
	/// the one that asked, so the card must land on that child's row.
	test("lands on the child's own row, not the parent's same-named call", () => {
		const view = applyEvents(emptyView(), [
			{ UserPrompt: '派活' },
			{ ToolCallStarted: { name: 'bash', args_preview: 'cargo build' } },
			{
				ToolCallStarted: {
					name: 'subagent #1',
					parent: 'delegate',
					args_preview: '改一下',
					child_id: 4,
				},
			},
			{
				ToolCallStarted: {
					name: 'bash',
					parent: 'subagent #1',
					args_preview: 'rm -rf build',
					child_id: 4,
				},
			},
			{
				ApprovalRequested: {
					request_id: 21,
					tool_name: 'bash',
					diff: 'rm -rf build',
					fuzzy: false,
					child_id: 4,
				},
			},
		]);
		const tools = view.items.filter((it) => it.kind === 'tool');
		// The parent's own bash row is untouched…
		expect(
			tools.find((it) => it.name === 'bash' && it.childId === undefined)
				?.approval
		).toBeUndefined();
		// …and the child's carries the card, so the composer strip answers the
		// request the child is parked on.
		expect(
			tools.find((it) => it.name === 'bash' && it.childId === 4)?.approval
		).toMatchObject({
			requestId: 21,
			resolved: false,
		});
		expect(pendingApprovalOf(view)?.requestId).toBe(21);
	});
});

test('child decisions survive parent completion and settle independently', () => {
	const view = applyEvents(emptyView(), [
		{ StateChanged: { ExecutingTool: { tool_name: 'delegate' } } },
		{
			ToolCallStarted: {
				name: 'worker',
				args_preview: '',
				parent: 'delegate',
				child_id: 1,
			},
		},
		{
			ToolCallStarted: {
				name: 'bash',
				args_preview: '',
				parent: 'worker',
				child_id: 1,
			},
		},
		{
			ApprovalRequested: {
				request_id: 71,
				tool_name: 'bash',
				diff: '',
				fuzzy: false,
				child_id: 1,
			},
		},
		{
			ApprovalRequested: {
				request_id: 72,
				tool_name: 'bash',
				diff: '',
				fuzzy: false,
				child_id: 2,
			},
		},
	]);
	expect(pendingApprovalOf(view)).toMatchObject({ requestId: 72, childId: 2 });
	const done = applyEvent(view, { StateChanged: 'Finished' });
	expect(pendingApprovalOf(done, new Set([72]))).toMatchObject({
		requestId: 71,
		childId: 1,
	});
	const closed = applyEvent(done, {
		ToolCallFinished: {
			name: 'worker',
			parent: 'delegate',
			child_id: 1,
			ok: false,
			content: 'cancelled',
		},
	});
	expect(
		closed.items.find((it) => it.kind === 'tool' && it.name === 'bash')
	).toMatchObject({
		content: '已中断',
		ok: false,
		approval: { resolved: true },
	});
	expect(pendingApprovalOf(closed)).toMatchObject({
		requestId: 72,
		childId: 2,
	});
	expect(pendingApprovalOf(closed, new Set([72]))).toBeNull();
});

test('replayed approval is unique and late events cannot reopen an interrupted child', () => {
	const approval = {
		ApprovalRequested: {
			child_id: 9,
			request_id: 99,
			tool_name: 'bash',
			fuzzy: false,
			diff: 'test',
		},
	};
	const view = applyEvents(emptyView(), [
		{
			ToolCallStarted: {
				name: 'worker',
				child_id: 9,
				parent: 'delegate',
				args_preview: '',
			},
		},
		approval,
		approval,
	]);
	expect(view.items.filter((it) => it.kind === 'approval')).toHaveLength(1);
	expect(pendingApprovalOf(view)?.requestId).toBe(99);
	const stopped = applyEvents(view, [
		{
			ToolCallFinished: {
				name: 'worker',
				child_id: 9,
				parent: 'delegate',
				ok: false,
				content: '已中断',
			},
		},
		approval,
	]);
	expect(pendingApprovalOf(stopped)).toBeNull();
});

test.each(['Idle', { Failed: 'turn cancelled by user' }] as const)(
	'settling %j freezes partial text and late reasoning without losing either',
	(state) => {
		const before = applyEvents(thinkingView(), [
			{ TextDelta: { text: '部分回答', parent: null } },
			delta('补充分析'),
		]);
		const stopped = applyEvent(before, { StateChanged: state });
		expect(stopped.streaming).toBe(false);
		expect(stopped.items.at(-2)).toMatchObject({
			kind: 'thinking',
			done: true,
			ts: expect.any(Number),
		});
		expect(stopped.items.at(-1)).toMatchObject({
			kind: 'assistant',
			text: '部分回答',
			streaming: false,
			ts: expect.any(Number),
		});
		expect(before.items.at(-1)).toMatchObject({ streaming: true });
		const again = applyEvent(stopped, { StateChanged: 'Idle' });
		expect(again.items.at(-2)).toBe(stopped.items.at(-2));
		expect(again.items.at(-1)).toBe(stopped.items.at(-1));
	}
);

test('Finished stops the thinking orb while the final response can still replace the draft', () => {
	const finished = applyEvents(thinkingView(), [
		{ TextDelta: { text: '初稿', parent: null } },
		delta('补充分析'),
		{ StateChanged: 'Finished' },
	]);
	expect(finished.items.at(-2)).toMatchObject({ kind: 'thinking', done: true });
	const final = applyEvent(finished, { AssistantMessage: '最终回答' });
	expect(final.items.filter((row) => row.kind === 'assistant')).toEqual([
		expect.objectContaining({ text: '最终回答', streaming: false }),
	]);
});

test('parallel approvals follow the invocation id even when another read started last', () => {
	const read = (id: string) => ({
		name: 'smart_read',
		call_id: id,
		args_preview: id + '.ts',
		parent: 'batch1',
	});
	const v = applyEvents(emptyView(), [
		{ ToolCallStarted: read('a') },
		{ ToolCallStarted: read('b') },
		{
			ApprovalRequested: {
				request_id: 300,
				tool_name: 'smart_read',
				call_id: 'a',
				diff: 'read a.ts',
				fuzzy: false,
			},
		},
		{ ToolCallFinished: { ...read('b'), ok: true, content: 'b' } },
	]);
	expect(pendingApprovalOf(v)).toMatchObject({ requestId: 300, args: 'a.ts' });
	expect(
		pendingApprovalOf(
			applyEvent(v, {
				ToolCallFinished: { ...read('a'), ok: true, content: 'a' },
			})
		)
	).toBeNull();
});

test('repeated start events leave one completed batch child', () => {
	const call = { name: 'smart_read', call_id: 'a', parent: 'batch-1' };
	const start = { ToolCallStarted: { ...call, args_preview: 'a.ts' } };
	const view = applyEvents(emptyView(), [
		start,
		start,
		{ ToolCallFinished: { ...call, content: 'ok', ok: true } },
	]);
	expect(view.items).toMatchObject([
		{ kind: 'tool', callId: 'a', content: 'ok' },
	]);
});
