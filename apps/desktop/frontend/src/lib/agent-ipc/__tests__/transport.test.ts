import { describe, expect, test, vi } from 'vitest';
import {
	answerQuestion,
	approveSessionTool,
	cancelTurn,
	decideTool,
	enqueue,
	sendPrompt,
	setModel,
	setQueued,
	setThinkingLevel,
	steer,
	steerChild,
} from '../commands';
import { onAgentEvent, onNotificationClick } from '../events';
import {
	changesFeed,
	getModelInfo,
	linkRoot,
	switchWorkspace,
	toolRowsFeed,
} from '../sessions';
import {
	deferred,
	emitAgentEvent,
	emitTauriEvent,
	listenerCount,
	mockCommand,
	modelInfo,
	tauri,
} from '@/test/tauri';

describe('Tauri command contract', () => {
	const target = { root: '/project', id: 7 };
	test.each([
		[
			() => sendPrompt('问题\n第二行', target),
			{ Prompt: { text: '问题\n第二行' } },
		],
		[() => steer('修正方向', target), { Steer: { text: '修正方向' } }],
		[
			() => steerChild(3, '继续', target),
			{ SteerChild: { child_id: 3, text: '继续' } },
		],
		[
			() => setQueued(['b', 'a'], ['a', 'b'], target),
			{ SetQueued: { expected: ['b', 'a'], items: ['a', 'b'] } },
		],
		[() => enqueue('下一步', target), { Enqueue: { text: '下一步' } }],
	])('routes %j to its originating session', async (send, cmd) => {
		await (send as () => Promise<unknown>)();
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			cmd,
			target,
			...('Prompt' in cmd ||
			'Enqueue' in cmd ||
			'Steer' in cmd ||
			'SteerChild' in cmd
				? { requestId: expect.stringMatching(/^[a-f0-9-]{36}$/) }
				: {}),
		});
	});
	test.each([
		[
			() => decideTool(target, 7, false),
			{ ToolDecision: { request_id: 7, approved: false } },
		],
		[
			() => approveSessionTool(target, 7, 'computer'),
			{ ApproveSessionTool: { request_id: 7, tool_name: 'computer' } },
		],
		[
			() => answerQuestion(target, 8, '选项一'),
			{ AnswerQuestion: { request_id: 8, answer: '选项一' } },
		],
		[
			() => setModel(target, 'provider', 'model'),
			{ SetModel: { provider: 'provider', model: 'model' } },
		],
		[
			() => setThinkingLevel(target, 'high'),
			{ SetThinkingLevel: { level: 'high' } },
		],
		[() => cancelTurn(target), 'Cancel'],
	])('serializes %j through agent_cmd', async (send, cmd) => {
		await (send as () => Promise<unknown>)();
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', { cmd, target });
	});

	test.each(['/home/alex', '/home/alex/.husk/projects/demo'])(
		'forwards %s unchanged as a workspace or linked folder',
		async (path) => {
			const activate = vi.fn();
			const link = vi.fn();
			mockCommand('agent_session', activate, 'switch_workspace');
			mockCommand('agent_session', link, 'link_root');
			await switchWorkspace(path);
			expect(activate).toHaveBeenCalledExactlyOnceWith({
				op: 'switch_workspace',
				path,
				payload: { sidebar: true },
			});
			await linkRoot(target.root, path, 'read');
			expect(link).toHaveBeenCalledExactlyOnceWith({
				op: 'link_root',
				path: target.root,
				payload: { path, access: 'read' },
			});
		}
	);

	test.each(['changes_feed', 'tool_rows_feed'])(
		'%s follows server positions across an empty page without repeating rows',
		async (op) => {
			const cursor = { from: 4, snapshot: 'first' };
			const next = { from: 12, snapshot: 'second' };
			const first = { tool: 'apply_patch', args: '{}', content: 'before' };
			const last = { ...first, content: 'after' };
			const read = vi
				.fn()
				.mockReturnValueOnce({ rows: [first], next_cursor: cursor })
				.mockReturnValueOnce({ rows: [], next_cursor: next })
				.mockReturnValueOnce({ rows: [last], next_cursor: null });
			mockCommand('agent_session', read, op);
			const tools = ['apply_patch'];
			const result =
				op === 'changes_feed'
					? await changesFeed(target, tools)
					: await toolRowsFeed(target.id, tools, target.root);
			expect(result.rows).toEqual([first, last]);
			expect(read).toHaveBeenCalledTimes(3);
			for (const [i, position] of [undefined, cursor, next].entries()) {
				expect(read).toHaveBeenNthCalledWith(i + 1, {
					op,
					path: target.root,
					id: target.id,
					payload: {
						tools,
						paged: true,
						...(position ? { cursor: position } : {}),
					},
				});
			}
		}
	);

	test('a non-advancing feed cursor is refused instead of rendering a partial summary', async () => {
		const read = vi.fn().mockReturnValue({
			rows: [],
			next_cursor: { from: 4, snapshot: 'same' },
		});
		mockCommand('agent_session', read, 'changes_feed');
		await expect(changesFeed(target, ['apply_patch'])).rejects.toThrow();
		expect(read).toHaveBeenCalledTimes(2);
	});

	test.each([
		[
			{
				code: 'outcome_unknown',
				message: '操作结果尚未确认，请先核对会话记录。',
			},
			'操作结果尚未确认，请先核对会话记录。',
		],
		['Core draining on provider side', 'Core draining on provider side'],
		['请选择有效的工作区文件夹。', '请选择有效的工作区文件夹。'],
		['模型配置已被修改', '模型配置已被修改'],
		['sidebar_snapshot_expired', 'sidebar_snapshot_expired'],
	])(
		'session calls unwrap typed failures and preserve business errors %s',
		async (error, message) => {
			mockCommand(
				'agent_session',
				() => {
					throw error;
				},
				'model_info'
			);
			await expect(getModelInfo()).rejects.toBe(message);
		}
	);

	test('a new intent gets a new identity and a lost reply is queried without resending', async () => {
		mockCommand('agent_cmd', () => {
			throw { code: 'outcome_unknown', message: '网络断开' };
		});
		mockCommand('agent_session', () => ({ state: 'completed' }), 'receipt');
		await sendPrompt('same', target);
		await sendPrompt('same', target);
		const calls = tauri.invoke.mock.calls.filter(
			([command]) => command === 'agent_cmd'
		);
		expect(calls).toHaveLength(2);
		const keys = calls.map(
			([, args]) => (args as { requestId: string }).requestId
		);
		expect(keys[0]).not.toBe(keys[1]);
		for (const request_id of keys)
			expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
				op: 'receipt',
				path: target.root,
				id: target.id,
				payload: { request_id },
			});
	});
	test.each(['interrupted', 'failed', 'cancelled'])(
		'a lost reply with a %s receipt is not resubmitted or treated as success',
		async (state) => {
			mockCommand('agent_cmd', () => {
				throw { code: 'outcome_unknown' };
			});
			mockCommand('agent_session', () => ({ state }), 'receipt');
			await expect(sendPrompt('inspect the result', target)).rejects.toThrow(
				'请核对会话记录'
			);
			expect(tauri.invoke.mock.calls.map(([op]) => op)).toEqual([
				'agent_cmd',
				'agent_session',
			]);
		}
	);
	test('provider text cannot trigger receipt recovery', async () => {
		mockCommand('agent_cmd', () => {
			throw 'provider: connection lost';
		});
		await expect(sendPrompt('hello', target)).rejects.toBe(
			'provider: connection lost'
		);
		expect(tauri.invoke).toHaveBeenCalledTimes(1);
	});

	test('native errors reach callers rather than becoming a successful no-op', async () => {
		mockCommand('agent_cmd', () => {
			throw new Error('会话已经关闭');
		});
		await expect(sendPrompt('hello', target)).rejects.toThrow('会话已经关闭');
	});

	test('model-info response retains provider identity and capabilities', async () => {
		const info = modelInfo();
		mockCommand('agent_session', () => info, 'model_info');
		await expect(getModelInfo()).resolves.toEqual(info);
		expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
			op: 'model_info',
		});
	});
});

test('event envelopes preserve workspace/session routing and stop after unsubscribe', async () => {
	const handler = vi.fn();
	const stop = await onAgentEvent(handler);
	const envelope = {
		root: '/parked',
		session: 5,
		event: { UserPrompt: '后台问题' },
	};
	emitAgentEvent(envelope);
	expect(handler).toHaveBeenCalledExactlyOnceWith(envelope);
	stop();
	expect(listenerCount()).toBe(0);
	emitAgentEvent(envelope);
	expect(handler).toHaveBeenCalledTimes(1);
});

describe('notification activation', () => {
	const event = 'husk://notification-click';
	type Click = { id: number; target: { root: string; session: number } };

	function nativeQueue(clicks: Click[] = []) {
		mockCommand(
			'agent_session',
			() => clicks[0] ?? null,
			'peek_notification_click'
		);
		mockCommand(
			'agent_session',
			(args) => {
				const id = (args?.payload as { id: number }).id;
				if (clicks[0]?.id === id) clicks.shift();
				return null;
			},
			'ack_notification_click'
		);
		return clicks;
	}

	test('drains startup clicks and follows live clicks in order without replaying them', async () => {
		const clicks = nativeQueue([
			{ id: 1, target: { root: '/parked/项目', session: 7 } },
			{ id: 2, target: { root: '/other', session: 7 } },
		]);
		const handler = vi.fn();
		const stop = await onNotificationClick(handler);
		expect(handler.mock.calls.map(([target]) => target)).toEqual([
			{ root: '/parked/项目', session: 7 },
			{ root: '/other', session: 7 },
		]);
		clicks.push({ id: 3, target: { root: '/third', session: 2 } });
		emitTauriEvent(event, clicks[0].target);
		emitTauriEvent(event, clicks[0].target);
		await vi.waitFor(() => expect(clicks).toHaveLength(0));
		expect(handler).toHaveBeenCalledTimes(3);
		expect(handler).toHaveBeenLastCalledWith({ root: '/third', session: 2 });
		stop();
		expect(listenerCount(event)).toBe(0);
	});

	test('an event racing the initial drain cannot open a target twice', async () => {
		const click = { id: 1, target: { root: '/a', session: 1 } };
		nativeQueue([click]);
		const firstPeek = deferred<Click>();
		let reads = 0;
		mockCommand(
			'agent_session',
			() => (++reads === 1 ? firstPeek.promise : null),
			'peek_notification_click'
		);
		const handler = vi.fn();
		const subscribed = onNotificationClick(handler);
		await vi.waitFor(() => expect(reads).toBe(1));
		emitTauriEvent(event, click.target);
		firstPeek.resolve(click);
		const stop = await subscribed;
		expect(handler).toHaveBeenCalledExactlyOnceWith(click.target);
		stop();
	});

	test('listener replacement preserves a click whose read was still in flight', async () => {
		const clicks = nativeQueue();
		const oldHandler = vi.fn();
		const stop = await onNotificationClick(oldHandler);
		const peek = deferred<Click>();
		let reads = 0;
		mockCommand(
			'agent_session',
			() => (++reads === 1 ? peek.promise : (clicks[0] ?? null)),
			'peek_notification_click'
		);
		const click = { id: 1, target: { root: '/a', session: 1 } };
		clicks.push(click);
		emitTauriEvent(event, click.target);
		await vi.waitFor(() => expect(reads).toBe(1));
		stop();
		const newHandler = vi.fn();
		const replacement = onNotificationClick(newHandler);
		peek.resolve(click);
		const stopReplacement = await replacement;
		expect(oldHandler).not.toHaveBeenCalled();
		expect(newHandler).toHaveBeenCalledExactlyOnceWith(click.target);
		expect(clicks).toHaveLength(0);
		stopReplacement();
	});

	test('separate project activations await each navigation before starting the next', async () => {
		const clicks = nativeQueue();
		const firstOpen = deferred<void>();
		const handler = vi.fn(async (_target: Click['target']): Promise<void> => {
			if (handler.mock.calls.length === 1) await firstOpen.promise;
		});
		const stop = await onNotificationClick(handler);
		clicks.push(
			{ id: 1, target: { root: '/a', session: 7 } },
			{ id: 2, target: { root: '/b', session: 7 } }
		);
		emitTauriEvent(event, null);
		emitTauriEvent(event, null);
		await vi.waitFor(() => expect(handler).toHaveBeenCalledTimes(1));
		expect(clicks).toHaveLength(2);
		firstOpen.resolve();
		await vi.waitFor(() => expect(clicks).toHaveLength(0));
		expect(handler.mock.calls.map(([target]) => target)).toEqual([
			{ root: '/a', session: 7 },
			{ root: '/b', session: 7 },
		]);
		stop();
	});

	test('aborting the initial subscription leaves its target for the next listener', async () => {
		const click = { id: 1, target: { root: '/a', session: 1 } };
		const clicks = nativeQueue([click]);
		const controller = new AbortController();
		const handler = vi.fn();
		const subscribed = onNotificationClick(handler, controller.signal);
		controller.abort();
		await subscribed;
		expect(handler).not.toHaveBeenCalled();
		expect(clicks).toEqual([click]);
		expect(listenerCount(event)).toBe(0);
		const next = vi.fn();
		const stop = await onNotificationClick(next);
		expect(next).toHaveBeenCalledExactlyOnceWith(click.target);
		stop();
	});

	test('failed startup drain releases its listener', async () => {
		mockCommand(
			'agent_session',
			() => {
				throw new Error('IPC failed');
			},
			'peek_notification_click'
		);
		await expect(onNotificationClick(vi.fn())).rejects.toThrow('IPC failed');
		expect(listenerCount(event)).toBe(0);
	});
});

test('a retransmitted envelope is consumed only once', async () => {
	const handler = vi.fn();
	const stop = await onAgentEvent(handler);
	const envelope = {
		root: '/project',
		session: 1,
		seq: 42,
		event: { TextDelta: { text: 'same' } },
	};
	emitAgentEvent(envelope);
	emitAgentEvent(envelope);
	emitAgentEvent({ ...envelope, seq: 43 });
	emitAgentEvent(envelope);
	expect(handler).toHaveBeenCalledTimes(2);
	stop();
});
