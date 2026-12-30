import {
	act,
	fireEvent,
	screen,
	waitFor,
	within,
} from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, test, vi } from 'vitest';
import { ComposerBar } from '../index';
import { thinkingTone } from '@/lib/thinking';
import { buildPayload } from '../queued-payload';
import { applyEvents } from '@/features/chat/hooks/apply-event';
import {
	emptyView,
	pendingApprovalOf,
} from '@/features/chat/hooks/stream-view';
import { useAgentStore } from '@/stores/agent-store';
import { renderWithProviders } from '@/test/render';
import { deferred, mockCommand, modelInfo, tauri } from '@/test/tauri';
import {
	CONFIG_CHANGED_EVENT,
	type Attachment,
	type ModelInfo,
} from '@/lib/agent-ipc/sessions';
import { useDockStore } from '@/features/chat/components/dock/state';
import { onOpenSettings } from '@/lib/settings-bus';
import { toast } from '@/lib/toast';

vi.mock('@/lib/toast', () => ({
	toast: { error: vi.fn(), success: vi.fn(), info: vi.fn() },
}));
beforeEach(() => useAgentStore.setState(useAgentStore.getInitialState(), true));
const requestIdPattern =
	/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const modelButton = () => screen.getByRole('button', { name: /^当前模型:/ });
async function loaded() {
	await screen.findByRole('button', { name: /当前模型: Model A/ });
}

describe('composer model and thinking controls', () => {
	test('a stale restored tier is normalized before it is displayed', async () => {
		mockCommand(
			'agent_session',
			() => ({ ...modelInfo(), active_thinking_level: 'xhigh' }),
			'model_info'
		);
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		expect(modelButton()).toHaveTextContent('Low');
		expect(modelButton()).not.toHaveTextContent(/xhigh/i);
		expect(screen.queryByRole('button', { name: /^思考强度/ })).toBeNull();
	});

	test('draft mode fetches workspace default model info instead of the outgoing session', async () => {
		const calls: unknown[] = [];
		mockCommand(
			'agent_session',
			(args) => {
				calls.push(args);
				const defaults = (args as { payload?: { defaults?: boolean } })?.payload
					?.defaults;
				return defaults
					? { ...modelInfo(), active_model: 'model-a' }
					: { ...modelInfo(), active_model: 'model-b' };
			},
			'model_info'
		);
		const ensure = vi.fn(async () => 2);
		const { rerender } = renderWithProviders(
			<ComposerBar
				view={emptyView()}
				sessionKey="/ws:0"
				onEnsureSession={ensure}
			/>
		);
		await waitFor(() => expect(modelButton()).toHaveTextContent('Model A'));
		expect(calls.at(-1)).toMatchObject({
			op: 'model_info',
			payload: { defaults: true },
		});

		// Config broadcasts use the current draft flag rather than a stale closure.
		window.dispatchEvent(new Event(CONFIG_CHANGED_EVENT));
		await waitFor(() => expect(calls.length).toBe(2));
		expect(calls.at(-1)).toMatchObject({
			op: 'model_info',
			payload: { defaults: true },
		});

		// Switching back to a real session omits `defaults`.
		rerender(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await waitFor(() => expect(modelButton()).toHaveTextContent('Model B'));
		expect((calls.at(-1) as { payload?: unknown })?.payload).toBeUndefined();
	});

	test('a refreshed draft submits the same supported tiers shown in the picker', async () => {
		const user = userEvent.setup();
		let info: ModelInfo = {
			...modelInfo(),
			orch_configured: true,
			models: modelInfo().models.map((item) => ({
				...item,
				supports_fast_mode: true,
			})),
		};
		mockCommand('agent_session', () => info, 'model_info');
		const ensure = vi.fn(async () => null);
		renderWithProviders(
			<ComposerBar
				view={emptyView()}
				sessionKey="/ws:0"
				onEnsureSession={ensure}
			/>
		);
		await loaded();
		await user.click(modelButton());
		await user.click(screen.getByRole('menuitem', { name: /^模型\s*\S/ }));
		await user.click(screen.getByRole('menuitem', { name: /Model B/ }));
		await user.click(screen.getByRole('menuitem', { name: /^思考/ }));
		fireEvent.keyDown(screen.getByRole('slider', { name: '思考等级' }), {
			key: 'End',
		});
		await user.click(screen.getByRole('switch', { name: 'Fast 模式' }));
		await user.click(screen.getByRole('button', { name: '返回' }));
		await user.click(screen.getByRole('switch', { name: '编排器' }));
		expect(modelButton()).toHaveTextContent('编排器');
		await user.keyboard('{Escape}');

		info = {
			...modelInfo(),
			models: modelInfo().models.map((item) => ({
				...item,
				available_levels: ['off', 'medium'],
			})),
		};
		window.dispatchEvent(new Event(CONFIG_CHANGED_EVENT));
		await waitFor(() => expect(modelButton()).toHaveTextContent('Model B'));
		expect(modelButton()).toHaveTextContent('Med');
		expect(screen.queryByRole('img', { name: 'Fast 已开启' })).toBeNull();
		await user.type(screen.getByRole('textbox'), '发送{Enter}');
		expect(ensure).toHaveBeenCalledWith(
			{
				provider: 'test',
				model: 'model-b',
				thinkingLevel: 'medium',
				fastMode: 'off',
				orch: 'off',
			},
			expect.any(Function)
		);
	});

	test('selecting a model matches its tiers and dispatches one atomic model command', async () => {
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		await user.click(modelButton());
		await user.click(screen.getByRole('menuitem', { name: /^模型\s*\S/ }));
		await user.click(screen.getByRole('menuitem', { name: /Model B/ }));
		// Admission alone must not change the displayed deployment.
		expect(modelButton()).toHaveTextContent('Model A');
		mockCommand(
			'agent_session',
			() => ({
				...modelInfo(),
				active_model: 'model-b',
				active_thinking_level: 'medium',
			}),
			'model_info'
		);
		window.dispatchEvent(new Event(CONFIG_CHANGED_EVENT));
		await waitFor(() => expect(modelButton()).toHaveTextContent('Model B'));
		expect(within(modelButton()).getByText('Med').style.color).toBe(
			thinkingTone('medium')
		);
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			cmd: { SetModel: { provider: 'test', model: 'model-b' } },
			target: { root: '/ws', id: 1 },
		});
		expect(
			tauri.invoke.mock.calls.filter(
				([cmd, args]) =>
					cmd === 'agent_cmd' && 'SetThinkingLevel' in (args?.cmd as object)
			)
		).toHaveLength(0);
		// Picking the model returns to 模型与思考 with the menu still open.
		expect(screen.getByText('模型与思考')).toBeInTheDocument();
		await user.click(screen.getByRole('menuitem', { name: /^思考/ }));
		const slider = screen.getByRole('slider', { name: '思考等级' });
		// End is the highest tier this model declares.
		fireEvent.keyDown(slider, { key: 'End' });
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			cmd: { SetThinkingLevel: { level: 'xhigh' } },
			target: { root: '/ws', id: 1 },
		});
	});

	test('orchestrator switch sits above manual model and effort rows and Back returns to it', async () => {
		const user = userEvent.setup();
		mockCommand(
			'agent_session',
			() => ({ ...modelInfo(), orch_configured: true }),
			'model_info'
		);
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		await user.click(modelButton());
		expect(screen.getByRole('switch', { name: '编排器' })).toHaveAttribute(
			'aria-checked',
			'false'
		);
		expect(screen.getAllByRole('menuitem')).toHaveLength(2);
		expect(
			screen.getByRole('menuitem', { name: /^模型\s*\S/ })
		).toHaveTextContent('Model A');
		const thinkingRow = screen.getByRole('menuitem', { name: /^思考/ });
		expect(thinkingRow).toHaveTextContent('Low');

		// 思考 → the stepped control, with the tier's own wording.
		await user.click(thinkingRow);
		const rail = screen.getByRole('slider', { name: '思考等级' });
		// The control names the model and the tier it is sitting on.
		expect(rail).toHaveAttribute(
			'aria-valuetext',
			expect.stringMatching(/Low$/)
		);
		expect(rail).toHaveAttribute('aria-valuemax', '3');

		await user.click(screen.getByRole('button', { name: '返回' }));
		expect(screen.getByRole('switch', { name: '编排器' })).toBeInTheDocument();

		// Keyboard moves one stop at a time.
		await user.click(screen.getByRole('menuitem', { name: /^思考/ }));
		fireEvent.keyDown(screen.getByRole('slider', { name: '思考等级' }), {
			key: 'ArrowRight',
		});
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			cmd: { SetThinkingLevel: { level: 'high' } },
			target: { root: '/ws', id: 1 },
		});
	});

	test('a model without reasoning offers no thinking row target', async () => {
		const user = userEvent.setup();
		const info = modelInfo();
		for (const m of info.models) {
			m.reasoning = false;
			m.available_levels = [];
		}
		mockCommand('agent_session', () => info, 'model_info');
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		await user.click(modelButton());
		const row = screen.getByRole('menuitem', { name: /^思考/ });
		expect(row).toHaveAttribute('data-disabled');
		// Clicking it opens nothing: the session has no tiers to pick from.
		await user.click(row);
		expect(screen.queryByRole('slider', { name: '思考等级' })).toBeNull();
	});

	test('late model info cannot roll a newer configuration refresh back', async () => {
		const old = deferred<ModelInfo>();
		mockCommand('agent_session', () => old.promise, 'model_info');
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await waitFor(() =>
			expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
				op: 'model_info',
			})
		);
		mockCommand(
			'agent_session',
			() => ({
				...modelInfo(),
				active_model: 'model-b',
				active_thinking_level: 'xhigh',
			}),
			'model_info'
		);
		act(() => window.dispatchEvent(new Event(CONFIG_CHANGED_EVENT)));
		await screen.findByRole('button', { name: /当前模型: Model B/ });
		await act(async () => old.resolve(modelInfo()));
		expect(modelButton()).toHaveTextContent('Model B');
		expect(within(modelButton()).getByText('Xhigh').style.color).toBe(
			thinkingTone('xhigh')
		);
	});

	test("same model id from a different provider uses that provider's capabilities", async () => {
		const info = modelInfo();
		info.models.push({
			...info.models[0],
			provider: 'other',
			name: 'Other Model A',
			available_levels: ['off', 'xhigh'],
		});
		mockCommand(
			'agent_session',
			() => ({
				...info,
				active_provider: 'other',
				active_thinking_level: 'high',
			}),
			'model_info'
		);
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await screen.findByRole('button', { name: /当前模型: Other Model A/ });
		expect(modelButton()).toHaveTextContent('Xhigh');
	});
});

describe('composer message lifecycle', () => {
	test('an active task list leaves the prompt free for input', async () => {
		const view = emptyView();
		view.items.push({
			kind: 'tool',
			name: 'todo',
			args: '{}',
			ok: true,
			content: '0/1 done\n[~] #1 review changes',
		});
		const { rerender } = renderWithProviders(
			<ComposerBar view={emptyView()} sessionKey="/ws:1" showTodos={false} />
		);
		await loaded();
		const input = screen.getByRole('textbox');
		await userEvent.setup().type(input, '下一步');
		rerender(<ComposerBar view={view} sessionKey="/ws:1" showTodos={false} />);
		expect(screen.queryByText('任务清单')).toBeNull();
		expect(screen.getByRole('textbox')).toHaveFocus();
		expect(input).toHaveValue('下一步');
	});

	test('a fresh message sends Prompt while streaming messages enqueue', async () => {
		const user = userEvent.setup();
		const view = emptyView();
		const { rerender } = renderWithProviders(
			<ComposerBar view={view} sessionKey="/ws:1" />
		);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '检查代码');
		await user.click(screen.getByRole('button', { name: '发送' }));
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			requestId: expect.stringMatching(requestIdPattern),
			cmd: { Prompt: { text: '检查代码' } },
			target: { root: '/ws', id: 1 },
		});
		expect(input).toHaveValue('');
		rerender(
			<ComposerBar view={{ ...view, streaming: true }} sessionKey="/ws:1" />
		);
		await user.type(input, '完成后继续');
		await user.click(screen.getByRole('button', { name: '排队发送' }));
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			requestId: expect.stringMatching(requestIdPattern),
			cmd: { Enqueue: { text: '完成后继续' } },
			target: { root: '/ws', id: 1 },
		});
		await user.click(screen.getByRole('button', { name: '中断回复' }));
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			cmd: 'Cancel',
			target: { root: '/ws', id: 1 },
		});
	});

	test('a paused conversation keeps its draft until the user sends after reconnecting', async () => {
		const user = userEvent.setup();
		const view = emptyView();
		const blocked = vi.fn();
		const { rerender } = renderWithProviders(
			<ComposerBar view={view} sessionKey="/ws:1" onSendBlocked={blocked} />
		);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '继续检查{Enter}');
		expect(input).toHaveValue('继续检查');
		expect(blocked).toHaveBeenCalledOnce();
		await user.click(screen.getByRole('button', { name: '发送' }));
		expect(blocked).toHaveBeenCalledTimes(2);
		expect(input).toHaveValue('继续检查');
		rerender(<ComposerBar view={view} sessionKey="/ws:1" />);
		expect(tauri.invoke.mock.calls.some(([name]) => name === 'agent_cmd')).toBe(
			false
		);
		await user.click(screen.getByRole('button', { name: '发送' }));
		expect(input).toHaveValue('');
	});

	test('editor and reconnect guards preserve attachments and still run local commands', async () => {
		const user = userEvent.setup();
		const view = emptyView();
		const blocked = vi.fn();
		const { rerender } = renderWithProviders(
			<ComposerBar view={view} sessionKey="/ws:1" onSendBlocked={blocked} />
		);
		await loaded();
		const input = screen.getByRole('textbox');
		const heard: string[] = [];
		const off = onOpenSettings((page) => heard.push(page));
		await user.type(input, '/skills{Escape}{Enter}');
		off();
		expect(heard).toEqual(['skills']);
		expect(blocked).not.toHaveBeenCalled();
		const file = { path: '/ws/draft.png', name: 'draft.png', kind: 'image' };
		mockCommand('agent_session', () => file, 'read_attachment');
		await user.type(input, '保留草稿');
		await user.paste(file.path);
		expect(await screen.findByText(file.name)).toBeInTheDocument();
		await user.keyboard('{Enter}');
		expect(blocked).toHaveBeenCalledOnce();
		rerender(<ComposerBar view={view} sessionKey="/ws:1" />);
		expect(input).toHaveValue('保留草稿');
		expect(screen.getByText(file.name)).toBeInTheDocument();
		expect(tauri.invoke.mock.calls.some(([name]) => name === 'agent_cmd')).toBe(
			false
		);
	});

	test('a rejected send restores the draft and reports failure', async () => {
		const user = userEvent.setup();
		vi.spyOn(console, 'error').mockImplementation(() => {});
		mockCommand('agent_cmd', () => {
			throw '会话已关闭';
		});
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		await user.type(screen.getByRole('textbox'), '保留这个问题');
		await user.click(screen.getByRole('button', { name: '发送' }));
		await waitFor(() =>
			expect(screen.getByRole('textbox')).toHaveValue('保留这个问题')
		);
		expect(toast.error).toHaveBeenCalledWith('发送失败：会话已关闭');
	});

	test('a late send rejection restores text and attachments to its original session', async () => {
		const user = userEvent.setup();
		vi.spyOn(console, 'error').mockImplementation(() => {});
		const pending = deferred<never>();
		mockCommand('agent_cmd', () => pending.promise);
		const file = { path: '/ws/memo.png', name: 'memo.png', kind: 'image' };
		mockCommand('agent_session', () => file, 'read_attachment');
		const bar = (key: string) => (
			<ComposerBar view={emptyView()} sessionKey={key} />
		);
		const { rerender } = renderWithProviders(bar('/ws:1'));
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '草稿');
		await user.paste(file.path);
		await screen.findByText(file.name);
		await user.keyboard('{Enter}');
		rerender(bar('/other:1'));
		await act(async () => pending.reject(new Error('offline')));
		expect(input).toHaveValue('');
		expect(screen.queryByText(file.name)).toBeNull();
		rerender(bar('/ws:1'));
		expect(input).toHaveValue('草稿');
		expect(screen.getByText(file.name)).toBeVisible();
		expect(
			tauri.invoke.mock.calls.filter(([name]) => name === 'agent_cmd')
		).toHaveLength(1);
	});

	test.each(['/other:0', '/ws:0'])(
		'a blocked first send during navigation to %s keeps read-only and attachments on the original draft',
		async (nextKey) => {
			const user = userEvent.setup();
			const pending = deferred<null>();
			const ensure = vi.fn(() => pending.promise);
			const file = { path: '/ws/memo.png', name: 'memo.png', kind: 'image' };
			mockCommand('agent_session', () => file, 'read_attachment');
			mockCommand(
				'agent_session',
				() => ({ ...modelInfo(), permission_modes: ['default', 'readOnly'] }),
				'model_info'
			);
			const bar = (key: string, draft = true) => (
				<ComposerBar
					view={emptyView()}
					sessionKey={key}
					onEnsureSession={draft ? ensure : undefined}
				/>
			);
			const { rerender } = renderWithProviders(bar('/ws:0'));
			await loaded();
			const input = screen.getByRole('textbox');
			const permission = () => screen.getByRole('button', { name: /权限模式/ });
			await user.click(permission());
			await user.click(screen.getByRole('menuitem', { name: /^只读/ }));
			await user.type(input, '只查看');
			await user.paste(file.path);
			await screen.findByText(file.name);
			await user.keyboard('{Enter}');
			expect(ensure).toHaveBeenCalledWith(
				{ permissionMode: 'readOnly' },
				expect.any(Function)
			);

			// Navigation can leave draft mode before the next session key lands.
			rerender(bar(nextKey, nextKey !== '/ws:0'));
			await act(async () => pending.resolve(null));
			expect(input).toHaveValue('');
			expect(screen.queryByText(file.name)).toBeNull();
			rerender(bar('/other:0'));
			await waitFor(() => expect(permission()).toHaveTextContent('默认'));
			expect(input).toHaveValue('');
			expect(screen.queryByText(file.name)).toBeNull();

			rerender(bar('/ws:0'));
			expect(input).toHaveValue('只查看');
			expect(screen.getByText(file.name)).toBeVisible();
			await waitFor(() => expect(permission()).toHaveTextContent('只读'));
			await user.click(screen.getByRole('button', { name: '发送' }));
			expect(ensure).toHaveBeenNthCalledWith(
				2,
				{ permissionMode: 'readOnly' },
				expect.any(Function)
			);
		}
	);

	test('a late first-send failure cannot overwrite a newer read-only choice', async () => {
		const user = userEvent.setup();
		const pending = deferred<null>();
		const ensure = vi.fn(() => pending.promise);
		mockCommand(
			'agent_session',
			() => ({
				...modelInfo(),
				permission_modes: ['default', 'readOnly', 'auto'],
			}),
			'model_info'
		);
		const bar = (key: string) => (
			<ComposerBar
				view={emptyView()}
				sessionKey={key}
				onEnsureSession={ensure}
			/>
		);
		const { rerender } = renderWithProviders(bar('/ws:0'));
		await loaded();
		const permission = () => screen.getByRole('button', { name: /权限模式/ });
		await user.click(permission());
		await user.click(screen.getByRole('menuitem', { name: /^自动/ }));
		await user.type(screen.getByRole('textbox'), '查看文件{Enter}');
		expect(ensure).toHaveBeenCalledWith(
			{ permissionMode: 'auto' },
			expect.any(Function)
		);
		rerender(bar('/other:0'));
		await waitFor(() => expect(permission()).toHaveTextContent('默认'));
		rerender(bar('/ws:0'));
		await user.click(permission());
		await user.click(screen.getByRole('menuitem', { name: /^只读/ }));
		await act(async () => pending.resolve(null));
		expect(screen.getByRole('textbox')).toHaveValue('查看文件');
		expect(permission()).toHaveTextContent('只读');
		await user.click(screen.getByRole('button', { name: '发送' }));
		expect(ensure).toHaveBeenNthCalledWith(
			2,
			{ permissionMode: 'readOnly' },
			expect.any(Function)
		);
	});

	test('a promoted steer waits on its own row until the host echoes it', async () => {
		const user = userEvent.setup();
		const seeded = {
			...emptyView(),
			streaming: true,
			queuedPrompts: ['先别改 config'],
		};
		useAgentStore.setState({ workspaceRoot: '/ws', activeId: 1 });
		useAgentStore.getState().loadView('/ws', 1, seeded);
		// The view prop normally comes from the store, so the click's own write
		// has to reach the composer the same way.
		const Live = () => {
			const live = useAgentStore((s) => s.views.get('/ws:1'));
			return <ComposerBar view={live ?? seeded} sessionKey="/ws:1" />;
		};
		renderWithProviders(<Live />);
		await loaded();
		await user.click(screen.getByRole('button', { name: '立即发送' }));
		expect(await screen.findByText('等待插入')).toBeInTheDocument();
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			requestId: expect.stringMatching(requestIdPattern),
			cmd: { PromoteQueued: { expected: ['先别改 config'], index: 0 } },
			target: { root: '/ws', id: 1 },
		});
		// The host echoes the emptied queue: the panel must stay up for the
		// pending row alone, not fold away with the last queued draft.
		act(() => {
			useAgentStore.setState((s) => {
				const views = new Map(s.views);
				const v = views.get('/ws:1')!;
				views.set('/ws:1', applyEvents(v, [{ QueuedPrompts: { items: [] } }]));
				return { views };
			});
		});
		expect(screen.queryByText('排队消息')).not.toBeInTheDocument();
		expect(screen.getByText('等待插入')).toBeInTheDocument();
	});

	test('reasoning updates preserve the draft while queue and approval state still update', async () => {
		const user = userEvent.setup();
		let view = applyEvents(emptyView(), [
			{ UserPrompt: '分析' },
			{ StateChanged: 'Reasoning' },
			{ ReasoningDelta: { text: '推导', parent: null } },
		]);
		const { rerender } = renderWithProviders(
			<ComposerBar view={view} sessionKey="/ws:1" />
		);
		await loaded();
		await user.type(screen.getByRole('textbox'), '正在编辑的跟进');
		view = applyEvents(view, [
			{ ReasoningDelta: { text: '更多推导', parent: null } },
		]);
		rerender(<ComposerBar view={view} sessionKey="/ws:1" />);
		expect(screen.getByRole('textbox')).toHaveValue('正在编辑的跟进');
		view = applyEvents(view, [
			{ QueuedPrompts: { items: ['排队的消息'] } },
			{ ToolCallStarted: { name: 'fuzzy_patch', args_preview: 'a.ts' } },
			{
				StateChanged: {
					AwaitingToolConfirmation: {
						tool_name: 'fuzzy_patch',
						diff_summary: 'patch preview',
					},
				},
			},
			{
				ApprovalRequested: {
					request_id: 12,
					tool_name: 'fuzzy_patch',
					diff: 'patch preview',
					fuzzy: false,
				},
			},
		]);
		rerender(<ComposerBar view={view} sessionKey="/ws:1" />);
		expect(screen.getByText('排队的消息')).toBeInTheDocument();
		await user.click(screen.getByRole('button', { name: '允许' }));
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			cmd: { ToolDecision: { request_id: 12, approved: true } },
			target: { root: '/ws', id: 1 },
		});
		expect(screen.getByRole('textbox')).toHaveValue('正在编辑的跟进');
	});

	test.each([
		['launch', 'launch "TextEdit"'],
		['type', 'type "hello"'],
		['left_click', 'left_click (10, 12)'],
	])('desktop approval shows the complete %s action', (action, diff) => {
		const view = applyEvents(emptyView(), [
			{ ToolCallStarted: { name: 'computer', args_preview: action } },
			{
				StateChanged: {
					AwaitingToolConfirmation: {
						tool_name: 'computer',
						diff_summary: diff,
					},
				},
			},
			{
				ApprovalRequested: {
					request_id: 13,
					tool_name: 'computer',
					diff,
					fuzzy: false,
				},
			},
		]);
		renderWithProviders(<ComposerBar view={view} sessionKey="/ws:1" />);
		expect(screen.getByRole('dialog')).toHaveTextContent(diff);
	});

	test('a pending question dispatches the chosen answer', async () => {
		const user = userEvent.setup();
		const view = applyEvents(emptyView(), [
			{
				QuestionAsked: {
					request_id: 4,
					question: '选择范围',
					options: [{ label: '当前项目' }],
				},
			},
		]);
		renderWithProviders(<ComposerBar view={view} sessionKey="/ws:1" />);
		await loaded();
		await user.click(screen.getByRole('button', { name: /当前项目/ }));
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			cmd: { AnswerQuestion: { request_id: 4, answer: '当前项目' } },
			target: { root: '/ws', id: 1 },
		});
		expect(screen.queryByText('选择范围')).not.toBeInTheDocument();
	});

	test('an approved card leaves at once and cannot be answered twice', async () => {
		const user = userEvent.setup();
		const asked = applyEvents(emptyView(), [
			{ UserPrompt: '改文件' },
			{ ToolCallStarted: { name: 'fuzzy_patch', args_preview: 'a.ts' } },
			{
				StateChanged: {
					AwaitingToolConfirmation: {
						tool_name: 'fuzzy_patch',
						diff_summary: 'patch preview',
					},
				},
			},
			{
				ApprovalRequested: {
					request_id: 21,
					tool_name: 'fuzzy_patch',
					diff: 'patch preview',
					fuzzy: false,
				},
			},
		]);
		const { rerender } = renderWithProviders(
			<ComposerBar view={asked} sessionKey="/ws:1" />
		);
		await loaded();
		expect(pendingApprovalOf(asked)?.requestId).toBe(21);
		const allow = screen.getByRole('button', { name: '允许' });
		await user.click(allow);
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			cmd: { ToolDecision: { request_id: 21, approved: true } },
			target: { root: '/ws', id: 1 },
		});
		// A second click on the still-mounted button cannot send the verdict
		// again — a duplicate would overwrite the first one in the engine's slot.
		await user.click(allow);
		expect(
			tauri.invoke.mock.calls.filter(
				([cmd, args]) =>
					cmd === 'agent_cmd' &&
					'ToolDecision' in ((args as { cmd?: object })?.cmd ?? {})
			)
		).toHaveLength(1);

		// The kernel answers a verdict by entering the tool, not by echoing it
		// back — the strip must not sit there offering a second click.
		rerender(
			<ComposerBar
				view={applyEvents(asked, [
					{ StateChanged: { ExecutingTool: { tool_name: 'fuzzy_patch' } } },
				])}
				sessionKey="/ws:1"
			/>
		);
		expect(
			screen.queryByRole('button', { name: '允许' })
		).not.toBeInTheDocument();
	});

	test.each([
		['拒绝', { ToolDecision: { request_id: 22, approved: false } }],
		['仅本次允许', { ToolDecision: { request_id: 22, approved: true } }],
		[
			'本轮允许',
			{ ApproveSessionTool: { request_id: 22, tool_name: 'computer' } },
		],
	] as const)(
		'computer control keeps the original %s action',
		async (label, cmd) => {
			const view = applyEvents(emptyView(), [
				{ UserPrompt: '/computer test' },
				{ ToolCallStarted: { name: 'computer', args_preview: 'wait' } },
				{
					ApprovalRequested: {
						request_id: 22,
						tool_name: 'computer',
						diff: 'wait',
						fuzzy: false,
					},
				},
			]);
			renderWithProviders(<ComposerBar view={view} sessionKey="/ws:1" />);
			const dialog = await screen.findByRole('dialog', {
				name: '允许使用计算机控制?',
			});
			await userEvent.click(
				within(dialog).getByRole('button', { name: label })
			);
			expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
				cmd,
				target: { root: '/ws', id: 1 },
			});
			expect(
				tauri.invoke.mock.calls.some(([name]) => name === 'managed_device')
			).toBe(false);
		}
	);

	const awaitingBash = () =>
		applyEvents(emptyView(), [
			{ UserPrompt: '跑脚本' },
			{ ToolCallStarted: { name: 'bash', args_preview: 'cargo test' } },
			{
				StateChanged: {
					AwaitingToolConfirmation: {
						tool_name: 'bash',
						diff_summary: 'cargo test',
					},
				},
			},
			{
				ApprovalRequested: {
					request_id: 31,
					reason: 'critical',
					tool_name: 'bash',
					diff: '',
					fuzzy: false,
				},
			},
		]);

	test('mode menus show compact labels without subtitle descriptions', async () => {
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();

		await user.click(screen.getByRole('button', { name: /权限模式/ }));
		const activeMode = screen.getByRole('menuitem', { name: '默认' });
		expect(activeMode).toHaveAttribute('aria-current', 'true');
		expect(
			screen.getByRole('menuitem', { name: '接受编辑' })
		).toBeInTheDocument();
		expect(screen.getByRole('menuitem', { name: '自动' })).toBeInTheDocument();
		expect(
			screen.getByRole('menuitem', { name: '不询问' })
		).toBeInTheDocument();
		expect(
			screen.getByRole('menuitem', { name: '完全访问' })
		).toBeInTheDocument();
		expect(screen.queryByText(/自动应用常规编辑/)).toBeNull();
		expect(screen.queryByText(/自动执行常规操作/)).toBeNull();
		expect(screen.queryByText(/自动批准授权范围内的工具调用/)).toBeNull();
		await user.hover(activeMode);
		expect(activeMode).toHaveFocus();
		await user.keyboard('{ArrowRight}');
		expect(screen.getByRole('menuitem', { name: '接受编辑' })).toHaveFocus();
		expect(await screen.findByRole('tooltip')).toHaveTextContent(
			'自动应用常规编辑'
		);
		expect(
			within(screen.getByRole('menu')).queryByText(/自动应用常规编辑/)
		).toBeNull();
		await user.keyboard('{Escape}');

		await user.keyboard('{Escape}');
		await user.click(screen.getByRole('button', { name: /代理模式/ }));
		expect(screen.getByRole('menuitem', { name: '构建' })).toBeInTheDocument();
		expect(screen.getByRole('menuitem', { name: '计划' })).toBeInTheDocument();
		expect(screen.getByRole('menuitem', { name: '目标' })).toBeInTheDocument();
		expect(screen.queryByText(/完整工具集/)).toBeNull();
		expect(screen.queryByText(/只读分析/)).toBeNull();
	});

	test('read-only appears only when supported and sends its own mode', async () => {
		const user = userEvent.setup();
		mockCommand(
			'agent_session',
			() => ({ ...modelInfo(), permission_modes: ['default', 'readOnly'] }),
			'model_info'
		);
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		await user.click(screen.getByRole('button', { name: /权限模式/ }));
		expect(screen.queryByRole('menuitem', { name: /^自动/ })).toBeNull();
		await user.click(screen.getByRole('menuitem', { name: /^只读/ }));
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			cmd: { SetPermissionMode: { mode: 'readOnly' } },
			target: { root: '/ws', id: 1 },
		});
	});

	test.each(['auto', 'bypassPermissions'])(
		'switching to %s never submits a pending verdict',
		async (mode) => {
			const user = userEvent.setup();
			renderWithProviders(
				<ComposerBar view={awaitingBash()} sessionKey="/ws:1" />
			);
			await loaded();
			expect(screen.getByText('高风险操作')).toBeInTheDocument();
			await user.click(screen.getByRole('button', { name: /权限模式/ }));
			await user.click(
				screen.getByRole('menuitem', {
					name: mode === 'auto' ? /^自动/ : /跳过权限|完全访问/,
				})
			);
			const commands = tauri.invoke.mock.calls
				.filter(([cmd]) => cmd === 'agent_cmd')
				.map(([, args]) => args?.cmd);
			expect(commands).toEqual([{ SetPermissionMode: { mode } }]);
			expect(screen.getByRole('button', { name: '允许' })).toBeInTheDocument();
		}
	);

	test('a delivered approval stays answered however long its events take', async () => {
		// The reported bug: the shell delivered the verdict and the script ran,
		// but the state change trailed behind a busy event path, and a timer on
		// the stream declared the approval failed and put the card back.
		renderWithProviders(
			<ComposerBar view={awaitingBash()} sessionKey="/ws:1" />
		);
		await loaded();
		vi.useFakeTimers();
		try {
			await act(async () => {
				fireEvent.click(screen.getByRole('button', { name: '允许' }));
			});
			await act(async () => {
				await vi.advanceTimersByTimeAsync(10_000);
			});
			expect(toast.error).not.toHaveBeenCalled();
			expect(
				screen.queryByRole('button', { name: '允许' })
			).not.toBeInTheDocument();
		} finally {
			vi.useRealTimers();
		}
	});

	test('a verdict the shell could not deliver brings the card back with the reason', async () => {
		const user = userEvent.setup();
		vi.spyOn(console, 'error').mockImplementation(() => {});
		mockCommand('agent_cmd', () => {
			throw '审批 #31 没有送达，当前没有等待中的审批';
		});
		renderWithProviders(
			<ComposerBar view={awaitingBash()} sessionKey="/ws:1" />
		);
		await loaded();
		await user.click(screen.getByRole('button', { name: '允许' }));
		await waitFor(() =>
			expect(toast.error).toHaveBeenCalledWith(
				'审批 #31 没有送达，当前没有等待中的审批'
			)
		);
		expect(screen.getByRole('button', { name: '允许' })).toBeInTheDocument();
	});
});

describe('composer IME keyboard handling', () => {
	const imeEvents = [
		{ label: 'active composition', isComposing: true, keyCode: 13 },
		{
			label: 'WebKit compositionend before keydown',
			isComposing: false,
			keyCode: 229,
		},
	];
	const commands = () =>
		tauri.invoke.mock.calls.filter(([command]) => command === 'agent_cmd');
	const confirmIme = (
		input: HTMLElement,
		event: (typeof imeEvents)[number],
		key = 'Enter'
	) => {
		fireEvent.compositionStart(input);
		// macOS WebKit can end composition before delivering its final keydown.
		if (!event.isComposing) fireEvent.compositionEnd(input);
		const unhandled = fireEvent.keyDown(input, {
			key,
			isComposing: event.isComposing,
			keyCode: event.keyCode,
		});
		if (event.isComposing) fireEvent.compositionEnd(input);
		return unhandled;
	};

	test.each(
		imeEvents.flatMap((event) =>
			[false, true].map((streaming) => ({ ...event, streaming }))
		)
	)(
		'$label does not send or enqueue while streaming=$streaming and preserves the draft',
		async (event) => {
			renderWithProviders(
				<ComposerBar
					view={{ ...emptyView(), streaming: event.streaming }}
					sessionKey="/ws:1"
				/>
			);
			await loaded();
			const input = screen.getByRole('textbox');
			fireEvent.change(input, { target: { value: '确认中文草稿' } });
			const unhandled = confirmIme(input, event);
			expect(commands()).toHaveLength(0);
			expect(input).toHaveValue('确认中文草稿');
			expect(unhandled).toBe(true); // Do not prevent the input method's default behavior.

			fireEvent.keyDown(input, {
				key: 'Enter',
				isComposing: false,
				keyCode: 13,
			});
			const payload = { text: '确认中文草稿' };
			expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
				requestId: expect.stringMatching(requestIdPattern),
				cmd: event.streaming ? { Enqueue: payload } : { Prompt: payload },
				target: { root: '/ws', id: 1 },
			});
			expect(commands()).toHaveLength(1);
			expect(input).toHaveValue('');
		}
	);

	test('Shift+Enter inserts a newline instead of sending', async () => {
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '第一行');
		await user.keyboard('{Shift>}{Enter}{/Shift}');
		expect(input).toHaveValue('第一行\n');
		expect(commands()).toHaveLength(0);
	});

	test.each(
		imeEvents.flatMap((event) =>
			['Enter', 'Tab'].map((acceptKey) => ({ ...event, acceptKey }))
		)
	)(
		'$label leaves mention candidates alone, then ordinary $acceptKey accepts',
		async (event) => {
			mockCommand(
				'agent_session',
				() => [
					{
						name: 'review',
						qualified: 'demo:review',
						pluginId: 'demo',
						action: 'prompt:review',
						description: '代码评审',
					},
				],
				'plugin_commands'
			);
			const user = userEvent.setup();
			renderWithProviders(
				<ComposerBar view={emptyView()} sessionKey="/ws:1" />
			);
			await loaded();
			const input = screen.getByRole('textbox');
			await user.type(input, '/rev');
			const candidate = await screen.findByRole('option', {
				name: /^\/demo:review/,
			});
			const unhandled = confirmIme(input, event);
			expect(input).toHaveValue('/rev');
			expect(candidate).toBeInTheDocument();
			expect(unhandled).toBe(true);
			expect(commands()).toHaveLength(0);

			fireEvent.keyDown(input, {
				key: event.acceptKey,
				keyCode: event.acceptKey === 'Enter' ? 13 : 9,
			});
			expect(
				document.querySelector('[data-composer-token="/demo:review"]')
			).toBeInTheDocument();
			expect(input).toHaveValue('');
			expect(screen.queryByRole('listbox')).not.toBeInTheDocument();
			expect(commands()).toHaveLength(0);
		}
	);

	test.each(imeEvents)(
		'$label does not navigate or dismiss mentions',
		async (event) => {
			mockCommand(
				'agent_session',
				() => [
					{
						name: 'one',
						qualified: 'demo:one',
						pluginId: 'demo',
						action: 'prompt:one',
						description: '命令一',
					},
					{
						name: 'two',
						qualified: 'demo:two',
						pluginId: 'demo',
						action: 'prompt:two',
						description: '命令二',
					},
				],
				'plugin_commands'
			);
			const user = userEvent.setup();
			renderWithProviders(
				<ComposerBar view={emptyView()} sessionKey="/ws:1" />
			);
			await loaded();
			const input = screen.getByRole('textbox');
			await user.type(input, '/');
			const options = await screen.findAllByRole('option');
			expect(options[0]).toHaveAttribute('aria-selected', 'true');
			for (const key of ['ArrowDown', 'ArrowUp', 'Escape', 'Tab']) {
				expect(confirmIme(input, event, key)).toBe(true);
				expect(input).toHaveValue('/');
				expect(options[0]).toHaveAttribute('aria-selected', 'true');
				expect(screen.getByRole('listbox')).toBeInTheDocument();
			}
			fireEvent.keyDown(input, { key: 'ArrowDown' });
			expect(options[1]).toHaveAttribute('aria-selected', 'true');
			fireEvent.keyDown(input, { key: 'ArrowUp' });
			expect(options[0]).toHaveAttribute('aria-selected', 'true');
			fireEvent.keyDown(input, { key: 'Escape' });
			expect(screen.queryByRole('listbox')).not.toBeInTheDocument();
			expect(input).toHaveValue('/');
			expect(commands()).toHaveLength(0);
		}
	);

	test.each(imeEvents)(
		'$label does not submit a custom answer, then ordinary Enter replies',
		async (event) => {
			const view = applyEvents(emptyView(), [
				{ QuestionAsked: { request_id: 4, question: '选择范围', options: [] } },
			]);
			renderWithProviders(<ComposerBar view={view} sessionKey="/ws:1" />);
			await loaded();
			const input = screen.getByPlaceholderText('自定义回答…');
			fireEvent.change(input, { target: { value: '当前项目' } });
			const unhandled = confirmIme(input, event);
			expect(commands()).toHaveLength(0);
			expect(input).toHaveValue('当前项目');
			expect(screen.getByText('选择范围')).toBeInTheDocument();
			expect(unhandled).toBe(true);

			fireEvent.keyDown(input, {
				key: 'Enter',
				isComposing: false,
				keyCode: 13,
			});
			expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
				cmd: { AnswerQuestion: { request_id: 4, answer: '当前项目' } },
				target: { root: '/ws', id: 1 },
			});
			expect(commands()).toHaveLength(1);
			expect(screen.queryByText('选择范围')).not.toBeInTheDocument();
		}
	);
});

describe('composer model picker sections', () => {
	test('models are grouped under their provider, sections in alphabetical order', async () => {
		const user = userEvent.setup();
		const info = modelInfo();
		// Providers come out of a backend map, so the picker imposes the order.
		info.models.push(
			{ provider: 'zeta', model: 'z-1', name: 'Zeta One' },
			{ provider: 'alpha', model: 'a-1', name: 'Alpha One' }
		);
		mockCommand('agent_session', () => info, 'model_info');
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		await user.click(modelButton());
		await user.click(screen.getByRole('menuitem', { name: /^模型\s*\S/ }));
		const menu = (await screen.findAllByRole('menu')).at(-1)!;
		// `getAllBy*` returns document order, which is exactly what is under test.
		const inMenu = (text: RegExp) =>
			screen
				.getAllByText(text)
				.filter((el) => menu.contains(el))
				.map((el) => el.textContent);
		expect(inMenu(/^(alpha|test|zeta)$/)).toEqual(['alpha', 'test', 'zeta']);
		expect(inMenu(/^(Alpha One|Model A|Model B|Zeta One)$/)).toEqual([
			'Alpha One',
			'Model A',
			'Model B',
			'Zeta One',
		]);
	});
});

describe('slash command panel', () => {
	const sent = () =>
		tauri.invoke.mock.calls.filter(([cmd]) => cmd === 'agent_cmd');

	test('late plugin results cannot displace a selected skill or reopen a switched session', async () => {
		const user = userEvent.setup();
		const plugins = deferred<unknown[]>();
		mockCommand('agent_session', () => plugins.promise, 'plugin_commands');
		mockCommand(
			'agent_session',
			() => [{ name: 'zeta', path: 'demo', description: 'custom skill' }],
			'list_skills'
		);
		const { rerender } = renderWithProviders(
			<ComposerBar view={emptyView()} sessionKey="/ws:1" />
		);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/');
		await screen.findByText('$zeta');
		for (let i = 0; i < 8; i++) await user.keyboard('{ArrowDown}');
		expect(screen.getByRole('option', { selected: true })).toHaveTextContent(
			'$zeta'
		);
		await act(async () =>
			plugins.resolve([
				{
					pluginId: 'p',
					name: 'demo',
					qualified: 'p:demo',
					action: 'prompt:test',
					description: 'plugin',
				},
			])
		);
		expect(screen.getByRole('option', { selected: true })).toHaveTextContent(
			'$zeta'
		);
		rerender(<ComposerBar view={emptyView()} sessionKey="/ws:2" />);
		expect(screen.queryByRole('listbox')).toBeNull();
	});

	test('an empty diff leaves the current dock alone', async () => {
		const user = userEvent.setup();
		useDockStore.setState({ open: false, tab: 'artifacts' });
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		await user.type(screen.getByRole('textbox'), '/diff{Enter}');
		expect(useDockStore.getState()).toMatchObject({
			open: false,
			tab: 'artifacts',
		});
		expect(toast.info).toHaveBeenCalledWith('当前没有可查看的改动');
		expect(sent()).toHaveLength(0);
	});

	test.each(['/clear', '/undo'])(
		'confirms %s once and preserves a cancelled draft',
		async (command) => {
			const user = userEvent.setup();
			renderWithProviders(
				<ComposerBar view={emptyView()} sessionKey="/ws:1" />
			);
			await loaded();
			const input = screen.getByRole('textbox');
			await user.type(input, `${command} {Enter}`);
			expect(screen.getByRole('dialog')).toBeVisible();
			expect(sent()).toHaveLength(0);
			await user.keyboard('{Escape}');
			expect(
				document.querySelector(`[data-composer-token="${command}"]`)
			).toBeInTheDocument();
			expect(input).toHaveValue('');
			await user.click(screen.getByRole('button', { name: '发送' }));
			await user.click(
				screen.getByRole('button', {
					name: command === '/clear' ? '清空' : '撤销',
				})
			);
			expect(sent()).toHaveLength(1);
			expect(sent()[0][1]).toMatchObject({
				cmd: { Prompt: { text: command } },
				target: { root: '/ws', id: 1 },
			});
		}
	);

	test('rejects extra text and malformed commands before clearing the draft', async () => {
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		const cases = [
			['/undo how', '/undo', 'how'],
			['/clear example', '/clear', 'example'],
			['/model missing', '/model', 'missing'],
			['/diff HEAD', '/diff', 'HEAD'],
			['/remember ', '/remember', ''],
		] as const;
		for (const [text, token, rest] of cases) {
			const remove = document.querySelector<HTMLButtonElement>(
				'[data-composer-token] button'
			);
			if (remove) await user.click(remove);
			await user.clear(input);
			await user.type(input, text + '{Enter}');
			expect(
				document.querySelector(`[data-composer-token="${token}"]`)
			).toBeInTheDocument();
			expect(input).toHaveValue(rest);
		}
		expect(sent()).toHaveLength(0);
		expect(toast.error).toHaveBeenCalledTimes(5);
	});

	test('retains skill and plugin identity even when names collide', async () => {
		mockCommand(
			'agent_session',
			() => [{ name: 'clear', description: 'custom skill', path: 'demo' }],
			'list_skills'
		);
		mockCommand(
			'agent_session',
			() => [
				{
					name: 'clear',
					qualified: 'hidden:clear',
					pluginId: 'hidden',
					action: 'tool:run',
					description: 'hidden',
				},
				{
					name: 'clear',
					qualified: 'demo:clear',
					pluginId: 'demo',
					action: 'prompt:review',
					description: 'visible',
				},
			],
			'plugin_commands'
		);
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/cl');
		await user.click(
			await screen.findByRole('option', { name: /custom skill/ })
		);
		expect(
			document.querySelector('[data-composer-token="$clear"]')
		).toBeInTheDocument();
		expect(input).toHaveValue('');
		await user.click(screen.getByRole('button', { name: '移除 clear' }));
		await user.type(input, '/cl');
		await user.click(await screen.findByRole('option', { name: /visible/ }));
		expect(
			document.querySelector('[data-composer-token="/demo:clear"]')
		).toBeInTheDocument();
		expect(input).toHaveValue('');
		await user.click(screen.getByRole('button', { name: '移除 /demo:clear' }));
		await user.type(input, '请使用 /cl');
		expect(screen.queryByRole('option', { name: /^\/clear/ })).toBeNull();
		await user.keyboard('{Tab}');
		expect(input).toHaveValue('请使用 $clear ');
	});

	test.each([
		['会议', 'meeting-brief:brief', '会议纪要', undefined],
		['brief', 'meeting-brief:brief', '会议纪要', '会议纪要'],
		['巡检', 'inspect:check', '仓库巡检', '仓库巡检'],
	])(
		'slash search %s shows the plugin name and sends its qualified command',
		async (query, qualified, label, pluginName) => {
			const [pluginId, name] = qualified.split(':');
			mockCommand(
				'agent_session',
				() => [
					{
						name,
						pluginId,
						qualified,
						pluginName,
						description: '整理结果',
						action: 'prompt:review',
					},
				],
				'plugin_commands'
			);
			const user = userEvent.setup();
			renderWithProviders(
				<ComposerBar view={emptyView()} sessionKey="/ws:1" />
			);
			await loaded();
			await user.type(screen.getByRole('textbox'), '/' + query);
			const option = await screen.findByRole('option', {
				name: new RegExp(label),
			});
			expect(option).not.toHaveTextContent(pluginId);
			await user.click(option);
			expect(document.querySelector('[data-composer-token]')).toHaveTextContent(
				label
			);
			await user.keyboard('执行{Enter}');
			expect(sent()[0]?.[1]).toMatchObject({
				cmd: { Prompt: { text: '/' + qualified + ' 执行' } },
			});
		}
	);

	test('file lookup owns @ until the current query resolves, even with a fast plugin response', async () => {
		const user = userEvent.setup();
		const first = deferred<unknown[]>(),
			current = deferred<unknown[]>();
		mockCommand(
			'agent_session',
			(args) =>
				(args?.payload as { query: string }).query
					? current.promise
					: first.promise,
			'list_files'
		);
		mockCommand(
			'agent_session',
			() => [{ id: 'demo', name: 'Demo', tools: true, commands: [] }],
			'plugin_mentions'
		);
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '@');
		const loading = screen.getByRole('status', { busy: true });
		expect(loading.textContent).toBe('');
		expect(loading.querySelectorAll('[aria-hidden="true"] > div')).toHaveLength(
			3
		);
		await user.keyboard('d');
		await act(async () => first.resolve([{ name: 'old', path: 'old' }]));
		expect(screen.queryByRole('option')).toBeNull();
		expect(screen.queryByText('无匹配项')).toBeNull();
		await user.keyboard('{Enter}{Tab}');
		expect(input).toHaveValue('@d');
		expect(sent()).toHaveLength(0);
		await act(async () =>
			current.resolve([{ name: 'demo.rs', path: 'demo.rs' }])
		);
		expect(screen.getByRole('option', { selected: true })).toHaveTextContent(
			'demo.rs'
		);
		await user.keyboard('{Enter}');
		expect(input).toHaveValue('@demo.rs ');
	});

	test('bare @ lists only files and distinguishes an empty result from a failure', async () => {
		const user = userEvent.setup();
		mockCommand(
			'agent_session',
			(args) => {
				if ((args?.payload as { query: string }).query) throw Error('offline');
				return [];
			},
			'list_files'
		);
		mockCommand(
			'agent_session',
			() => [{ id: 'demo', name: 'Demo', tools: true, commands: [] }],
			'plugin_mentions'
		);
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		await user.type(screen.getByRole('textbox'), '@');
		expect(await screen.findByText('无匹配项')).toBeInTheDocument();
		expect(screen.queryByText('插件')).toBeNull();
		await user.keyboard('d');
		expect(await screen.findByText('文件加载失败')).toBeInTheDocument();
		await user.keyboard('{Escape}');
		expect(screen.queryByText('文件加载失败')).toBeNull();
	});

	test('keeps file references alongside enabled plugins and inserts their typed references', async () => {
		mockCommand(
			'agent_session',
			() => [
				{
					id: 'demo',
					name: 'Demo',
					tools: true,
					commands: ['demo:check'],
					descriptions: { 'demo:check': '检查项目' },
				},
			],
			'plugin_mentions'
		);
		mockCommand(
			'agent_session',
			() => [{ name: 'demo.md', path: 'demo.md' }],
			'list_files'
		);
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '@demo');
		expect(
			await screen.findByRole('option', { name: /demo.md/ })
		).toBeInTheDocument();
		await user.click(await screen.findByRole('option', { name: /工具插件/ }));
		expect(
			document.querySelector('[data-composer-token="@plugin:demo"]')
		).toHaveTextContent('Demo');
		expect(input).toHaveValue('');
		await user.click(screen.getByRole('button', { name: '移除 Demo' }));
		await user.type(input, '@demo');
		await user.click(await screen.findByRole('option', { name: /检查项目/ }));
		expect(
			document.querySelector('[data-composer-token="/demo:check"]')
		).toBeInTheDocument();
		await user.keyboard('执行{Enter}');
		expect(sent()[0]?.[1]).toMatchObject({
			cmd: { Prompt: { text: '/demo:check 执行' } },
		});
	});
	test('reads the catalogs once, replaces whole tokens and dismisses on blur', async () => {
		mockCommand(
			'agent_session',
			() => [
				{
					name: 'review',
					qualified: 'demo:review',
					pluginId: 'demo',
					action: 'prompt:review',
					description: '代码评审',
				},
			],
			'plugin_commands'
		);
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/review');
		for (const op of ['list_skills', 'plugin_commands']) {
			expect(
				tauri.invoke.mock.calls.filter(([, args]) => args?.op === op)
			).toHaveLength(1);
		}
		const row = await screen.findByRole('option', { selected: true });
		expect(input.getAttribute('aria-activedescendant')).toBe(row.id);
		await user.pointer({ keys: '[MouseRight]', target: row });
		expect(input).toHaveValue('/review');
		await user.keyboard('{ArrowLeft}{ArrowLeft}{Tab}');
		expect(
			document.querySelector('[data-composer-token="/demo:review"]')
		).toBeInTheDocument();
		expect(input).toHaveValue('');
		await user.click(screen.getByRole('button', { name: '移除 /demo:review' }));
		await user.type(input, '/');
		await user.click(document.body);
		await waitFor(() => expect(screen.queryByRole('listbox')).toBeNull());
	});

	test('keeps Shift Enter for newlines and submits unknown input unchanged', async () => {
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/remember{Shift>}{Enter}{/Shift}中文{Enter}');
		expect(sent()[0]?.[1]).toMatchObject({
			cmd: { Prompt: { text: '/remember\n中文' } },
		});
		await user.type(input, '/quiut{Enter}');
		expect(sent()[1]?.[1]).toMatchObject({
			cmd: { Prompt: { text: '/quiut' } },
		});
		expect(screen.queryByRole('listbox')).toBeNull();
	});

	test('does not queue destructive commands or convert a command to steering', async () => {
		const user = userEvent.setup();
		renderWithProviders(
			<ComposerBar
				view={{
					...emptyView(),
					streaming: true,
					queuedPrompts: ['/compact', '$review', 'ordinary'],
				}}
				sessionKey="/ws:1"
			/>
		);
		await loaded();
		const buttons = screen.getAllByRole('button', { name: '立即发送' });
		expect(buttons[0]).toBeDisabled();
		expect(buttons[1]).toBeDisabled();
		expect(buttons[2]).toBeEnabled();
		const input = screen.getByRole('textbox');
		await user.type(input, '/clear {Enter}');
		expect(
			document.querySelector('[data-composer-token="/clear"]')
		).toBeInTheDocument();
		expect(input).toHaveValue('');
		expect(sent()).toHaveLength(0);
	});

	test('clears only history-derived state, including in a live event batch', () => {
		const after = applyEvents(
			{ ...emptyView(), historyStart: 12, queuedPrompts: ['next'] },
			[
				{ UserPrompt: 'old' },
				{ Custom: { kind: 'husk:history_cleared', payload: {} } },
				{ UserPrompt: 'fresh' },
			]
		);
		expect(after.items).toMatchObject([{ kind: 'user', text: 'fresh' }]);
		expect(after.historyStart ?? 0).toBe(0);
		expect(after.queuedPrompts).toEqual(['next']);
	});

	test('typing / advertises /computer and plugin commands while omitting legacy builtins', async () => {
		mockCommand(
			'agent_session',
			() => [
				{
					name: 'review',
					qualified: 'demo:review',
					pluginId: 'demo',
					action: 'prompt:review',
					description: '代码评审',
				},
			],
			'plugin_commands'
		);
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/');
		expect(
			await screen.findByRole('option', { name: /^电脑控制/ })
		).toBeInTheDocument();
		expect(
			screen.getByRole('option', { name: /^\/demo:review/ })
		).toBeInTheDocument();
		for (const name of [
			'clear',
			'compact',
			'undo',
			'remember',
			'model',
			'diff',
			'skills',
			'memory',
		]) {
			expect(
				screen.queryByRole('option', { name: new RegExp(`^\\/${name}\\b`) })
			).toBeNull();
		}
		await user.click(screen.getByRole('option', { name: /^电脑控制/ }));
		expect(
			document.querySelector('[data-composer-token="/computer"]')
		).toHaveTextContent('电脑控制');
		expect(input).toHaveValue('');
		await user.keyboard('打开系统设置{Enter}');
		expect(sent()[0]?.[1]).toMatchObject({
			cmd: { Prompt: { text: '/computer 打开系统设置' } },
		});
	});

	test('inserting / before existing prose does not turn the first word into a chip', async () => {
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole<HTMLTextAreaElement>('textbox');
		await user.type(input, '打开 chrome 访问 linux');
		input.setSelectionRange(0, 0);
		await user.keyboard('/');
		expect(document.querySelector('[data-composer-token]')).toBeNull();
		expect(input).toHaveValue('/打开 chrome 访问 linux');
	});

	test('removes leading command chip via Backspace at caret 0 or close button', async () => {
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/computer 打开微信');
		expect(
			document.querySelector('[data-composer-token="/computer"]')
		).toHaveTextContent('电脑控制');
		expect(input).toHaveValue('打开微信');
		await user.click(screen.getByRole('button', { name: '移除 电脑控制' }));
		expect(
			document.querySelector('[data-composer-token="/computer"]')
		).toBeNull();
		expect(input).toHaveValue('打开微信');

		await user.clear(input);
		await user.type(input, '/compact ');
		expect(
			document.querySelector('[data-composer-token="/compact"]')
		).toHaveTextContent('压缩上下文');
		await user.keyboard('{Backspace}');
		expect(
			document.querySelector('[data-composer-token="/compact"]')
		).toBeNull();
		expect(input).toHaveValue('');
	});

	test('typed /diff still opens the dock on 改动 and never sends', async () => {
		const user = userEvent.setup();
		useDockStore.setState({ open: false, tab: 'artifacts' });
		renderWithProviders(
			<ComposerBar view={emptyView()} sessionKey="/ws:1" hasChanges />
		);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/diff{Enter}');
		expect(useDockStore.getState().open).toBe(true);
		expect(useDockStore.getState().tab).toBe('changes');
		expect(input).toHaveValue('');
		expect(
			tauri.invoke.mock.calls.filter(([cmd]) => cmd === 'agent_cmd')
		).toHaveLength(0);
	});

	test('Enter on a bare /model opens the model picker instead of sending', async () => {
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/model');
		// Dismiss the panel first: a bare local command is a submission, not a pick.
		await user.keyboard('{Escape}');
		await user.keyboard('{Enter}');
		expect(await screen.findByRole('menu')).toBeInTheDocument();
		expect(screen.getByRole('menuitem', { name: /^模型/ })).toBeInTheDocument();
		expect(input).toHaveValue('');
		expect(
			tauri.invoke.mock.calls.filter(([cmd]) => cmd === 'agent_cmd')
		).toHaveLength(0);
	});

	test('does not offer a second plugin command after a leading command', async () => {
		mockCommand(
			'agent_session',
			() => [
				{
					name: 'review',
					qualified: 'demo:review',
					pluginId: 'demo',
					action: 'prompt:review',
					description: '代码评审',
				},
			],
			'plugin_commands'
		);
		const user = userEvent.setup();
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/compact /');
		expect(screen.queryByRole('option', { name: /^\/demo:review/ })).toBeNull();
		await user.keyboard('review {Enter}');
		expect(
			document.querySelector('[data-composer-token="/compact"]')
		).toBeInTheDocument();
		expect(input).toHaveValue('/review ');
		expect(sent()).toHaveLength(0);
		expect(screen.queryByRole('listbox')).toBeNull();
	});

	test('typed /skills still asks the shell to open 设置 on 技能', async () => {
		const user = userEvent.setup();
		const heard: string[] = [];
		const off = onOpenSettings((page) => heard.push(page));
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/skills{Enter}');
		off();
		expect(heard).toEqual(['skills']);
		expect(input).toHaveValue('');
	});

	test('the panel reports its open state so the page can hide the pills', async () => {
		const user = userEvent.setup();
		const onMentionOpenChange = vi.fn();
		renderWithProviders(
			<ComposerBar
				view={emptyView()}
				sessionKey="/ws:1"
				onMentionOpenChange={onMentionOpenChange}
			/>
		);
		await loaded();
		const input = screen.getByRole('textbox');
		await user.type(input, '/');
		expect(onMentionOpenChange).toHaveBeenLastCalledWith(true);
		await user.keyboard('{Escape}');
		expect(onMentionOpenChange).toHaveBeenLastCalledWith(false);
	});
});

describe('queued prompt editing', () => {
	type Replacement = { expected: string[]; items: string[] };
	const queued = ['先看这个', '第二条', '第三条'];
	// Mirrors the kernel echo: a SetQueued write lands in the store's view, the
	// way `QueuedPrompts` does in production, so the strip re-renders from it.
	const liveComposer = (items: string[]) => {
		const seeded = { ...emptyView(), streaming: true, queuedPrompts: items };
		useAgentStore.setState({ workspaceRoot: '/ws', activeId: 1 });
		useAgentStore.getState().loadView('/ws', 1, seeded);
		mockCommand('agent_cmd', (args) => {
			const cmd = args?.cmd as { SetQueued?: Replacement } | undefined;
			if (cmd?.SetQueued) {
				const items = cmd.SetQueued.items;
				useAgentStore.setState((s) => {
					const views = new Map(s.views);
					views.set(
						'/ws:1',
						applyEvents(views.get('/ws:1')!, [{ QueuedPrompts: { items } }])
					);
					return { views };
				});
			}
			return undefined;
		});
		const Live = () => {
			const live = useAgentStore((s) => s.views.get('/ws:1'));
			return <ComposerBar view={live ?? seeded} sessionKey="/ws:1" />;
		};
		return renderWithProviders(<Live />);
	};
	const setQueuedCalls = () =>
		tauri.invoke.mock.calls
			.filter(([cmd]) => cmd === 'agent_cmd')
			.map(
				([, args]) =>
					(args as { cmd: { SetQueued?: Replacement } }).cmd.SetQueued
			)
			.filter((c): c is Replacement => c !== undefined);
	const editButton = (n: number) =>
		screen.getAllByRole('button', { name: '编辑' })[n];

	test('remove and clear use each rendered list, including duplicates', async () => {
		const user = userEvent.setup();
		const items = ['同文', '第二条', '同文'];
		liveComposer(items);
		await loaded();
		await user.click(screen.getAllByRole('button', { name: '移除' })[2]);
		await user.click(screen.getByRole('button', { name: '全部清空' }));
		expect(setQueuedCalls()).toEqual([
			{ expected: items, items: items.slice(0, 2) },
			{ expected: items.slice(0, 2), items: [] },
		]);
	});

	test.each(['/ws:1', '/other:1'])(
		'a drag keeps its starting queue and cannot move to %s',
		async (key) => {
			const view = { ...emptyView(), streaming: true, queuedPrompts: queued };
			const { container, rerender } = renderWithProviders(
				<ComposerBar view={view} sessionKey="/ws:1" />
			);
			await loaded();
			fireEvent.pointerDown(container.querySelector('svg.cursor-grab')!);
			fireEvent.pointerMove(window, { clientY: 500 });
			rerender(
				<ComposerBar
					view={{ ...view, queuedPrompts: queued.slice(1) }}
					sessionKey={key}
				/>
			);
			fireEvent.pointerUp(window);
			expect(setQueuedCalls()).toEqual(
				key === '/ws:1'
					? [{ expected: queued, items: [...queued.slice(1), queued[0]] }]
					: []
			);
		}
	);

	test('rejected promotion never removes a row or overwrites an existing draft', async () => {
		const user = userEvent.setup();
		const view = {
			...emptyView(),
			streaming: true,
			queuedPrompts: queued,
			queueRevision: 7,
		};
		renderWithProviders(<ComposerBar view={view} sessionKey="/ws:1" />);
		await loaded();
		await user.type(screen.getByRole('textbox'), 'existing');
		mockCommand('agent_cmd', () => {
			throw new Error('turn ended');
		});
		await user.click(screen.getAllByRole('button', { name: '立即发送' })[0]);
		expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
			requestId: expect.stringMatching(requestIdPattern),
			cmd: { PromoteQueued: { expected: queued, index: 0, revision: 7 } },
			target: { root: '/ws', id: 1 },
		});
		expect(setQueuedCalls()).toEqual([]);
		expect(screen.getByRole('textbox')).toHaveValue('existing');
	});

	test('late edit acceptance cannot replace another session draft', async () => {
		const ack = deferred<void>();
		const view = {
			...emptyView(),
			streaming: true,
			queuedPrompts: queued,
			queueRevision: 5,
		};
		const { rerender } = renderWithProviders(
			<ComposerBar view={view} sessionKey="/ws:1" />
		);
		await loaded();
		mockCommand('agent_cmd', () => ack.promise);
		fireEvent.click(editButton(0));
		rerender(<ComposerBar view={view} sessionKey="/other:1" />);
		await act(async () => ack.resolve());
		expect(tauri.invoke).toHaveBeenLastCalledWith('agent_cmd', {
			cmd: {
				SetQueuedAt: { expected: queued.slice(1), items: queued, revision: 6 },
			},
			target: { root: '/ws', id: 1 },
		});
		expect(screen.getByRole('textbox')).toHaveValue('');
		expect(screen.queryByText(/正在编辑/)).not.toBeInTheDocument();
	});

	test('rejected queue edits and enqueues keep the draft and files', async () => {
		const user = userEvent.setup();
		vi.spyOn(console, 'error').mockImplementation(() => {});
		liveComposer(queued);
		await loaded();
		const file = { path: '/ws/draft.png', name: 'draft.png', kind: 'image' };
		mockCommand('agent_session', () => file, 'read_attachment');
		mockCommand('agent_cmd', () => {
			throw new Error('queue changed');
		});
		const input = screen.getByRole('textbox');
		await user.type(input, '保留草稿');
		await user.paste(file.path);
		expect(await screen.findByText(file.name)).toBeInTheDocument();
		await user.click(editButton(1));
		expect(input).toHaveValue('保留草稿');
		expect(screen.getByText(file.name)).toBeInTheDocument();
		expect(screen.queryByText(/正在编辑/)).not.toBeInTheDocument();
		await user.click(screen.getByRole('button', { name: '排队发送' }));
		expect(input).toHaveValue('保留草稿');
		expect(screen.getByText(file.name)).toBeInTheDocument();
	});

	test('编辑 pulls the row out of the queue into the composer', async () => {
		const user = userEvent.setup();
		liveComposer(queued);
		await loaded();
		await user.click(editButton(1));
		expect(setQueuedCalls().at(-1)).toEqual({
			expected: queued,
			items: ['先看这个', '第三条'],
		});
		expect(screen.getByRole('textbox')).toHaveValue('第二条');
		const banner = screen.getByText('正在编辑第 2 条排队消息');
		expect(banner).toBeInTheDocument();
		// Edit indicator belongs to the composer input card, not the queue tray.
		expect(
			banner.closest('[data-editing-banner]')?.parentElement
		).toContainElement(screen.getByRole('textbox'));
		expect(screen.getByText('排队消息')).not.toContainElement(banner);
	});

	test('编辑 re-reads attachments by path and shows their chips', async () => {
		const user = userEvent.setup();
		const shot: Attachment = {
			path: '/ws/.husk/attachments/shot.png',
			name: 'shot.png',
			kind: 'image',
		};
		mockCommand('agent_session', () => shot, 'read_attachment');
		const expected = [buildPayload('看这张图', [shot])];
		liveComposer(expected);
		await loaded();
		await user.click(editButton(0));
		expect(await screen.findByText('shot.png')).toBeInTheDocument();
		const input = screen.getByRole('textbox');
		expect(input).toHaveValue('看这张图');
		await user.clear(input);
		await user.type(input, '/remember 用中文{Enter}');
		expect(
			document.querySelector('[data-composer-token="/remember"]')
		).toHaveTextContent('记住偏好');
		expect(input).toHaveValue('用中文');
		expect(screen.getByText('shot.png')).toBeInTheDocument();
		expect(setQueuedCalls()).toEqual([{ expected, items: [] }]);
	});

	test('a conflicting cancel keeps the edit and its removal snapshot', async () => {
		const user = userEvent.setup();
		liveComposer(queued);
		await loaded();
		await user.click(editButton(1));
		await user.type(screen.getByRole('textbox'), '已修改');
		act(() => {
			useAgentStore.getState().loadView('/ws', 1, {
				...emptyView(),
				streaming: true,
				queuedPrompts: ['第三条'],
			});
		});
		mockCommand('agent_cmd', () => {
			throw new Error('queue changed');
		});
		await user.click(screen.getByRole('button', { name: '取消编辑' }));
		expect(setQueuedCalls().at(-1)).toEqual({
			expected: ['先看这个', '第三条'],
			items: queued,
		});
		expect(screen.getByRole('textbox')).toHaveValue('第二条已修改');
		expect(screen.getByText(/正在编辑/)).toBeInTheDocument();
	});

	test('取消编辑 puts the original payload back at its index', async () => {
		const user = userEvent.setup();
		liveComposer(queued);
		await loaded();
		await user.click(editButton(1));
		await user.click(screen.getByRole('button', { name: '取消编辑' }));
		expect(setQueuedCalls().at(-1)).toEqual({
			expected: ['先看这个', '第三条'],
			items: queued,
		});
		expect(screen.queryByText(/正在编辑/)).not.toBeInTheDocument();
	});

	test('submitting an edit while streaming reinserts it at its original index', async () => {
		const user = userEvent.setup();
		liveComposer(queued);
		await loaded();
		await user.click(editButton(1));
		await user.clear(screen.getByRole('textbox'));
		await user.type(screen.getByRole('textbox'), '改过的第二条');
		await user.click(screen.getByRole('button', { name: '排队发送' }));
		expect(setQueuedCalls().at(-1)).toEqual({
			expected: ['先看这个', '第三条'],
			items: ['先看这个', '改过的第二条', '第三条'],
		});
		expect(
			tauri.invoke.mock.calls.filter(
				([cmd, args]) =>
					cmd === 'agent_cmd' &&
					'Enqueue' in ((args as { cmd?: object })?.cmd ?? {})
			)
		).toHaveLength(0);
	});

	test('a draft typed before the edit comes back after the edit is submitted', async () => {
		const user = userEvent.setup();
		liveComposer(queued);
		await loaded();
		await user.type(screen.getByRole('textbox'), '我还没写完');
		await user.click(editButton(0));
		expect(screen.getByRole('textbox')).toHaveValue('先看这个');
		await user.click(screen.getByRole('button', { name: '排队发送' }));
		expect(screen.getByRole('textbox')).toHaveValue('我还没写完');
		expect(screen.queryByText(/正在编辑/)).not.toBeInTheDocument();
	});

	test('only one row can be in edit at a time', async () => {
		const user = userEvent.setup();
		liveComposer(queued);
		await loaded();
		await user.click(editButton(0));
		const others = screen.getAllByRole('button', { name: '编辑' });
		expect(others.every((b) => b.hasAttribute('disabled'))).toBe(true);
	});
});

describe('composer with no model configured', () => {
	test('the trigger asks for a model instead of naming a placeholder', async () => {
		mockCommand(
			'agent_session',
			() => ({
				...modelInfo(),
				active_provider: 'no provider configured',
				active_model: 'default',
				configured: false,
				models: [],
			}),
			'model_info'
		);
		renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
		const trigger = await screen.findByRole('button', {
			name: /当前模型: 未配置/,
		});
		expect(trigger).toHaveTextContent('设置模型');
		// The placeholder pair never reaches the label.
		expect(trigger).not.toHaveTextContent('default');
	});

	test('the menu offers the way to configure one, and opens 设置 → 模型', async () => {
		const user = userEvent.setup();
		mockCommand(
			'agent_session',
			() => ({
				...modelInfo(),
				active_provider: 'no provider configured',
				active_model: 'default',
				configured: false,
				models: [],
			}),
			'model_info'
		);
		const opened: string[] = [];
		const onSettings = (e: Event) =>
			opened.push((e as CustomEvent<{ page: string }>).detail.page);
		window.addEventListener('husk:open-settings', onSettings);
		try {
			renderWithProviders(
				<ComposerBar view={emptyView()} sessionKey="/ws:1" />
			);
			const trigger = await screen.findByRole('button', {
				name: /当前模型: 未配置/,
			});
			await user.click(trigger);
			expect(screen.getByText(/尚未配置模型/)).toBeTruthy();
			await user.click(screen.getByRole('button', { name: '打开模型设置' }));
			expect(opened).toContain('model');
		} finally {
			window.removeEventListener('husk:open-settings', onSettings);
		}
	});
});

test('stop-all stays hidden while a cached session loads', async () => {
	const view = applyEvents(emptyView(), [
		{
			ToolCallStarted: {
				name: 'worker',
				args_preview: 'a',
				child_id: 3,
				parent: 'delegate',
			},
		},
		{ StateChanged: 'Finished' },
	]);
	const bar = (loading: boolean) => (
		<ComposerBar view={view} sessionKey="/ws:1" viewLoading={loading} />
	);
	const { rerender } = renderWithProviders(bar(true));
	await loaded();
	const stop = () => screen.queryByRole('button', { name: '停止全部子代理' });
	expect(stop()).toBeNull();
	rerender(bar(false));
	expect(stop()).toBeInTheDocument();
	rerender(bar(true));
	expect(stop()).toBeNull();
});

test('idle parent keeps send and stop-all and routes simultaneous child approvals', async () => {
	const user = userEvent.setup();
	const view = applyEvents(emptyView(), [
		{
			ToolCallStarted: {
				name: 'worker',
				args_preview: 'a',
				child_id: 3,
				parent: 'delegate',
			},
		},
		{
			ToolCallStarted: {
				name: 'worker',
				args_preview: 'b',
				child_id: 4,
				parent: 'delegate',
			},
		},
		{
			ApprovalRequested: {
				request_id: 10,
				tool_name: 'bash',
				diff: 'first',
				fuzzy: false,
				child_id: 3,
			},
		},
		{
			ApprovalRequested: {
				request_id: 11,
				tool_name: 'bash',
				diff: 'second',
				fuzzy: false,
				child_id: 4,
			},
		},
		{ StateChanged: 'Finished' },
	]);
	renderWithProviders(<ComposerBar view={view} sessionKey="/ws:1" />);
	await loaded();
	const target = { root: '/ws', id: 1 };
	expect(screen.getByText(/子代理 #4/)).toBeInTheDocument();
	await user.click(screen.getByRole('button', { name: '允许' }));
	expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
		target,
		cmd: { ChildDecision: { child_id: 4, request_id: 11, approved: true } },
	});
	expect(screen.getByText(/子代理 #3/)).toBeInTheDocument();
	await user.click(screen.getByRole('button', { name: '拒绝' }));
	expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
		target,
		cmd: { ChildDecision: { child_id: 3, request_id: 10, approved: false } },
	});
	expect(screen.queryByRole('button', { name: '允许' })).toBeNull();
	await user.click(screen.getByRole('button', { name: '停止全部子代理' }));
	expect(tauri.invoke).toHaveBeenCalledWith('agent_cmd', {
		target,
		cmd: 'StopChildren',
	});
	expect(screen.queryByRole('button', { name: '中断回复' })).toBeNull();
	expect(screen.getByRole('textbox')).toBeEnabled();
});

test('strips leaked ASCII arrow control chars (U+001C..U+001F) from prompt input', async () => {
	renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
	await loaded();
	const box = screen.getByRole('textbox') as HTMLTextAreaElement;
	fireEvent.change(box, {
		target: { value: 'hello\u001d\u001c\u001e\u001f!' },
	});
	expect(box.value).toBe('hello!');
});
