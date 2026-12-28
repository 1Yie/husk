import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { deferred, mockCommand, modelInfo, resetTauri } from '@/test/tauri';
import { OnboardingOverlay } from '@/features/onboarding';
import { WorkspaceWelcome } from '@/features/chat/components/workspace-welcome';
import { AboutSettings } from '@/features/settings/pages/about';
import { uniqueProviderKey } from '@/features/settings/pages/agent/model/presets';
import { notifyConfigChanged } from '@/lib/agent-ipc/sessions';
import { onOpenOnboarding } from '@/lib/settings-bus';

await vi.hoisted(async () => {
	const { installDomMocks } = await import('@/test/dom');
	installDomMocks();
});

beforeEach(() => {
	resetTauri();
	mockCommand(
		'agent_session',
		() => ({
			theme_mode: 'system',
			accent: '#339CFF',
			background: '#FFFFFF',
			foreground: '#1A1C1F',
			ui_font: 'system-ui',
			code_font: 'monospace',
			contrast: 45,
			currency: 'usd',
		}),
		'get_appearance'
	);
	mockCommand('agent_session', () => ({ success: true }), 'set_appearance');
	mockCommand(
		'agent_session',
		() => ({
			backend: 'seatbelt',
			tier: 'native',
			is_fallback: false,
			filesystem: true,
			network: true,
			command_limits: true,
		}),
		'get_sandbox_info'
	);
	mockCommand('agent_session', () => ({ sessions: [] }), 'usage_stats');
});

test('opens on the GradientASCII welcome screen first, then walks through appearance, model, and ready steps', async () => {
	const user = userEvent.setup();
	const savedConfigs: any[] = [];
	const savedPrefs: any[] = [];
	const setAppearanceCalls: any[] = [];
	const onFinish = vi.fn();

	mockCommand(
		'agent_session',
		(args) => {
			setAppearanceCalls.push(args?.payload);
			return { success: true };
		},
		'set_appearance'
	);
	mockCommand(
		'agent_session',
		() => ({
			path: '/home/user/.husk/config.toml',
			revision: 'v1',
			config: { providers: {} },
			load_error: null,
		}),
		'get_app_config'
	);
	mockCommand(
		'agent_session',
		() => ({
			...modelInfo(),
			active_provider: 'no provider configured',
			active_model: '',
			configured: false,
			models: [],
		}),
		'model_info'
	);
	mockCommand(
		'agent_session',
		() => ({ ok: true, latency_ms: 185 }),
		'test_provider_config'
	);
	mockCommand(
		'agent_session',
		(args) => {
			expect(args?.payload).toMatchObject({ revision: 'v1' });
			savedConfigs.push((args?.payload as { config: unknown }).config);
			return { success: true, revision: 'v2' };
		},
		'save_app_config'
	);
	mockCommand(
		'agent_session',
		() => ({
			permission_mode: 'default',
			permission_modes: [
				'default',
				'readOnly',
				'acceptEdits',
				'auto',
				'dontAsk',
				'bypassPermissions',
			],
			sandbox_enabled: false,
		}),
		'get_default_prefs'
	);
	mockCommand(
		'agent_session',
		(args) => {
			savedPrefs.push(args?.payload);
			return { success: true };
		},
		'set_default_prefs'
	);

	const { container } = renderWithProviders(
		<OnboardingOverlay
			hasWorkspace={false}
			hasOffice={true}
			onSkip={() => {}}
			onFinish={onFinish}
		/>
	);

	// Stage 0: full-screen Welcome over GradientASCII with sidebar hidden.
	expect(
		container.querySelector('[data-onboarding-bg="gradient-ascii"] canvas')
	).toBeInTheDocument();
	expect(
		screen.getByRole('heading', { level: 1, name: 'Husk' })
	).toBeInTheDocument();
	expect(screen.getByText('欢迎使用')).toBeInTheDocument();
	expect(
		container.querySelector('[data-onboarding-nav]')?.closest('[aria-hidden]')
	).toHaveAttribute('aria-hidden', 'true');

	await user.click(screen.getByRole('button', { name: '开始配置' }));

	// Step 1: Appearance — sidebar slides in and GradientASCII unmounts.
	expect(
		await screen.findByRole('heading', { level: 1, name: '外观主题' })
	).toBeInTheDocument();
	await waitFor(() =>
		expect(
			container.querySelector('[data-onboarding-bg="gradient-ascii"]')
		).toBeNull()
	);
	expect(
		container.querySelector('[data-onboarding-nav]')?.closest('[aria-hidden]')
	).toHaveAttribute('aria-hidden', 'false');

	await user.click(await screen.findByRole('button', { name: '深色' }));
	expect(setAppearanceCalls).toContainEqual({ theme_mode: 'dark' });
	await user.click(screen.getByRole('button', { name: '下一步' }));

	// Step 2: Model — preset selection, probe, and save via unified footer.
	expect(
		await screen.findByRole('heading', { level: 1, name: '配置模型' })
	).toBeInTheDocument();
	expect(
		screen.queryByRole('button', { name: /DeepSeek/ })
	).not.toBeInTheDocument();
	await user.click(await screen.findByRole('button', { name: /Anthropic/ }));
	const keyInput = screen.getByLabelText('API Key');
	await user.type(keyInput, 'env:ANTHROPIC_API_KEY');
	await user.type(
		screen.getByPlaceholderText('输入模型 ID'),
		'claude-sonnet-4-5'
	);

	await user.click(screen.getByRole('button', { name: '测试连接' }));
	expect(await screen.findByText(/连接成功（185 ms）/)).toBeInTheDocument();

	await user.click(screen.getByRole('button', { name: '保存并继续' }));

	// Step 3: Security defaults & finish into workspace picker.
	expect(
		await screen.findByRole('heading', { level: 1, name: '安全与开始' })
	).toBeInTheDocument();
	expect(savedConfigs).toHaveLength(1);
	expect(savedConfigs[0]).toMatchObject({
		active_provider: 'anthropic',
		active_model: 'claude-sonnet-4-5',
		providers: {
			anthropic: {
				kind: 'anthropic',
				base_url: 'https://api.anthropic.com',
				api_key: 'env:ANTHROPIC_API_KEY',
				models: ['claude-sonnet-4-5'],
				default_model: 'claude-sonnet-4-5',
			},
		},
	});
	expect(screen.queryByText('输入框常用前缀')).not.toBeInTheDocument();
	expect(
		await screen.findByRole('button', { name: /^只读/ })
	).toBeInTheDocument();
	expect(screen.getByRole('button', { name: /不询问/ })).toBeInTheDocument();
	expect(screen.getByRole('button', { name: /完全访问/ })).toBeInTheDocument();
	await user.click(screen.getByRole('button', { name: /接受编辑/ }));
	expect(savedPrefs).toContainEqual({ permission_mode: 'acceptEdits' });

	const sandboxSwitch = await screen.findByRole('switch', {
		name: '启用沙盒',
	});
	await user.click(sandboxSwitch);
	expect(savedPrefs).toContainEqual({ sandbox_enabled: true });

	await user.click(screen.getByRole('button', { name: '打开项目文件夹' }));
	expect(onFinish).toHaveBeenCalledWith('workspace');
});

test('ignores stale probe results after inputs change', async () => {
	const user = userEvent.setup();
	const pendingProbe = deferred<{ ok: boolean; latency_ms: number }>();

	mockCommand(
		'agent_session',
		() => ({
			path: '/home/user/.husk/config.toml',
			revision: 'v1',
			config: { providers: {} },
			load_error: null,
		}),
		'get_app_config'
	);
	mockCommand(
		'agent_session',
		() => pendingProbe.promise,
		'test_provider_config'
	);

	renderWithProviders(
		<OnboardingOverlay initialStep={2} onSkip={() => {}} onFinish={() => {}} />
	);

	const modelInput = await screen.findByPlaceholderText('输入模型 ID');
	await user.type(modelInput, 'gpt-5.4');
	const testButton = screen.getByRole('button', { name: '测试连接' });
	await user.click(testButton);
	expect(screen.getByRole('button', { name: '测试中…' })).toBeDisabled();

	await user.type(modelInput, '-next');

	pendingProbe.resolve({ ok: true, latency_ms: 99 });
	await waitFor(() =>
		expect(screen.getByRole('button', { name: '测试连接' })).toBeEnabled()
	);
	expect(screen.queryByText(/连接成功/)).not.toBeInTheDocument();
});

test('refuses to save over a malformed config.toml and preserves existing providers when re-opened', async () => {
	const user = userEvent.setup();
	const savedConfigs: any[] = [];

	mockCommand(
		'agent_session',
		() => ({
			path: '/home/user/.husk/config.toml',
			revision: 'v1',
			config: { providers: {} },
			load_error: 'TOML parse error at line 3',
		}),
		'get_app_config'
	);
	mockCommand(
		'agent_session',
		(args) => {
			expect(args?.payload).toMatchObject({ revision: 'v1' });
			savedConfigs.push((args?.payload as { config: unknown }).config);
			return { success: true, revision: 'v2' };
		},
		'save_app_config'
	);

	const { unmount } = renderWithProviders(
		<OnboardingOverlay
			initialStep={2}
			manual
			onSkip={() => {}}
			onFinish={() => {}}
		/>
	);

	expect(
		await screen.findByText(/配置文件无法解析，已禁止覆盖原文件/)
	).toBeInTheDocument();
	expect(screen.getByRole('button', { name: '保存并继续' })).toBeDisabled();
	unmount();

	mockCommand(
		'agent_session',
		() => ({
			path: '/home/user/.husk/config.toml',
			revision: 'v1',
			config: {
				active_provider: 'OpenAI',
				active_model: 'gpt-5.4',
				fallback_chain: ['OpenAI'],
				providers: {
					OpenAI: {
						kind: 'openai_responses',
						base_url: 'https://api.openai.com/v1',
						api_key: '••••',
						models: ['gpt-5.4'],
					},
				},
			},
			load_error: null,
		}),
		'get_app_config'
	);
	mockCommand(
		'agent_session',
		() => ({
			...modelInfo(),
			active_provider: 'OpenAI',
			active_model: 'gpt-5.4',
			configured: true,
		}),
		'model_info'
	);

	renderWithProviders(
		<OnboardingOverlay
			initialStep={2}
			manual
			onSkip={() => {}}
			onFinish={() => {}}
		/>
	);

	expect(await screen.findByText('已配置 1 个提供商')).toBeInTheDocument();
	await user.click(screen.getByRole('button', { name: '新增提供商' }));
	expect(screen.getByDisplayValue('openai-2')).toBeInTheDocument();
	await user.type(screen.getByPlaceholderText('输入模型 ID'), 'gpt-5-mini');
	await user.click(screen.getByRole('button', { name: '保存并继续' }));

	await waitFor(() => expect(savedConfigs).toHaveLength(1));
	expect(Object.keys(savedConfigs[0].providers)).toEqual([
		'OpenAI',
		'openai-2',
	]);
	expect(savedConfigs[0].fallback_chain).toEqual(['OpenAI']);
});

test('WorkspaceWelcome shows unconfigured model card and jumps straight to model setup', async () => {
	const user = userEvent.setup();
	let configured = false;
	const openedSteps: number[] = [];
	const unsub = onOpenOnboarding((step) => openedSteps.push(step));

	mockCommand(
		'agent_session',
		() => ({
			...modelInfo(),
			configured,
		}),
		'model_info'
	);

	renderWithProviders(
		<WorkspaceWelcome
			recents={[]}
			onOpenWorkspace={() => {}}
			onOpenRecent={() => {}}
		/>
	);

	expect(await screen.findByText('尚未配置模型')).toBeInTheDocument();
	await user.click(screen.getByRole('button', { name: '配置模型' }));
	expect(openedSteps).toEqual([2]);

	configured = true;
	notifyConfigChanged();
	await waitFor(() =>
		expect(screen.queryByText('尚未配置模型')).not.toBeInTheDocument()
	);
	unsub();
});

test('AboutSettings offers a re-entry button starting from the welcome screen', async () => {
	const user = userEvent.setup();
	const openedSteps: number[] = [];
	const unsub = onOpenOnboarding((step) => openedSteps.push(step));

	renderWithProviders(<AboutSettings />);
	await user.click(screen.getByRole('button', { name: /初始引导/ }));
	expect(openedSteps).toEqual([0]);
	unsub();
});

test('uniqueProviderKey avoids case-insensitive collisions', () => {
	expect(uniqueProviderKey('openai', {})).toBe('openai');
	expect(uniqueProviderKey('openai', { OpenAI: {} })).toBe('openai-2');
	expect(uniqueProviderKey('openai', { OpenAI: {}, 'openai-2': {} })).toBe(
		'openai-3'
	);
});

test('scopes protocol options to the selected preset and updates default Base URLs across compatible endpoints', async () => {
	const user = userEvent.setup();
	mockCommand(
		'agent_session',
		() => ({
			path: '/home/user/.husk/config.toml',
			revision: 'v1',
			config: { providers: {} },
			load_error: null,
		}),
		'get_app_config'
	);

	renderWithProviders(
		<OnboardingOverlay initialStep={2} onSkip={() => {}} onFinish={() => {}} />
	);

	// OpenAI preset exposes only OpenAI/GPT-compatible protocol endpoints.
	const kindSelect = await screen.findByRole('button', { name: '协议类型' });
	expect(kindSelect).toBeEnabled();
	await user.click(kindSelect);
	expect(
		await screen.findByRole('menuitemradio', { name: 'OpenAI Responses' })
	).toBeInTheDocument();
	expect(
		screen.getByRole('menuitemradio', { name: 'OpenAI Chat Completions' })
	).toBeInTheDocument();
	expect(
		screen.getByRole('menuitemradio', { name: 'OpenAI Codex (WebSocket)' })
	).toBeInTheDocument();
	expect(
		screen.queryByRole('menuitemradio', { name: 'Anthropic (Claude)' })
	).not.toBeInTheDocument();
	expect(
		screen.queryByRole('menuitemradio', { name: 'Google Gemini' })
	).not.toBeInTheDocument();

	// Switching to Codex updates the default Base URL automatically.
	await user.click(
		screen.getByRole('menuitemradio', { name: 'OpenAI Codex (WebSocket)' })
	);
	const baseInput = screen.getByDisplayValue(
		'https://chatgpt.com/backend-api/codex'
	);

	// A custom proxy Base URL is preserved when switching between OpenAI protocols.
	await user.clear(baseInput);
	await user.type(baseInput, 'https://proxy.example.com/v1');
	await user.click(screen.getByRole('button', { name: '协议类型' }));
	await user.click(
		await screen.findByRole('menuitemradio', {
			name: 'OpenAI Chat Completions',
		})
	);
	expect(
		screen.getByDisplayValue('https://proxy.example.com/v1')
	).toBeInTheDocument();

	// Single-protocol presets lock the protocol selector while keeping Base URL editable.
	await user.click(screen.getByRole('button', { name: /Google Gemini/ }));
	expect(screen.getByRole('button', { name: '协议类型' })).toBeDisabled();
	expect(
		screen.getByDisplayValue('https://generativelanguage.googleapis.com')
	).toBeEnabled();

	// Custom preset unlocks all 5 protocols.
	await user.click(screen.getByRole('button', { name: /自定义 \/ 兼容端点/ }));
	const customKindSelect = screen.getByRole('button', { name: '协议类型' });
	expect(customKindSelect).toBeEnabled();
	await user.click(customKindSelect);
	expect(
		await screen.findByRole('menuitemradio', { name: 'Anthropic (Claude)' })
	).toBeInTheDocument();
	expect(
		screen.getByRole('menuitemradio', { name: 'Google Gemini' })
	).toBeInTheDocument();
});
