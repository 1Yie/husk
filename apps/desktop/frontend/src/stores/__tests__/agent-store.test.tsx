import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest';
import {
	activeViewNow,
	restoreInteractions,
	initAgentStore,
	refreshAgentChips,
	useAgentChips,
	useActiveView,
	useActiveViewSelector,
	useAgentStore,
	useHasMoreHistory,
	viewNow,
} from '../agent-store';
import {
	emptyView,
	pendingApprovalOf as currentRequest,
	type BgJob,
	type StreamItem,
} from '@/features/chat/hooks/stream-view';
import { applyEvent } from '@/features/chat/hooks/apply-event';
import { hasRunningChildren } from '@/features/chat/hooks/running-children';
import {
	deferred,
	emitAgentEvent,
	emitTauriEvent,
	listenerCount,
	mockCommand,
	modelInfo,
	tauri,
} from '@/test/tauri';
import {
	clearAll,
	notificationsNow,
	useNotificationVisibility,
} from '@/lib/notifications';
import { toast } from '@/lib/toast';
import { streams } from '../session-stream';
import { CONFIG_CHANGED_EVENT, type ModelInfo } from '@/lib/agent-ipc/sessions';
import type { UiEvent } from '@/types';

let dispose: (() => void) | undefined;
beforeEach(() => {
	useAgentStore.setState(useAgentStore.getInitialState(), true);
	useAgentStore.setState({ workspaceRoot: '/project', activeId: 1 });
	clearAll();
});
afterEach(() => {
	dispose?.();
	dispose = undefined;
});
function emit(event: UiEvent, session = 1, root = '/project') {
	emitAgentEvent({ root, session, event });
}
async function flush() {
	await act(async () => {
		await vi.advanceTimersByTimeAsync(16);
	});
}
function start() {
	vi.useFakeTimers();
	dispose = initAgentStore();
}

describe('kernel event to active view', () => {
	test('only a successful switch in the foreground refreshes the model picker', async () => {
		start();
		const refresh = vi.fn();
		const toastError = vi.spyOn(toast, 'error').mockReturnValue('err');
		window.addEventListener(CONFIG_CHANGED_EVENT, refresh);
		try {
			const event = {
				Custom: {
					kind: 'husk:model_changed',
					payload: { provider: 'test', model: 'b' },
				},
			};
			emit(event, 2);
			emit(event, 1, '/other');
			expect(refresh).not.toHaveBeenCalled();
			emit({
				Custom: {
					kind: 'husk:model_changed',
					payload: { provider: 'test', model: 'a', error: 'provider offline' },
				},
			});
			expect(refresh).not.toHaveBeenCalled();
			expect(toastError).toHaveBeenCalledWith('切换模型失败：provider offline');
			emit(event);
			expect(refresh).toHaveBeenCalledTimes(1);
			// A snapshot race must not drop a confirmed model/orch change either.
			streams.snapshot('/project:1', {
				instance: 1,
				sequence: 5,
				running: false,
				conflict: false,
			});
			emitAgentEvent({
				root: '/project',
				session: 1,
				instance: 1,
				session_seq: 5,
				event,
			});
			expect(refresh).toHaveBeenCalledTimes(2);
			await flush();
		} finally {
			toastError.mockRestore();
			window.removeEventListener(CONFIG_CHANGED_EVENT, refresh);
		}
	});
	test('installs once and commits an ordered burst once per frame', async () => {
		start();
		expect(initAgentStore()).toBe(dispose);
		expect(listenerCount()).toBe(1);
		emit({ UserPrompt: '检查问题' });
		emit({ StateChanged: 'Reasoning' });
		emit({ ReasoningDelta: { text: '分析', parent: null } });
		emit({ ReasoningDelta: { text: '边界', parent: null } });
		expect(activeViewNow().items).toHaveLength(0);
		await flush();
		expect(activeViewNow().items).toMatchObject([
			{ kind: 'user', text: '检查问题' },
			{ kind: 'thinking', text: '分析边界', done: false },
		]);
		expect(useAgentStore.getState().runningKeys.has('/project:1')).toBe(true);
		const running = useAgentStore.getState().runningKeys;
		emit({ ReasoningDelta: { text: '。', parent: null } });
		await flush();
		expect(useAgentStore.getState().runningKeys).toBe(running);
		emit({ TextDelta: { text: '答', parent: null } });
		emit({ AssistantMessage: '答案' });
		emit({ StateChanged: 'Finished' });
		await flush();
		expect(activeViewNow().items.at(-1)).toMatchObject({
			kind: 'assistant',
			text: '答案',
			streaming: false,
		});
		expect(useAgentStore.getState().runningKeys.size).toBe(0);
		expect(activeViewNow().streaming).toBe(false);
	});

	test('same session ids in different workspaces cannot share a buffer', async () => {
		start();
		emit({ UserPrompt: '当前' });
		emit({ UserPrompt: '后台' }, 1, '/parked');
		await flush();
		expect(activeViewNow().items[0]).toMatchObject({ text: '当前' });
		act(() => useAgentStore.getState().setWorkspaceRoot('/parked'));
		expect(activeViewNow().items[0]).toMatchObject({ text: '后台' });
		expect(useAgentStore.getState().activeId).toBe(1);
	});

	test('only what the user cannot see becomes a notification', async () => {
		start();
		// The foreground session's own turn end is already on screen.
		emit({ StateChanged: 'Finished' });
		// A session the user is not looking at.
		emit({ StateChanged: 'Finished' }, 2);
		// A parked workspace's failure.
		emit({ StateChanged: { Failed: '请求失败' } }, 1, '/parked');
		// A cancel is the user's own doing, not a failure to report.
		emit({ StateChanged: { Failed: 'turn cancelled by user' } }, 3);
		await flush();
		expect(
			notificationsNow().map((n) => [
				n.kind,
				n.title,
				n.root,
				n.session,
				n.body,
			])
		).toEqual([
			['error', '会话出错', '/parked', 1, '请求失败'],
			['turn', '本轮已完成', '/project', 2, undefined],
		]);
	});

	test('only a sustained visible session reads its notifications', async () => {
		start();
		const focus = vi.spyOn(document, 'hasFocus').mockReturnValue(false);
		const { rerender } = renderHook(
			(covered: boolean) => useNotificationVisibility('/project', 1, covered),
			{ initialProps: true }
		);
		emit({ StateChanged: 'Finished' });
		emit({ StateChanged: 'Finished' }, 2);
		expect(notificationsNow().map((n) => [n.session, n.read])).toEqual([
			[2, false],
			[1, false],
		]);
		// Still away — a focus event the window does not actually hold reads nothing.
		window.dispatchEvent(new Event('focus'));
		expect(notificationsNow().every((n) => !n.read)).toBe(true);
		focus.mockReturnValue(true);
		window.dispatchEvent(new Event('focus'));
		act(() => vi.advanceTimersByTime(800));
		expect(notificationsNow().every((n) => !n.read)).toBe(true);
		rerender(false);
		act(() => vi.advanceTimersByTime(599));
		expect(notificationsNow().every((n) => !n.read)).toBe(true);
		act(() => vi.advanceTimersByTime(1));
		expect(notificationsNow().map((n) => [n.session, n.read])).toEqual([
			[2, false],
			[1, true],
		]);
	});

	test('disposing cancels queued work, unsubscribes, and supports reinstall', async () => {
		start();
		await Promise.resolve();
		emit({ UserPrompt: '不应提交' });
		dispose?.();
		expect(listenerCount()).toBe(0);
		await flush();
		expect(activeViewNow().items).toHaveLength(0);
		dispose = initAgentStore();
		emit({ UserPrompt: '新订阅' });
		await flush();
		expect(activeViewNow().items[0]).toMatchObject({ text: '新订阅' });
	});

	test('teardown before async listener registration finishes still unsubscribes', async () => {
		start();
		dispose?.();
		await Promise.resolve();
		expect(listenerCount()).toBe(0);
		expect(tauri.listen.mock.calls.map(([name]) => name).sort()).toEqual([
			'agent://event',
			'core://connection',
		]);
		expect(listenerCount('core://connection')).toBe(0);
	});

	test('disconnect keeps only visible history and never reuses old permissions', async () => {
		start();
		await Promise.resolve();
		const { loadView } = useAgentStore.getState();
		loadView('/project', 1, {
			...emptyView(),
			instance: 7,
			streaming: true,
			pendingQuestion: { requestId: 12, question: 'stale', options: [] },
			items: [
				{ kind: 'user', text: 'visible conversation' },
				{
					kind: 'tool',
					name: 'computer',
					args: '{}',
					approval: { requestId: 42 },
				},
				{
					kind: 'approval',
					requestId: 43,
					toolName: 'computer',
					diff: '',
					fuzzy: false,
				},
			],
		});
		loadView('/other', 1, emptyView());
		emitTauriEvent('core://connection', 'disconnected');
		expect(activeViewNow().items).toEqual([
			{ kind: 'user', text: 'visible conversation' },
			{ kind: 'tool', name: 'computer', args: '{}' },
		]);
		expect(activeViewNow().instance).toBeUndefined();
		expect(activeViewNow().pendingQuestion).toBeUndefined();
		expect(activeViewNow().streaming).toBe(false);
		expect(viewNow('/other', 1)).toBeUndefined();
		emitTauriEvent('core://connection', 'reconnected');
		expect(activeViewNow().items[0]).toMatchObject({
			text: 'visible conversation',
		});
		loadView('/project', 1, {
			...emptyView(),
			items: [{ kind: 'user', text: 'refreshed history' }],
		});
		expect(activeViewNow().items).toEqual([
			{ kind: 'user', text: 'refreshed history' },
		]);
	});

	test('disconnect keeps unsaved text but revokes stale interaction handles', async () => {
		start();
		await Promise.resolve();
		useAgentStore.getState().loadView('/project', 1, {
			...emptyView(),
			historyConflict: true,
			conflictId: 'old:7',
			items: [{ kind: 'user', text: 'unsaved' }],
		});
		emitTauriEvent('core://connection', 'disconnected');
		expect(activeViewNow().items).toMatchObject([{ text: 'unsaved' }]);
		expect(activeViewNow().conflictId).toBeUndefined();
	});

	test('a late Git reply from the previous workspace cannot roll back the header', async () => {
		start();
		const previous = deferred<{
			repo: boolean;
			branch: string;
			dirty: number;
		}>();
		mockCommand('agent_session', () => previous.promise, 'git_info');
		refreshAgentChips();
		useAgentStore.setState({ workspaceRoot: '/other' });
		mockCommand(
			'agent_session',
			() => ({ repo: true, branch: 'beta', dirty: 0 }),
			'git_info'
		);
		refreshAgentChips();
		await flush();
		previous.resolve({ repo: true, branch: 'alpha', dirty: 1250 });
		await flush();
		expect(useAgentStore.getState().gitInfo).toMatchObject({
			branch: 'beta',
			dirty: 0,
		});
	});

	test('a restart drops pending batches and accepts the new owner starting at sequence 1', async () => {
		start();
		await Promise.resolve();
		const envelope = {
			root: '/project',
			session: 1,
			instance: 7,
			session_seq: 5,
			event: { UserPrompt: 'stale' },
		};
		emitAgentEvent(envelope);
		emitTauriEvent('core://connection', 'disconnected');
		emitTauriEvent('core://connection', 'reconnected');
		emitAgentEvent({
			...envelope,
			instance: 1,
			session_seq: 1,
			event: { UserPrompt: 'new' },
		});
		await flush();
		expect(activeViewNow().items).toMatchObject([{ text: 'new' }]);
	});

	test('a narrow selector stays quiet for reasoning but publishes its own changes', async () => {
		useAgentStore.getState().loadView('/project', 1, emptyView());
		let renders = 0;
		const hook = renderHook(() => {
			renders++;
			return useActiveViewSelector((view) => view.queuedPrompts.length);
		});
		start();
		emit({ ReasoningDelta: { text: '思考', parent: null } });
		await flush();
		expect(renders).toBe(1);
		emit({ QueuedPrompts: { items: ['跟进'] } });
		await flush();
		expect(hook.result.current).toBe(1);
		expect(renders).toBe(2);
	});

	test('the direct model owns the current window while Orch uses the actual routed window', async () => {
		const usage = {
			...emptyView().usage,
			model: 'model-a',
			contextWindow: 128_000,
		};
		const hook = renderHook(() => useAgentChips(usage));
		for (const active_orch of ['off', 'on', 'off'] as const) {
			mockCommand(
				'agent_session',
				() => ({ ...modelInfo(), active_model: 'model-b', active_orch }),
				'model_info'
			);
			await act(async () => {
				refreshAgentChips();
			});
			expect(hook.result.current.ctxWindow).toBe(
				active_orch === 'on' ? 128_000 : 256_000
			);
		}
	});

	test('only the latest model-info response updates context and cost chips', async () => {
		const first = deferred<ModelInfo>();
		const second = deferred<ModelInfo>();
		let calls = 0;
		mockCommand(
			'agent_session',
			() => (++calls === 1 ? first.promise : second.promise),
			'model_info'
		);
		start();
		window.dispatchEvent(new Event(CONFIG_CHANGED_EVENT));
		second.resolve({
			...modelInfo(),
			models: [
				{ ...modelInfo().models[0], context_window: 64000, cost: { input: 2 } },
			],
		});
		await act(async () => {
			await Promise.resolve();
			await Promise.resolve();
		});
		first.resolve({
			...modelInfo(),
			models: [
				{ ...modelInfo().models[0], context_window: 8000, cost: { input: 9 } },
			],
		});
		await act(async () => {
			await Promise.resolve();
			await Promise.resolve();
		});
		expect(useAgentStore.getState()).toMatchObject({
			ctxWindow: 64000,
			modelCost: { input: 2 },
		});
	});
});

describe('persisted history and live state', () => {
	test('loading an old snapshot never overwrites newer streamed content', () => {
		const live = {
			...emptyView(),
			items: [
				{ kind: 'assistant' as const, text: '实时内容', streaming: true },
			],
		};
		useAgentStore
			.getState()
			.loadView('/project', 1, live, { historyStart: 4, historyTotal: 10 });
		useAgentStore
			.getState()
			.loadView('/project', 1, emptyView(), { historyStart: 0 });
		expect(activeViewNow().items[0]).toMatchObject({ text: '实时内容' });
		expect(activeViewNow().historyStart).toBe(4);
	});

	test('seeds persisted usage and run counts into a live view', () => {
		const live = {
			...emptyView(),
			items: [
				{ kind: 'assistant' as const, text: '实时内容', streaming: false },
			],
			historyStart: 4,
		};
		useAgentStore.getState().loadView('/project', 1, live, { historyStart: 4 });
		const seeded = {
			...emptyView(),
			sessionCost: { total: 0.125, partial: false },
			usage: {
				prompt: 123,
				completion: 4,
				contextWindow: 100_000,
				cachedTokens: 100,
				cacheWriteTokens: 10,
			},
			contextBreakdown: {
				system: 1,
				tools: 5,
				user: 2,
				memory: 0,
				assistant: 3,
				reasoning: 4,
				tool_calls: 5,
				tool_results: 6,
				other: 0,
			},
		};
		useAgentStore.getState().loadView('/project', 1, seeded, {
			historyStart: 0,
			historyTotal: 10,
			turnTotal: 2,
			runTotal: 7,
			taskTotal: 3,
		});
		const v = activeViewNow();
		expect(v.items[0]).toMatchObject({ text: '实时内容' });
		expect(v.usage.prompt).toBe(123);
		expect(v.sessionCost?.total).toBe(0.125);
		expect(v.contextBreakdown?.tools).toBe(5);
		expect(v.historyStart).toBe(4);
		expect(v.runTotal).toBe(7);
		expect(v.taskTotal).toBe(3);

		// A later reopen after /clear carries smaller persisted counts; the live
		// figure (already re-based by events) wins over a stale maximum.
		useAgentStore
			.getState()
			.loadView('/project', 1, seeded, { runTotal: 1, taskTotal: 0 });
		expect(activeViewNow().runTotal).toBe(7);
	});

	test('a live session total survives a stale page and stays local to its workspace and session', async () => {
		start();
		const cost = (total: number): UiEvent => ({
			Custom: { kind: 'husk:session_cost', payload: { total, partial: false } },
		});
		emit(cost(2));
		emit(cost(9), 2);
		emit(cost(4), 1, '/other');
		await flush();
		const { loadView, setActiveId, prependItems } = useAgentStore.getState();
		const stale = { ...emptyView(), sessionCost: { total: 3, partial: true } };
		loadView('/project', 1, stale, { historyStart: 10 });
		prependItems('/project', 1, [], 3);
		expect(activeViewNow().sessionCost?.total).toBe(2);
		setActiveId(2);
		expect(activeViewNow().sessionCost?.total).toBe(9);
		expect(viewNow('/other', 1)?.sessionCost?.total).toBe(4);
		setActiveId(1);
		loadView('/project', 1, stale);
		expect(activeViewNow().sessionCost?.total).toBe(2);
		const fresh = { ...emptyView(), sessionCost: { total: 1, partial: false } };
		loadView('/project', 1, fresh, undefined, true);
		expect(activeViewNow().sessionCost).toEqual(fresh.sessionCost);
	});

	test('newer absolute costs can correct an estimate, older stream events cannot overwrite them', async () => {
		start();
		const post = (session_seq: number, total: number, partial: boolean) =>
			emitAgentEvent({
				root: '/project',
				session: 1,
				instance: 1,
				session_seq,
				event: {
					Custom: { kind: 'husk:session_cost', payload: { total, partial } },
				},
			});
		post(1, 3, true);
		post(2, 2, false);
		post(1, 3, true);
		await flush();
		expect(activeViewNow().sessionCost).toEqual({ total: 2, partial: false });
	});

	test('a fresh view takes the persisted counts verbatim, even when smaller', () => {
		useAgentStore
			.getState()
			.loadView('/project', 2, emptyView(), { runTotal: 0, taskTotal: 0 });
		useAgentStore.getState().setActiveId(2);
		expect(activeViewNow().runTotal).toBe(0);
		expect(activeViewNow().taskTotal).toBe(0);
	});

	test("a live buffer never adopts the open page's pagination", () => {
		// A buffer built purely from events has no `historyStart`: its rows are
		// whatever streamed in since the webview attached, which is not
		// necessarily the page `open` returned. Adopting that page's start made
		// the rail claim unloaded history it had never seen and let the next
		// prepend splice in rows that duplicated or skipped real ones.
		useAgentStore.getState().loadView('/project', 1, {
			...emptyView(),
			items: [{ kind: 'assistant' as const, text: '实时', streaming: false }],
		});
		expect(activeViewNow().historyStart).toBeUndefined();
		useAgentStore.getState().loadView('/project', 1, emptyView(), {
			historyStart: 60,
			historyTotal: 140,
			turnOffset: 20,
			runTotal: 9,
		});
		const v = activeViewNow();
		expect(v.items).toHaveLength(1);
		expect(v.historyStart).toBeUndefined();
		expect(v.turnOffset).toBeUndefined();
		// The counts, unlike pagination, are absolute and do seed.
		expect(v.runTotal).toBe(9);
	});

	test("a live buffer takes the open page's session-level children", () => {
		// The whole-log feed snapshot is not derived from the live rows, so a
		// buffer minted before `open` answered must still adopt it — otherwise the
		// 子代理 list is only whatever this page happened to replay.
		useAgentStore.getState().loadView('/project', 1, {
			...emptyView(),
			items: [{ kind: 'assistant' as const, text: '实时', streaming: false }],
		});
		const feedChildren = [
			{
				childId: 12,
				name: 'subagent',
				task: '探索仓库',
				status: 'done' as const,
				hi: 2,
			},
		];
		useAgentStore
			.getState()
			.loadView('/project', 1, { ...emptyView(), feedChildren });
		expect(activeViewNow().items).toHaveLength(1);
		expect(activeViewNow().feedChildren).toBe(feedChildren);
		// A later open that carries none keeps the seeded one.
		useAgentStore.getState().loadView('/project', 1, emptyView());
		expect(activeViewNow().feedChildren).toBe(feedChildren);
	});

	test('older pages prepend once, keep live rows, and update history availability', () => {
		const live = {
			kind: 'assistant' as const,
			text: '最新内容',
			streaming: true,
			hi: 5,
		};
		useAgentStore
			.getState()
			.loadView(
				'/project',
				1,
				{ ...emptyView(), items: [live] },
				{ historyStart: 5, turnOffset: 2 }
			);
		const hook = renderHook(() => ({
			view: useActiveView(),
			hasMore: useHasMoreHistory(),
		}));
		expect(hook.result.current.hasMore).toBe(true);
		const older = [{ kind: 'user' as const, text: '旧问题', hi: 0 }];
		act(() =>
			useAgentStore.getState().prependItems('/project', 1, older, 0, 0)
		);
		expect(hook.result.current.view.items).toHaveLength(2);
		expect(hook.result.current.view.items[1]).toBe(live);
		expect(hook.result.current.hasMore).toBe(false);
		const snapshot = activeViewNow();
		act(() => useAgentStore.getState().prependItems('/project', 1, older, 0));
		expect(activeViewNow()).toBe(snapshot);
	});

	test('dropping a running view removes its running key and resets the active selector', () => {
		useAgentStore.getState().loadView('/project', 1, {
			...emptyView(),
			state: 'Reasoning',
			streaming: true,
		});
		expect(useAgentStore.getState().runningKeys.size).toBe(1);
		useAgentStore.getState().dropView('/project', 1);
		expect(useAgentStore.getState().runningKeys.size).toBe(0);
		expect(activeViewNow().items).toHaveLength(0);
		const snapshot = useAgentStore.getState();
		useAgentStore.getState().dropView('/project', 1);
		expect(useAgentStore.getState()).toBe(snapshot);
	});

	test('a buffer the pump minted before the fold is replaced by the record', async () => {
		start();
		// A session streams before anything folded its history — the pump has to
		// buffer it somewhere, or the events land on the floor.
		emit({ UserPrompt: '后台问答' }, 2);
		emit({ StateChanged: 'Reasoning' }, 2);
		emit({ StateChanged: 'Compacting' }, 2);
		await flush();
		const startedAt = viewNow('/project', 2)?.compactionStartedAt;
		expect(startedAt).toEqual(expect.any(Number));
		expect(viewNow('/project', 2)).toMatchObject({ provisional: true });
		expect(useAgentStore.getState().runningKeys.has('/project:2')).toBe(true);

		// The fold lands: the record REPLACES the fragment (a provisional buffer is
		// not a page anyone can trust), while the live status a fold cannot know
		// survives — without it the sidebar orb blinks off until the session's
		// next event.
		act(() =>
			useAgentStore.getState().loadView(
				'/project',
				2,
				{
					...emptyView(),
					items: [
						{ kind: 'user', text: '后台问答', hi: 0 },
						{ kind: 'assistant', text: '已答', streaming: false, hi: 1 },
					],
				},
				{ historyStart: 0, historyTotal: 2 }
			)
		);
		const folded = viewNow('/project', 2)!;
		expect(folded.items.map((it) => it.kind)).toEqual(['user', 'assistant']);
		expect(folded.provisional).toBeUndefined();
		expect(folded.state).toBe('Compacting');
		expect(folded.compactionStartedAt).toBe(startedAt);
		expect(folded.historyStart).toBe(0);
		expect(useAgentStore.getState().runningKeys.has('/project:2')).toBe(true);

		// A real view — one the fold already installed — is never replaced.
		act(() =>
			useAgentStore.getState().loadView(
				'/project',
				2,
				{
					...emptyView(),
					items: [{ kind: 'user', text: '另一页', hi: 0 }],
				},
				{ historyStart: 0 }
			)
		);
		expect(viewNow('/project', 2)!.items.map((it) => it.kind)).toEqual([
			'user',
			'assistant',
		]);
	});

	test('a background-job list has nowhere to land before the view exists', () => {
		const jobs: BgJob[] = [
			{
				id: 'bg-1',
				command: 'cargo test',
				state: { kind: 'running' },
				started_at_ms: 1,
				elapsed_ms: 1000,
				notify: true,
				has_own_sink: false,
			},
		];
		// The view is folded asynchronously, so a `bg_list` seed that lands first is
		// dropped — which is why the seed waits for the view (see ChatPage).
		useAgentStore.getState().setBgJobs('/project', 1, jobs);
		expect(activeViewNow().bgJobs).toHaveLength(0);
		useAgentStore.getState().loadView('/project', 1, emptyView());
		useAgentStore.getState().setBgJobs('/project', 1, jobs);
		expect(activeViewNow().bgJobs).toHaveLength(1);
		expect(activeViewNow().bgJobsAt).toBeGreaterThan(0);
	});
});

describe('a reopened child card takes its transcript back', () => {
	const card: StreamItem = {
		kind: 'tool',
		name: 'review #1',
		args: '看鉴权',
		content: '[subagent report — child_id 7 · 2 tool calls, 3s]\n报告',
		ok: true,
		parent: 'delegate',
		childId: 7,
	};
	const segments = [
		{ kind: 'text' as const, text: '找到三处' },
		{ kind: 'tool' as const, index: 0 },
	];
	const rows: StreamItem[] = [
		{
			kind: 'tool',
			name: 'smart_grep',
			args: 'auth',
			content: '3 hits',
			ok: true,
			parent: 'review #1',
			childId: 7,
		},
	];

	const load = () => {
		useAgentStore.getState().loadView('/project', 1, {
			...emptyView(),
			items: [
				{ kind: 'user', text: '委派子代理' },
				{
					kind: 'tool',
					name: 'delegate',
					args: '1 task',
					content: 'x',
					ok: true,
				},
				card,
				{ kind: 'assistant', text: '完成', streaming: false },
			],
		});
	};

	test('the rows land right behind the card, once', () => {
		load();
		act(() =>
			useAgentStore
				.getState()
				.applyChildTranscript('/project', 1, 7, segments, rows)
		);
		const items = viewNow('/project', 1)!.items;
		expect(items.map((it) => it.kind)).toEqual([
			'user',
			'tool',
			'tool',
			'tool',
			'assistant',
		]);
		expect(items[2]).toMatchObject({
			kind: 'tool',
			childId: 7,
			segments,
			transcriptLoaded: true,
		});
		expect(items[3]).toMatchObject({
			kind: 'tool',
			name: 'smart_grep',
			parent: 'review #1',
		});
		const snapshot = viewNow('/project', 1);
		// A second fetch of the same child finds a card that already has it.
		act(() =>
			useAgentStore
				.getState()
				.applyChildTranscript('/project', 1, 7, segments, rows)
		);
		expect(viewNow('/project', 1)).toBe(snapshot);
		expect(viewNow('/project', 1)!.items).toHaveLength(5);
	});

	test('a child whose card is gone leaves the view untouched', () => {
		load();
		const snapshot = viewNow('/project', 1);
		act(() =>
			useAgentStore
				.getState()
				.applyChildTranscript('/project', 1, 99, segments, rows)
		);
		expect(viewNow('/project', 1)).toBe(snapshot);
	});

	test('a cancelled card keeps 已中断 while its transcript fills in', () => {
		// A cancelled child's card carries 已中断 as its body, not a report: the
		// transcript arriving must fill its segments/rows without turning the
		// card green or losing the interruption.
		const cancelled: StreamItem = {
			kind: 'tool',
			name: 'subagent',
			args: '探索仓库',
			content: '已中断',
			ok: false,
			parent: 'delegate',
			childId: 3,
		};
		useAgentStore
			.getState()
			.loadView('/project', 1, { ...emptyView(), items: [cancelled] });
		act(() =>
			useAgentStore
				.getState()
				.applyChildTranscript('/project', 1, 3, segments, rows)
		);
		expect(viewNow('/project', 1)!.items[0]).toMatchObject({
			content: '已中断',
			ok: false,
			segments,
			transcriptLoaded: true,
		});
	});
});

describe('a subagent still running when the webview reloaded', () => {
	const child = (
		childId: number,
		name: string,
		task: string,
		waiting?: string
	) => ({
		childId,
		name,
		task,
		waiting,
	});
	const load = (items: StreamItem[] = [{ kind: 'user', text: '委派子代理' }]) =>
		useAgentStore.getState().loadView('/project', 1, { ...emptyView(), items });

	test('hydrating prose reuses the recorded batch tree exactly once', () => {
		const base = {
			kind: 'tool' as const,
			childId: 7,
			hi: 8,
			content: 'done',
			args: '',
		};
		const batch = {
			...base,
			parent: 'worker',
			name: 'batch_execute',
			callId: 'batch',
		};
		const nested = {
			...base,
			parent: 'batch',
			name: 'smart_read',
			callId: 'read',
		};
		load([{ ...base, parent: 'delegate', name: 'worker' }, batch, nested]);
		act(() =>
			useAgentStore
				.getState()
				.applyChildTranscript(
					'/project',
					1,
					7,
					[{ kind: 'tool', index: 0 }],
					[batch, { ...nested, content: 'legacy' }]
				)
		);
		const items = viewNow('/project', 1)!.items;
		expect(items).toHaveLength(3);
		expect(items[2]).toMatchObject({
			parent: 'batch',
			callId: 'read',
			content: 'done',
		});
	});

	test('the real finish call closes a restored background card', () => {
		load([
			{
				kind: 'tool',
				parent: 'delegate',
				hi: 42,
				childId: 7,
				name: 'worker',
				args: 'test',
				waiting: 'question',
				content: 'early return',
			},
		]);
		act(() =>
			useAgentStore
				.getState()
				.seedRunningChildren('/project', 1, [
					{ ...child(7, 'worker', 'test'), background: true },
				])
		);
		const view = viewNow('/project', 1)!;
		expect(hasRunningChildren(view)).toBe(true);
		expect(view.items[0]).toMatchObject({
			callId: 'child:7',
			background: true,
			content: undefined,
			waiting: undefined,
		});
		const end = applyEvent(view, {
			ToolCallFinished: {
				name: 'worker',
				call_id: 'child:7',
				child_id: 7,
				parent: 'delegate',
				ok: true,
				content: 'done',
			},
		});
		expect(hasRunningChildren(end)).toBe(false);
		expect(end.items[0]).toMatchObject({ content: 'done' });
	});

	test('its card is seeded from the live registry', () => {
		load();
		act(() =>
			useAgentStore
				.getState()
				.seedRunningChildren('/project', 1, [child(7, 'review #1', '看鉴权')])
		);
		const items = viewNow('/project', 1)!.items;
		expect(items).toHaveLength(2);
		const card = items[1];
		expect(card).toMatchObject({
			kind: 'tool',
			name: 'review #1',
			args: '看鉴权',
			parent: 'delegate',
			childId: 7,
		});
		// No report yet — that is what keeps it running, and the 子代理 dock entry
		// alive with it.
		if (card.kind !== 'tool')
			throw new Error('the seed must append a tool card');
		expect(card.content).toBeUndefined();
		expect(card.waiting).toBeUndefined();
		expect(card.startedAt).toBeGreaterThan(0);
		expect(hasRunningChildren(viewNow('/project', 1)!)).toBe(true);
	});

	test('seeding twice cannot draw the card twice, but carries the question', () => {
		load();
		act(() =>
			useAgentStore
				.getState()
				.seedRunningChildren('/project', 1, [child(7, 'review #1', '看鉴权')])
		);
		act(() =>
			useAgentStore
				.getState()
				.seedRunningChildren('/project', 1, [child(7, 'review #1', '看鉴权')])
		);
		expect(viewNow('/project', 1)!.items).toHaveLength(2);
		act(() =>
			useAgentStore
				.getState()
				.seedRunningChildren('/project', 1, [
					child(7, 'review #1', '看鉴权', '用哪个 crate?'),
				])
		);
		const items = viewNow('/project', 1)!.items;
		expect(items).toHaveLength(2);
		expect(items[1]).toMatchObject({ childId: 7, waiting: '用哪个 crate?' });
	});

	test('a card the live stream already drew keeps its body', () => {
		load([
			{
				kind: 'tool',
				name: 'subagent',
				args: '看鉴权',
				content: '报告',
				ok: true,
				parent: 'delegate',
				childId: 7,
			},
		]);
		act(() =>
			useAgentStore
				.getState()
				.seedRunningChildren('/project', 1, [child(7, 'subagent', '看鉴权')])
		);
		expect(viewNow('/project', 1)!.items[0]).toMatchObject({
			content: '报告',
			ok: true,
		});
	});

	test('the body it already streamed fills the card without closing it', () => {
		const segments = [{ kind: 'text' as const, text: '找到三处' }];
		const rows: StreamItem[] = [
			{
				kind: 'tool',
				name: 'smart_grep',
				args: 'auth',
				content: '3 hits',
				ok: true,
				parent: 'review #1',
				childId: 7,
			},
		];
		load();
		act(() =>
			useAgentStore
				.getState()
				.seedRunningChildren('/project', 1, [child(7, 'review #1', '看鉴权')])
		);
		act(() =>
			useAgentStore
				.getState()
				.applyChildTranscript('/project', 1, 7, segments, rows, {
					keepRunning: true,
				})
		);
		const items = viewNow('/project', 1)!.items;
		expect(items).toHaveLength(3);
		expect(items[1]).toMatchObject({ childId: 7, segments });
		const card = items[1];
		if (card.kind !== 'tool')
			throw new Error('the card must still be a tool card');
		expect(card.transcriptLoaded).toBeUndefined();
		expect(card.content).toBeUndefined();
		// The live stream owns the card from here: a second snapshot must not
		// splice its rows in behind rows that arrived after it.
		const snapshot = viewNow('/project', 1);
		act(() =>
			useAgentStore
				.getState()
				.applyChildTranscript('/project', 1, 7, segments, rows, {
					keepRunning: true,
				})
		);
		expect(viewNow('/project', 1)).toBe(snapshot);
	});
});

describe('cleared subagent cards', () => {
	test('a clear is remembered per session, and outlives the events that rebuild the list', () => {
		useAgentStore.getState().dismissChildren('/project', 1, ['c3', 'h9']);
		expect([
			...useAgentStore.getState().dismissedChildren.get('/project:1')!,
		]).toEqual(['c3', 'h9']);
		// A session that cleared nothing keeps no set at all.
		expect(
			useAgentStore.getState().dismissedChildren.get('/project:2')
		).toBeUndefined();
		// Clearing again is a no-op, so a selector holding the Set is not disturbed.
		const set = useAgentStore.getState().dismissedChildren.get('/project:1');
		useAgentStore.getState().dismissChildren('/project', 1, ['c3']);
		expect(useAgentStore.getState().dismissedChildren.get('/project:1')).toBe(
			set
		);
	});

	test("the session's set goes with the session", () => {
		useAgentStore.getState().dismissChildren('/project', 1, ['c3']);
		useAgentStore.getState().dropView('/project', 1);
		expect(useAgentStore.getState().dismissedChildren.has('/project:1')).toBe(
			false
		);
	});
});

test('history load retains a live parent approval', async () => {
	start();
	emit({ UserPrompt: 'before load' }, 2);
	emit({ ToolCallStarted: { name: 'read', args_preview: 'path' } }, 2);
	emit(
		{
			StateChanged: {
				AwaitingToolConfirmation: { tool_name: 'read', diff_summary: 'path' },
			},
		},
		2
	);
	emit(
		{
			ApprovalRequested: {
				request_id: 82,
				tool_name: 'read',
				diff: 'path',
				fuzzy: false,
			},
		},
		2
	);
	await flush();
	const before = currentRequest(viewNow('/project', 2)!);
	act(() =>
		useAgentStore.getState().loadView('/project', 2, {
			...emptyView(),
			items: [{ kind: 'user', text: 'before load' }],
		})
	);
	const after = viewNow('/project', 2)!;
	expect(before?.requestId).toBe(82);
	expect(currentRequest(after)?.requestId).toBe(82);
});
test('malformed deltas cannot discard another session or later events', async () => {
	start();
	vi.spyOn(console, 'error').mockImplementation(() => {});
	emit({ UserPrompt: 'active' }, 1);
	emit({ StateChanged: 'Reasoning' }, 1);
	await flush();
	emit({ AssistantMessage: 'valid final' }, 1);
	emit({ StateChanged: 'Finished' }, 1);
	emit({ TextDelta: { text: null, parent: null } } as unknown as UiEvent, 2);
	// A structurally valid envelope can still have invalid plugin data.
	// Exercise the reducer fallback within the same session.
	emit({ UserPrompt: 'second' }, 2);
	emit(
		{ Custom: { kind: 'husk:usage_cache_write', payload: { toString: null } } },
		2
	);
	emit({ AssistantMessage: 'recovered' }, 2);
	emit({ StateChanged: 'Finished' }, 2);
	await flush();
	expect(viewNow('/project', 1)?.state).toBe('Finished');
	expect(viewNow('/project', 2)?.state).toBe('Finished');
	expect(viewNow('/project', 2)?.items.map((row) => row.kind)).toEqual([
		'user',
		'assistant',
	]);
	expect(viewNow('/project', 1)?.items).toContainEqual(
		expect.objectContaining({ text: 'valid final' })
	);
});
test('retry replaces failed reasoning and text before a tool round', async () => {
	start();
	emit({ UserPrompt: 'input' });
	emit({ StateChanged: 'Reasoning' });
	emit({ StreamAttempt: { id: 10 } });
	emit({ ReasoningDelta: { text: 'obsolete reason' } });
	emit({ TextDelta: { text: 'obsolete', parent: null } });
	emit({ SystemMessage: 'Retrying after interruption' });
	emit({ StreamAttempt: { id: 11, replaces: 10 } });
	emit({ TextDelta: { text: 'correct', parent: null } });
	emit({ ToolCallStarted: { name: 'read', args_preview: 'path' } });
	emit({ ToolCallFinished: { name: 'read', content: 'result', ok: true } });
	emit({ StreamAttempt: { id: 12 } });
	emit({ TextDelta: { text: 'answer', parent: null } });
	emit({ AssistantMessage: 'answer' });
	emit({ StateChanged: 'Finished' });
	await flush();
	expect(
		activeViewNow()
			.items.filter((it) => it.kind === 'assistant')
			.map((it) => it.text)
	).toEqual(['correct', 'answer']);
	expect(activeViewNow().items.some((it) => it.kind === 'thinking')).toBe(
		false
	);
});

test('runtime snapshot restores cards on empty history and cannot undo newer events', async () => {
	start();
	act(() => useAgentStore.getState().loadView('/project', 1, emptyView()));
	const snapshot = {
		children: [],
		parent_approval: {
			ApprovalRequested: {
				request_id: 6,
				tool_name: 'read',
				diff: 'path',
				fuzzy: false,
			},
		},
		question: {
			QuestionAsked: { request_id: 7, question: 'which?', options: [] },
		},
	};
	act(() => restoreInteractions('/project', 1, 0, snapshot));
	expect(currentRequest(activeViewNow())?.requestId).toBe(6);
	expect(activeViewNow().pendingQuestion?.requestId).toBe(7);
	emit(snapshot.parent_approval);
	emit({ QuestionAnswered: { request_id: 7 } });
	emit({ ApprovalTimedOut: { request_id: 6 } });
	emit({ StateChanged: 'Finished' });
	await flush();
	act(() => restoreInteractions('/project', 1, 0, snapshot));
	expect(currentRequest(activeViewNow())).toBeNull();
	expect(activeViewNow().pendingQuestion).toBeUndefined();
	expect(
		activeViewNow().items.filter((row) => row.kind === 'approval')
	).toHaveLength(1);
});
test('retry clears only the failed child attempt and retains sibling and parent output', async () => {
	start();
	for (const id of [8, 9]) {
		emit({
			ToolCallStarted: {
				name: 'review',
				args_preview: '',
				parent: 'delegate',
				child_id: id,
			},
		});
		emit({ StreamAttempt: { id, child_id: id } });
		emit({ TextDelta: { text: String(id), parent: 'review', child_id: id } });
	}
	emit({ TextDelta: { text: 'parent' } });
	emit({ StreamAttempt: { id: 10, child_id: 8, replaces: 8 } });
	emit({ TextDelta: { text: 'new', parent: 'review', child_id: 8 } });
	await flush();
	const rows = activeViewNow().items;
	expect(rows.filter((it) => it.kind === 'tool').map((it) => it.live)).toEqual([
		'new',
		'9',
	]);
	expect(rows.at(-1)).toMatchObject({ kind: 'assistant', text: 'parent' });
});

test('invalid IPC payloads cannot create a session, mutate its queue or open a card', async () => {
	start();
	vi.spyOn(console, 'error').mockImplementation(() => {});
	for (const event of [
		null,
		'unexpected',
		{},
		{ Custom: null },
		{ UserPrompt: 5 },
		{ UserSteer: {} },
		{ SessionToolWhitelisted: null },
		{ Error: 1 },
		{ SystemMessage: [] },
		{ QueuedPrompts: { items: [null] } },
		{ StreamAttempt: { id: 1, replaces: 'bad' } },
		{ ToolCallStarted: { name: 'bash' } },
		{ ToolCallFinished: { name: 'bash', content: 'bad' } },
		{
			ApprovalRequested: {
				request_id: 1,
				tool_name: 'read',
				diff: '',
				actions: [{}],
			},
		},
		{ QuestionAsked: { request_id: 1, question: 'choose', options: [null] } },
	])
		emit(event as unknown as UiEvent, 3);
	await flush();
	expect(viewNow('/project', 3)).toBeUndefined();
});
