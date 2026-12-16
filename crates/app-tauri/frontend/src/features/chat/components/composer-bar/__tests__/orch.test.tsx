import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test } from 'vitest';
import { ComposerBar } from '../index';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { applyEvents } from '@/features/chat/hooks/apply-event';
import { renderWithProviders as render } from '@/test/render';
import { mockCommand, modelInfo, tauri } from '@/test/tauri';

test('Orch is scoped to the current session, and selecting a model pins it', async () => {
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
		() => {
			enabled = true;
			return { mode: 'on' };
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
	await user.click(
		await screen.findByRole('button', { name: /当前模型: Model A/ })
	);
	const choices = screen.getAllByRole('menuitem');
	expect(choices).toHaveLength(2);
	expect(choices[0]).toHaveTextContent(/^编排器$/);
	expect(choices[1]).toHaveTextContent(/^模型$/);
	expect(screen.getByRole('img', { name: 'Fast 已开启' })).toBeInTheDocument();
	await user.click(choices[0]);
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
	expect(trigger).toHaveTextContent(/^编排器$/);
	expect(screen.queryByRole('button', { name: /^思考强度/ })).toBeNull();
	expect(screen.queryByRole('img', { name: 'Fast 已开启' })).toBeNull();
	await user.click(trigger);
	expect(screen.getAllByRole('menuitem')).toHaveLength(2);
	expect(screen.getByRole('menuitem', { name: '编排器' })).toHaveAttribute(
		'aria-current',
		'true'
	);
	await user.click(screen.getByRole('menuitem', { name: '模型' }));
	expect(screen.getByText('模型与思考')).toBeInTheDocument();
	expect(screen.getByRole('menuitem', { name: /^思考/ })).toHaveTextContent(
		'Low'
	);
	await user.click(screen.getByRole('menuitem', { name: /^模型\s*\S/ }));
	await user.click(screen.getByRole('menuitem', { name: /Model A/ }));
	expect(
		await screen.findByRole('button', { name: /当前模型: Model A/ })
	).toHaveTextContent('Low');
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

test('the active deployment receives the actual usage', () => {
	const view = applyEvents(emptyView(), [
		{
			Custom: {
				kind: 'orch.route',
				payload: {
					round: 1,
					model: 'main',
				},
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
	expect(view.usage.cachedTokens).toBe(100);
	expect(view.items).toHaveLength(0);
});

test('unconfigured orchestrator points to settings instead of enabling automatic routing', async () => {
	mockCommand('agent_session', modelInfo, 'model_info');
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
	const opened: string[] = [];
	const onSettings = (event: Event) =>
		opened.push((event as CustomEvent<{ page: string }>).detail.page);
	window.addEventListener('husk:open-settings', onSettings);
	try {
		await user.click(screen.getByRole('menuitem', { name: /编排器.*去设置/ }));
		expect(opened).toEqual(['orch']);
	} finally {
		window.removeEventListener('husk:open-settings', onSettings);
	}
	expect(
		tauri.invoke.mock.calls.some(([, args]) => args?.op === 'set_orch')
	).toBe(false);
});
