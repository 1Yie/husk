import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, test, vi } from 'vitest';
import { ComposerBar } from '../index';
import { emptyView as sessionView } from '@/features/chat/hooks/stream-view';
import { renderWithProviders as render } from '@/test/render';
import { deferred, mockCommand, modelInfo, tauri } from '@/test/tauri';
import { CONFIG_CHANGED_EVENT, type FastTier } from '@/lib/agent-ipc/sessions';
import { toast } from '@/lib/toast';

vi.mock('@/lib/toast', () => ({ toast: { error: vi.fn(), success: vi.fn() } }));
beforeEach(() => {
	mockCommand('agent_session', () => [], 'linked_roots');
});

function fastModelInfo() {
	const info = modelInfo();
	return {
		...info,
		active_fast_mode: 'off',
		models: info.models.map((model) => ({
			...model,
			supports_fast_mode: true,
		})),
	};
}

async function openPicker() {
	const user = userEvent.setup();
	await user.click(
		await screen.findByRole('button', { name: /当前模型: Model A/ })
	);
	expect(
		screen.queryByRole('switch', { name: 'Fast 模式' })
	).not.toBeInTheDocument();
	expect(
		screen.queryByRole('menuitemcheckbox', { name: 'Fast 模式' })
	).not.toBeInTheDocument();
	await user.click(screen.getByRole('menuitem', { name: /^思考/ }));
	return user;
}

describe('Fast mode', () => {
	test('selects an independent Ultra Fast tier and returns to normal without changing thinking', async () => {
		mockCommand(
			'agent_session',
			() => {
				const info = fastModelInfo();
				return {
					...info,
					models: info.models.map((model) => ({
						...model,
						supports_ultra_fast_mode: true,
					})),
				};
			},
			'model_info'
		);
		mockCommand(
			'agent_session',
			(args) => {
				const payload = args?.payload;
				if (!payload || typeof payload !== 'object' || !('tier' in payload))
					throw new Error('missing tier');
				return { fast_mode: payload.tier };
			},
			'set_fast_mode'
		);
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo::1"
			/>
		);
		const user = await openPicker();
		const slider = screen.getByRole('slider', { name: '思考等级' });
		const effortRoot = slider.parentElement!;
		expect(effortRoot).toHaveAttribute('data-accent', 'blue');
		await user.click(
			screen.getByRole('menuitem', { name: '加速模式，当前默认' })
		);
		expect(screen.getByRole('menu', { name: /^加速模式/ })).toBeInTheDocument();
		expect(screen.getByRole('slider', { name: '思考等级' })).toBe(slider);
		for (const [tier, name, accent] of [
			['fast', 'Fast', 'purple'],
			['ultra_fast', 'Ultra Fast', 'ultra'],
			['off', '默认', 'blue'],
		] as const) {
			const item = screen.getByRole('menuitemradio', { name });
			await user.click(item);
			await waitFor(() => expect(item).toHaveAttribute('aria-checked', 'true'));
			expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
				op: 'set_fast_mode',
				id: 1,
				path: '/repo',
				payload: { tier },
			});
			expect(screen.getByRole('slider', { name: '思考等级' })).toBe(slider);
			expect(effortRoot).toHaveAttribute('data-accent', accent);
			if (tier === 'fast') {
				expect(
					effortRoot.querySelector('[data-fast-fill] [data-fast-front]')
				).toBeInTheDocument();
			}
			if (tier === 'ultra_fast') {
				expect(
					effortRoot.querySelector('[data-ultra-fill] [data-fast-front]')
				).toBeInTheDocument();
			}
		}
		await user.keyboard('{Escape}');
		expect(
			screen.queryByRole('menu', { name: /^加速模式/ })
		).not.toBeInTheDocument();
		expect(screen.getByRole('slider', { name: '思考等级' })).toBe(slider);
		expect(slider).toHaveAttribute('aria-valuenow', '1');
		expect(
			screen.getByRole('menuitem', { name: '加速模式，当前默认' })
		).toHaveFocus();
	});

	test('closing the secondary speed menu via ArrowLeft or slider interaction keeps thinking open', async () => {
		mockCommand(
			'agent_session',
			() => {
				const info = fastModelInfo();
				return {
					...info,
					models: info.models.map((model) => ({
						...model,
						supports_ultra_fast_mode: true,
					})),
				};
			},
			'model_info'
		);
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo::1"
			/>
		);
		const user = await openPicker();
		const speedTrigger = screen.getByRole('menuitem', {
			name: '加速模式，当前默认',
		});
		speedTrigger.focus();
		await user.keyboard('{ArrowRight}');
		expect(screen.getByRole('menu', { name: /^加速模式/ })).toBeInTheDocument();
		await user.keyboard('{ArrowLeft}');
		expect(
			screen.queryByRole('menu', { name: /^加速模式/ })
		).not.toBeInTheDocument();
		expect(speedTrigger).toHaveFocus();
		expect(
			screen.getByRole('slider', { name: '思考等级' })
		).toBeInTheDocument();

		await user.click(speedTrigger);
		expect(screen.getByRole('menu', { name: /^加速模式/ })).toBeInTheDocument();
		await user.click(screen.getByRole('slider', { name: '思考等级' }));
		expect(
			screen.queryByRole('menu', { name: /^加速模式/ })
		).not.toBeInTheDocument();
		expect(
			screen.getByRole('slider', { name: '思考等级' })
		).toBeInTheDocument();
	});

	test('restores Ultra Fast and returns to an unchecked Fast switch when the profile goes away', async () => {
		const info = fastModelInfo();
		mockCommand(
			'agent_session',
			() => ({
				...info,
				active_fast_mode: 'ultra_fast',
				models: info.models.map((m) => ({
					...m,
					supports_ultra_fast_mode: true,
				})),
			}),
			'model_info'
		);
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo::1"
			/>
		);
		const user = await openPicker();
		await user.click(
			screen.getByRole('menuitem', { name: '加速模式，当前Ultra Fast' })
		);
		expect(
			screen.getByRole('menuitemradio', { name: 'Ultra Fast' })
		).toHaveAttribute('aria-checked', 'true');
		mockCommand(
			'agent_session',
			() => ({ ...info, active_fast_mode: 'ultra_fast' }),
			'model_info'
		);
		act(() => window.dispatchEvent(new CustomEvent(CONFIG_CHANGED_EVENT)));
		expect(
			await screen.findByRole('switch', { name: 'Fast 模式' })
		).toHaveAttribute('aria-checked', 'false');
		expect(screen.queryByRole('menuitemradio')).not.toBeInTheDocument();
	});

	test('toggles from the thinking header without changing the thinking tier or closing the menu', async () => {
		mockCommand('agent_session', fastModelInfo, 'model_info');
		mockCommand(
			'agent_session',
			() => ({ fast_mode: 'fast' }),
			'set_fast_mode'
		);
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo::1"
			/>
		);
		const user = await openPicker();
		const fast = screen.getByRole('switch', { name: 'Fast 模式' });
		expect(fast).not.toHaveAttribute('title');
		expect(fast).toHaveAttribute('aria-checked', 'false');
		await user.click(fast);
		await waitFor(() => expect(fast).toHaveAttribute('aria-checked', 'true'));
		expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
			op: 'set_fast_mode',
			id: 1,
			path: '/repo',
			payload: { tier: 'fast' },
		});
		expect(screen.getByRole('slider', { name: '思考等级' })).toHaveAttribute(
			'aria-valuenow',
			'1'
		);
		expect(screen.getByRole('menu')).toBeInTheDocument();
		expect(
			tauri.invoke.mock.calls.some(([command]) => command === 'agent_cmd')
		).toBe(false);
	});

	test('stays inside thinking even when the model has no thinking levels', async () => {
		const info = fastModelInfo();
		mockCommand(
			'agent_session',
			() => ({
				...info,
				models: info.models.map((model) => ({
					...model,
					reasoning: false,
					available_levels: [],
				})),
			}),
			'model_info'
		);
		mockCommand(
			'agent_session',
			() => ({ fast_mode: 'fast' }),
			'set_fast_mode'
		);
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo::1"
			/>
		);
		const user = await openPicker();
		expect(
			screen.queryByRole('slider', { name: '思考等级' })
		).not.toBeInTheDocument();
		await user.click(screen.getByRole('switch', { name: 'Fast 模式' }));
		await waitFor(() =>
			expect(screen.getByRole('switch')).toHaveAttribute('aria-checked', 'true')
		);
	});

	test('does not infer Fast support from model names or from a different provider', async () => {
		const info = modelInfo();
		mockCommand(
			'agent_session',
			() => ({
				...info,
				models: [
					...info.models,
					{ ...info.models[0], provider: 'other', supports_fast_mode: true },
				],
			}),
			'model_info'
		);
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo::1"
			/>
		);
		await openPicker();
		expect(
			screen.queryByRole('switch', { name: 'Fast 模式' })
		).not.toBeInTheDocument();
	});

	test('waits for acknowledgement and leaves the previous state intact on error', async () => {
		mockCommand('agent_session', fastModelInfo, 'model_info');
		const response = deferred<{ fast_mode: FastTier }>();
		mockCommand('agent_session', () => response.promise, 'set_fast_mode');
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo::1"
			/>
		);
		const user = await openPicker();
		const fast = screen.getByRole('switch', { name: 'Fast 模式' });
		await user.click(fast);
		expect(fast).toHaveAttribute('aria-disabled', 'true');
		expect(fast).toHaveAttribute('aria-checked', 'false');
		response.reject(new Error('当前模型未配置 Fast'));
		await waitFor(() =>
			expect(fast).not.toHaveAttribute('aria-disabled', 'true')
		);
		expect(fast).toHaveAttribute('aria-checked', 'false');
		expect(toast.error).toHaveBeenCalledWith(
			expect.stringContaining('当前模型未配置 Fast')
		);
	});

	test('keeps the toolbar steady while restoring another session after a manual toggle', async () => {
		mockCommand('agent_session', fastModelInfo, 'model_info');
		mockCommand(
			'agent_session',
			() => ({ fast_mode: 'fast' }),
			'set_fast_mode'
		);
		const composer = (id: number) => (
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey={`/repo:${id}`}
			/>
		);
		const { rerender } = render(composer(1));
		const user = await openPicker();
		await user.click(screen.getByRole('switch', { name: 'Fast 模式' }));
		await user.keyboard('{Escape}');
		const indicator = await screen.findByRole('img', { name: 'Fast 已开启' });
		const next = deferred<ReturnType<typeof fastModelInfo>>();
		mockCommand('agent_session', () => next.promise, 'model_info');
		rerender(composer(2));
		expect(screen.getByRole('img', { name: 'Fast 已开启' })).toBe(indicator);
		await act(async () =>
			next.resolve({ ...fastModelInfo(), active_fast_mode: 'fast' })
		);
		expect(screen.getByRole('img', { name: 'Fast 已开启' })).toBe(indicator);

		mockCommand(
			'agent_session',
			() => Promise.reject(new Error('unavailable')),
			'model_info'
		);
		rerender(composer(3));
		await waitFor(() =>
			expect(screen.queryByRole('img', { name: 'Fast 已开启' })).toBeNull()
		);
	});

	test('a late acknowledgement cannot enable Fast in another session', async () => {
		mockCommand('agent_session', fastModelInfo, 'model_info');
		const response = deferred<{ fast_mode: FastTier }>();
		mockCommand('agent_session', () => response.promise, 'set_fast_mode');
		const { rerender } = render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo::1"
			/>
		);
		const user = await openPicker();
		await user.click(screen.getByRole('switch', { name: 'Fast 模式' }));
		rerender(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/other"
				sessionKey="/other::1"
			/>
		);
		response.resolve({ fast_mode: 'fast' });
		await waitFor(() =>
			expect(screen.getByRole('switch')).not.toHaveAttribute(
				'aria-disabled',
				'true'
			)
		);
		expect(screen.getByRole('switch')).toHaveAttribute('aria-checked', 'false');
	});

	test('keyboard toggling stays in the menu and Escape dismisses it', async () => {
		mockCommand('agent_session', fastModelInfo, 'model_info');
		mockCommand(
			'agent_session',
			() => ({ fast_mode: 'fast' }),
			'set_fast_mode'
		);
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo::1"
			/>
		);
		const user = await openPicker();
		const fast = screen.getByRole('switch', { name: 'Fast 模式' });
		fast.focus();
		await user.keyboard('{Enter}');
		await waitFor(() => expect(fast).toHaveAttribute('aria-checked', 'true'));
		expect(screen.getByRole('menu')).toBeInTheDocument();
		await user.keyboard('{Escape}');
		expect(screen.queryByRole('menu')).not.toBeInTheDocument();
	});

	test('restores the session preference and can turn it off', async () => {
		mockCommand(
			'agent_session',
			() => ({ ...fastModelInfo(), active_fast_mode: 'fast' }),
			'model_info'
		);
		mockCommand('agent_session', () => ({ fast_mode: 'off' }), 'set_fast_mode');
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo:1"
			/>
		);
		const user = await openPicker();
		const fast = screen.getByRole('switch', { name: 'Fast 模式' });
		expect(fast).toHaveAttribute('aria-checked', 'true');
		await user.click(fast);
		await waitFor(() => expect(fast).toHaveAttribute('aria-checked', 'false'));
		expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
			op: 'set_fast_mode',
			id: 1,
			path: '/repo',
			payload: { tier: 'off' },
		});
	});

	test('removing model capability hides the switch without adding Fast to the outer menu', async () => {
		mockCommand(
			'agent_session',
			() => ({ ...fastModelInfo(), active_fast_mode: 'fast' }),
			'model_info'
		);
		render(
			<ComposerBar
				view={sessionView()}
				workspaceRoot="/repo"
				sessionKey="/repo:1"
			/>
		);
		await openPicker();
		mockCommand(
			'agent_session',
			() => ({ ...modelInfo(), active_fast_mode: 'fast' }),
			'model_info'
		);
		act(() => window.dispatchEvent(new CustomEvent(CONFIG_CHANGED_EVENT)));
		await waitFor(() =>
			expect(screen.queryByRole('switch')).not.toBeInTheDocument()
		);
		expect(
			screen.getByRole('button', { name: /当前模型:/ })
		).not.toHaveTextContent('Fast');
	});
});
