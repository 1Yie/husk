import type { ReactNode } from 'react';
import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';
import { App } from '@/app/App';
import { openOnboarding } from '@/lib/settings-bus';
import { renderWithProviders } from '@/test/render';
import { mockCommand, modelInfo, resetTauri } from '@/test/tauri';

await vi.hoisted(async () => {
	const { installDomMocks } = await import('@/test/dom');
	installDomMocks();
});

vi.mock('@/features/terminal/components/terminal-dock', () => ({
	TerminalDock: () => null,
}));
vi.mock('@/app/layout/main-layout/index', () => ({
	MainLayout: ({
		sidebar,
		children,
	}: {
		sidebar: ReactNode;
		children: ReactNode;
	}) => (
		<>
			{sidebar}
			{children}
		</>
	),
}));
vi.mock('@/features/chat/components/session-sidebar/index', () => ({
	SessionSidebar: () => null,
}));
vi.mock('@/components/title-bar', () => ({
	TitleBar: () => null,
}));
vi.mock('@/features/chat/components/dock', () => ({
	SessionDock: () => null,
}));
vi.mock('@/features/settings/pages/index', () => ({
	SettingsPage: () => null,
}));
vi.mock('@/features/update/hooks/use-update', () => ({
	useStartupUpdateCheck: () => {},
}));
vi.mock('@/features/update/components/update-dialog', () => ({
	UpdateDialog: () => null,
}));

function mockEmptyBoot() {
	mockCommand(
		'agent_session',
		() => ({ root: '', name: '', office_root: '/office', recents: [] }),
		'workspace_info'
	);
	mockCommand(
		'agent_session',
		() => ({
			generation: '1',
			projects: [],
			global_pins: [],
			recents: [],
			active: null,
		}),
		'sidebar'
	);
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
	mockCommand('agent_session', () => ({ sessions: [] }), 'usage_stats');
	mockCommand(
		'agent_session',
		() => ({
			path: '/home/user/.config/husk/config.toml',
			config: { providers: {} },
			load_error: null,
		}),
		'get_app_config'
	);
}

beforeEach(() => {
	resetTauri();
	mockEmptyBoot();
});

test('auto-opens onboarding on a fresh install and records skipped when dismissed', async () => {
	const user = userEvent.setup();
	const statusWrites: unknown[] = [];

	mockCommand(
		'agent_session',
		() => ({
			status: 'pending',
			version: 0,
			should_show: true,
			model_configured: false,
			config_load_error: null,
		}),
		'get_onboarding_state'
	);
	mockCommand(
		'agent_session',
		(args) => {
			statusWrites.push(args?.payload);
			return { status: 'skipped', version: 1 };
		},
		'set_onboarding_state'
	);
	mockCommand(
		'agent_session',
		() => ({
			...modelInfo(),
			configured: false,
			models: [],
		}),
		'model_info'
	);

	renderWithProviders(<App />);

	expect(
		await screen.findByRole('heading', { level: 1, name: 'Husk' })
	).toBeInTheDocument();
	expect(screen.getByText('欢迎使用')).toBeInTheDocument();

	await user.click(screen.getByRole('button', { name: '稍后配置' }));

	await waitFor(() =>
		expect(
			screen.queryByRole('heading', { level: 1, name: 'Husk' })
		).not.toBeInTheDocument()
	);
	expect(statusWrites).toEqual([{ status: 'skipped' }]);
	expect(await screen.findByText('尚未配置模型')).toBeInTheDocument();
});

test('does not auto-open for existing installs and manual re-open preserves stored status on close', async () => {
	const user = userEvent.setup();
	const statusWrites: unknown[] = [];

	mockCommand(
		'agent_session',
		() => ({
			status: 'pending',
			version: 0,
			should_show: false,
			model_configured: true,
			config_load_error: null,
		}),
		'get_onboarding_state'
	);
	mockCommand(
		'agent_session',
		(args) => {
			statusWrites.push(args?.payload);
			return { status: 'skipped', version: 1 };
		},
		'set_onboarding_state'
	);

	renderWithProviders(<App />);

	expect(
		await screen.findByRole('button', { name: /创建项目/ })
	).toBeInTheDocument();
	expect(
		screen.queryByRole('heading', { level: 1, name: 'Husk' })
	).not.toBeInTheDocument();

	openOnboarding(2);
	expect(
		await screen.findByRole('heading', { level: 1, name: '配置模型' })
	).toBeInTheDocument();

	await user.click(screen.getByRole('button', { name: '返回工作区' }));
	await waitFor(() =>
		expect(
			screen.queryByRole('heading', { level: 1, name: '配置模型' })
		).not.toBeInTheDocument()
	);
	expect(statusWrites).toEqual([]);
});
