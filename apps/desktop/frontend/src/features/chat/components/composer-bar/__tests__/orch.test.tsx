import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { ComposerBar } from '../index';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { applyEvents } from '@/features/chat/hooks/apply-event';
import {
	viewFromHistory,
	viewFromHistoryChunked,
} from '@/features/chat/hooks/view-from-history';
import { usageCost } from '@/stores/agent-store';
import { renderWithProviders as render } from '@/test/render';
import { deferred, mockCommand, modelInfo, tauri } from '@/test/tauri';

test('Orch switch toggles routing on and off for the current session', async () => {
	let enabled = false;
	mockCommand(
		'agent_session',
		() => ({
			...modelInfo(),
			active_fast_mode: 'fast',
			models: modelInfo().models.map((model) => ({
				...model,
				supports_fast_mode: true,
			})),
			orch_configured: true,
			active_orch: enabled ? 'on' : 'off',
		}),
		'model_info'
	);
	mockCommand(
		'agent_session',
		(args) => {
			const mode = (args?.payload as { mode: 'on' | 'off' }).mode;
			enabled = mode === 'on';
			return { mode };
		},
		'set_orch'
	);
	render(
		<ComposerBar
			view={emptyView()}
			workspaceRoot="/repo"
			sessionKey="/repo::1"
		/>
	);
	const user = userEvent.setup();
	const initialTrigger = await screen.findByRole('button', {
		name: /当前模型: Model A/,
	});
	await user.click(initialTrigger);
	const orchSwitch = screen.getByRole('switch', { name: '编排器' });
	expect(orchSwitch).toHaveAttribute('aria-checked', 'false');
	expect(screen.getByRole('menuitem', { name: /^模型\s*\S/ })).toBeVisible();
	expect(screen.getByRole('menuitem', { name: /^思考/ })).toHaveTextContent(
		'Low'
	);
	expect(
		within(initialTrigger).getByRole('img', { name: 'Fast 已开启' })
	).toBeInTheDocument();

	await user.click(orchSwitch);
	await waitFor(() =>
		expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
			op: 'set_orch',
			id: 1,
			path: '/repo',
			payload: { mode: 'on' },
		})
	);
	const trigger = await screen.findByRole('button', {
		name: '当前模型: 编排器',
	});
	await waitFor(() => expect(trigger).toHaveTextContent(/^编排器$/));
	expect(
		within(trigger).queryByRole('img', { name: 'Fast 已开启' })
	).toBeNull();
	expect(screen.getByRole('switch', { name: '编排器' })).toHaveAttribute(
		'aria-checked',
		'true'
	);
	expect(screen.queryByRole('menuitem', { name: /^模型\s*\S/ })).toBeNull();
	expect(screen.queryByRole('menuitem', { name: /^思考/ })).toBeNull();
	expect(
		screen.getByRole('status', { name: '编排器已启用，按角色自动调度模型' })
	).toBeVisible();

	await user.click(screen.getByRole('switch', { name: '编排器' }));
	await waitFor(() =>
		expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
			op: 'set_orch',
			id: 1,
			path: '/repo',
			payload: { mode: 'off' },
		})
	);
	expect(
		await screen.findByRole('button', { name: /当前模型: Model A/ })
	).toHaveTextContent('Low');
	expect(screen.getByRole('switch', { name: '编排器' })).toHaveAttribute(
		'aria-checked',
		'false'
	);
	expect(
		screen.getByRole('menuitem', { name: /^模型\s*\S/ })
	).not.toHaveAttribute('data-disabled');
	expect(screen.getByRole('menuitem', { name: /^思考/ })).not.toHaveAttribute(
		'data-disabled'
	);
});

test('parent and child routing stay out of the transcript and preserve real errors', () => {
	const route = {
		role: 'reasoning',
		provider: 'B',
		model: 'shared',
	};
	const view = applyEvents(emptyView(), [
		{ Custom: { kind: 'orch.route', payload: route } },
		{
			Custom: {
				kind: 'orch.usage',
				payload: {
					...route,
					context_window: 64000,
					usage: { prompt: 500, completion: 12, cached: 90, cache_write: 7 },
				},
			},
		},
		{
			Custom: {
				kind: 'orch.route',
				payload: { ...route, model: 'child', child_id: 7 },
			},
		},
		{ AssistantMessage: '已检查项目结构' },
		{ Error: '提供商请求失败' },
	]);
	expect(view.orchModel).toBe('shared');
	expect(view.items).toMatchObject([
		{ text: '已检查项目结构' },
		{ kind: 'system', text: expect.stringContaining('提供商请求失败') },
	]);
});

test('the parent deployment owns live and restored usage across providers', async () => {
	const view = applyEvents(emptyView(), [
		{
			Custom: {
				kind: 'orch.route',
				payload: {
					round: 1,
					provider: 'B',
					model: 'main',
				},
			},
		},
		{
			Custom: {
				kind: 'orch.route',
				payload: { provider: 'A', model: 'main', child_id: 7 },
			},
		},
		{
			Usage: {
				prompt_tokens: 200,
				completion_tokens: 10,
				cached_tokens: 100,
				context_window: 128000,
			},
		},
	]);
	expect(view.usage.model).toBe('main');
	expect(view.usage.provider).toBe('B');
	expect(view.usage.cachedTokens).toBe(100);
	expect(view.items).toHaveLength(0);
	const models = [
		{ provider: 'A', model: 'main', cost: { input: 2 } },
		{ provider: 'B', model: 'main', cost: { input: 8 } },
	];
	const saved = { ...view.usage, context_window: 128000, cached: 100 };
	for (const v of [
		view,
		viewFromHistory([], saved),
		await viewFromHistoryChunked([], saved),
	]) {
		expect(usageCost(models, v.usage)?.input).toBe(8);
		expect(v.usage.cachedTokens).toBe(100);
	}
	expect(usageCost(models, { model: 'main' })).toBeUndefined();
	expect(usageCost(models.slice(1), { model: 'main' })?.input).toBe(8);
	expect(
		usageCost([{ provider: 'B', model: 'main' }], view.usage)
	).toBeUndefined();
	expect(usageCost(models, {})).toBeUndefined();
	const manual = applyEvents(emptyView(), [
		{
			Custom: {
				kind: 'usage.deployment',
				payload: { provider: 'A', model: 'main' },
			},
		},
		{ UserPrompt: 'question' },
		{
			Usage: {
				prompt_tokens: 5,
				completion_tokens: 1,
				cached_tokens: 0,
				context_window: 512,
			},
		},
	]);
	expect(usageCost(models, manual.usage)?.input).toBe(2);
	const next = applyEvents(manual, [
		{
			Usage: {
				prompt_tokens: 9,
				completion_tokens: 2,
				cached_tokens: 1,
				context_window: 512,
			},
		},
		{ Custom: { kind: 'husk:usage_cache_write', payload: 3 } },
		{
			Usage: {
				prompt_tokens: 0,
				completion_tokens: 0,
				cached_tokens: 0,
				context_window: 0,
			},
		},
		{ Custom: { kind: 'husk:usage_cache_write', payload: 0 } },
	]);
	expect(next.usage).toMatchObject({
		provider: 'A',
		model: 'main',
		prompt: 9,
		cacheWriteTokens: 3,
	});
});

test('unconfigured orchestrator stays off and opens directly on 模型与思考', async () => {
	mockCommand(
		'agent_session',
		() => ({ ...modelInfo(), orch_configured: false, active_orch: 'on' }),
		'model_info'
	);
	render(
		<ComposerBar
			view={emptyView()}
			workspaceRoot="/repo"
			sessionKey="/repo::1"
		/>
	);
	const user = userEvent.setup();
	await user.click(
		await screen.findByRole('button', { name: /当前模型: Model A/ })
	);
	expect(screen.getByText('模型与思考')).toBeInTheDocument();
	expect(screen.queryByRole('menuitem', { name: /^编排器/ })).toBeNull();
	expect(screen.queryByRole('button', { name: '返回' })).toBeNull();
	expect(
		screen.getByRole('menuitem', { name: /^模型\s*\S/ })
	).toHaveTextContent('Model A');
	expect(screen.getByRole('menuitem', { name: /^思考/ })).toHaveTextContent(
		'Low'
	);
	expect(
		tauri.invoke.mock.calls.some(([, args]) => args?.op === 'set_orch')
	).toBe(false);
});

test('in draft mode, toggling 编排器 off restores manual model selection and keeps it off on send', async () => {
	mockCommand(
		'agent_session',
		() => ({
			...modelInfo(),
			orch_configured: true,
			active_orch: 'off',
		}),
		'model_info'
	);
	const onEnsureSession = vi.fn(async () => 2);
	render(
		<ComposerBar
			view={emptyView()}
			workspaceRoot="/repo"
			sessionKey="/repo:0"
			onEnsureSession={onEnsureSession}
		/>
	);
	const user = userEvent.setup();
	await user.click(
		await screen.findByRole('button', { name: /当前模型: Model A/ })
	);
	await user.click(screen.getByRole('switch', { name: '编排器' }));
	expect(
		await screen.findByRole('button', { name: '当前模型: 编排器' })
	).toBeVisible();
	expect(screen.getByRole('switch', { name: '编排器' })).toHaveAttribute(
		'aria-checked',
		'true'
	);
	await user.click(screen.getByRole('switch', { name: '编排器' }));
	expect(
		await screen.findByRole('button', { name: /当前模型: Model A/ })
	).toBeVisible();
	await user.click(screen.getByRole('menuitem', { name: /^模型\s*\S/ }));
	await user.click(screen.getByRole('menuitem', { name: /Model B/ }));

	// Returns to the top menu with the switch off and Model B selected.
	expect(
		await screen.findByRole('button', { name: /当前模型: Model B/ })
	).toBeVisible();
	expect(screen.getByRole('switch', { name: '编排器' })).toHaveAttribute(
		'aria-checked',
		'false'
	);
	await user.keyboard('{Escape}');

	await user.type(screen.getByRole('textbox'), 'hello{Enter}');
	await waitFor(() => expect(onEnsureSession).toHaveBeenCalledTimes(1));
	expect(onEnsureSession).toHaveBeenCalledWith(
		expect.objectContaining({
			provider: 'test',
			model: 'model-b',
			orch: 'off',
		}),
		expect.any(Function)
	);
});

test('orch switch avoids data-disabled flash while pending and stays steady across session switch and cold load', async () => {
	const initial = deferred<ReturnType<typeof modelInfo>>();
	mockCommand('agent_session', () => initial.promise, 'model_info');
	const { rerender } = render(
		<ComposerBar
			view={emptyView()}
			workspaceRoot="/repo"
			sessionKey="/repo::1"
		/>
	);
	// Cold mount never flashes a placeholder or model name before model_info resolves.
	expect(
		screen.getByRole('button', { name: '当前模型: 正在加载' })
	).toHaveAttribute('aria-busy', 'true');

	initial.resolve({
		...modelInfo(),
		orch_configured: true,
		active_orch: 'on',
	});
	expect(
		await screen.findByRole('button', { name: '当前模型: 编排器' })
	).toBeVisible();

	// Switching sessions keeps `编排器` steady until the next session resolves.
	const nextSession = deferred<ReturnType<typeof modelInfo>>();
	mockCommand('agent_session', () => nextSession.promise, 'model_info');
	rerender(
		<ComposerBar
			view={emptyView()}
			workspaceRoot="/repo"
			sessionKey="/repo::2"
		/>
	);
	expect(
		screen.getByRole('button', { name: '当前模型: 编排器' })
	).toBeVisible();

	nextSession.resolve({
		...modelInfo(),
		orch_configured: true,
		active_orch: 'on',
	});
	const trigger = await screen.findByRole('button', {
		name: '当前模型: 编排器',
	});

	// Pending toggle sets aria-disabled/aria-busy without data-disabled opacity dimming.
	const toggle = deferred<{ mode: 'on' | 'off' }>();
	mockCommand('agent_session', () => toggle.promise, 'set_orch');
	const user = userEvent.setup();
	await user.click(trigger);
	const orchSwitch = screen.getByRole('switch', { name: '编排器' });
	await user.click(orchSwitch);
	expect(orchSwitch).toHaveAttribute('aria-disabled', 'true');
	expect(orchSwitch).toHaveAttribute('aria-busy', 'true');
	expect(orchSwitch).not.toHaveAttribute('data-disabled');

	mockCommand(
		'agent_session',
		() => ({ ...modelInfo(), orch_configured: true, active_orch: 'off' }),
		'model_info'
	);
	toggle.resolve({ mode: 'off' });
	await waitFor(() =>
		expect(
			screen.getByRole('button', { name: /当前模型: Model A/ })
		).toBeVisible()
	);
});
