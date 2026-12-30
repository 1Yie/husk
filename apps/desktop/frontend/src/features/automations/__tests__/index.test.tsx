import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { mockCommand } from '@/test/tauri';
import { SessionSidebar } from '@/features/chat/components/session-sidebar';
import { AutomationsPage } from '@/features/automations';

vi.mock('@/lib/toast', () => ({
	toast: { error: vi.fn(), success: vi.fn(), warning: vi.fn(), info: vi.fn() },
}));

test('build-mode sidebar shows primary navigation above recents and projects', async () => {
	const user = userEvent.setup();
	const onNew = vi.fn();
	const onOpenAutomations = vi.fn();
	const onOpenPlugins = vi.fn();
	const onPickWorkspace = vi.fn();

	const { rerender } = renderWithProviders(
		<SessionSidebar
			projects={[]}
			hasWorkspace
			onNew={onNew}
			onOpenSession={vi.fn()}
			onPickWorkspace={onPickWorkspace}
			onOpenAutomations={onOpenAutomations}
			onOpenPlugins={onOpenPlugins}
		/>
	);

	const nav = screen.getByRole('navigation', { name: '主导航' });
	const buttons = [...nav.querySelectorAll('button')].map((b) =>
		b.querySelector('span')?.textContent?.trim()
	);
	expect(buttons).toEqual(['新对话', '搜索', '自动任务', '插件']);
	expect(nav.querySelectorAll('kbd')).toHaveLength(4);

	await user.click(screen.getByRole('button', { name: '新对话' }));
	expect(onNew).toHaveBeenCalledOnce();
	await user.click(screen.getByRole('button', { name: '自动任务' }));
	expect(onOpenAutomations).toHaveBeenCalledOnce();
	await user.click(screen.getByRole('button', { name: '插件' }));
	expect(onOpenPlugins).toHaveBeenCalledOnce();

	// Without an active workspace, 新对话 falls back to picking a project.
	rerender(
		<SessionSidebar
			projects={[]}
			hasWorkspace={false}
			onNew={onNew}
			onOpenSession={vi.fn()}
			onPickWorkspace={onPickWorkspace}
			onOpenAutomations={onOpenAutomations}
			onOpenPlugins={onOpenPlugins}
		/>
	);
	await user.click(screen.getByRole('button', { name: '新对话' }));
	expect(onPickWorkspace).toHaveBeenCalledOnce();

	// 会话 and 项目 section headers collapse and re-expand independently.
	const sessionsToggle = screen.getByRole('button', { name: '会话' });
	const projectsToggle = screen.getByRole('button', { name: '项目' });
	expect(sessionsToggle).toHaveAttribute('aria-expanded', 'true');
	expect(projectsToggle).toHaveAttribute('aria-expanded', 'true');
	expect(screen.getByText('暂无会话')).toBeInTheDocument();
	expect(screen.getByText('暂无项目')).toBeInTheDocument();

	await user.click(sessionsToggle);
	expect(sessionsToggle).toHaveAttribute('aria-expanded', 'false');
	expect(screen.queryByText('暂无会话')).not.toBeInTheDocument();
	expect(screen.getByText('暂无项目')).toBeInTheDocument();

	await user.click(projectsToggle);
	expect(projectsToggle).toHaveAttribute('aria-expanded', 'false');
	expect(
		screen.getByTestId('sidebar-project-scroll').parentElement
	).toHaveAttribute('aria-hidden', 'true');

	await user.click(sessionsToggle);
	await user.click(projectsToggle);
	expect(screen.getByText('暂无会话')).toBeInTheDocument();
	expect(
		screen.getByTestId('sidebar-project-scroll').parentElement
	).toHaveAttribute('aria-hidden', 'false');
	expect(screen.getByText('暂无项目')).toBeInTheDocument();
});

test('automations overlay lists tasks, toggles enabled state, runs manually, and opens run session', async () => {
	const user = userEvent.setup();
	const onOpenSession = vi.fn();
	const onClose = vi.fn();
	const toggled: unknown[] = [];
	const triggered: unknown[] = [];

	mockCommand(
		'agent_session',
		() => ({
			supported: true,
			tasks: [
				{
					id: 'auto_1',
					name: '晨间依赖检查',
					prompt: '检查依赖更新',
					workspace: '/ws/husk',
					schedule: { kind: 'cron', expr: '0 9 * * 1-5' },
					timezone: 'Asia/Shanghai',
					enabled: true,
					permission_mode: 'dontAsk',
					misfire: 'skip',
					timeout_secs: 600,
					max_failures: 3,
					consecutive_failures: 0,
					created_at: 100,
					updated_at: 100,
					next_run_at: 200,
					last_status: 'succeeded',
					last_session_id: 9,
				},
			],
			running_ids: [],
			runs_count: 1,
			server_time: 150,
			system_timezone: 'Asia/Shanghai',
			load_error: null,
		}),
		'automation_list'
	);
	mockCommand(
		'agent_session',
		() => ({
			runs: [
				{
					run_id: 'auto_1:100',
					task_id: 'auto_1',
					task_name: '晨间依赖检查',
					workspace: '/ws/husk',
					scheduled_for: 100,
					trigger: 'schedule',
					status: 'succeeded',
					session_id: 9,
					started_at: 100,
					finished_at: 120,
				},
			],
		}),
		'automation_runs'
	);
	mockCommand(
		'agent_session',
		(args) => {
			toggled.push(args?.payload);
			return { task: { id: 'auto_1', enabled: false } };
		},
		'automation_toggle'
	);
	mockCommand(
		'agent_session',
		(args) => {
			triggered.push(args?.payload);
			return { run: { run_id: 'run_1' } };
		},
		'automation_run_now'
	);

	renderWithProviders(
		<AutomationsPage
			workspaces={[{ root: '/ws/husk', name: 'husk' }]}
			defaultWorkspace="/ws/husk"
			onClose={onClose}
			onOpenSession={onOpenSession}
		/>
	);

	expect(await screen.findByText('晨间依赖检查')).toBeInTheDocument();
	expect(screen.getByText('0 9 * * 1-5')).toBeInTheDocument();
	// Title stands alone without an inline create button beside it.
	const heading = screen.getByRole('heading', { level: 1 });
	const addButton = screen.getByRole('button', { name: '添加' });
	expect(heading.nextElementSibling?.contains(addButton)).toBe(true);
	expect(heading.parentElement?.querySelector(':scope > button')).toBeNull();
	expect(screen.queryByText(/后台服务会保持运行/)).not.toBeInTheDocument();

	await user.click(screen.getByRole('button', { name: '立即运行' }));
	await waitFor(() => expect(triggered).toEqual([{ id: 'auto_1' }]));

	await user.click(screen.getByRole('switch', { name: '启用 晨间依赖检查' }));
	await waitFor(() =>
		expect(toggled).toEqual([{ id: 'auto_1', enabled: false }])
	);

	// Expand task row and jump to filtered run history.
	await user.click(screen.getByText('晨间依赖检查'));
	await user.click(await screen.findByRole('button', { name: '查看运行记录' }));
	expect(await screen.findByText('筛选任务：')).toBeInTheDocument();
	await user.click(await screen.findByRole('button', { name: '查看会话' }));
	expect(onClose).toHaveBeenCalledOnce();
	expect(onOpenSession).toHaveBeenCalledWith('/ws/husk', 9);
});

test('paused schedules still expose the active run and stop only its exact ID', async () => {
	const user = userEvent.setup();
	const task = {
		id: 'a',
		name: '夜间检查',
		workspace: '/ws/husk',
		prompt: '检查',
		schedule: { kind: 'every', interval_secs: 3600 },
		enabled: false,
	};
	const run = {
		task_id: 'a',
		run_id: 'new',
		task_name: task.name,
		workspace: task.workspace,
		status: 'running',
		trigger: 'manual',
		scheduled_for: 100,
	};

	const stop = vi.fn();
	mockCommand(
		'agent_session',
		() => ({
			tasks: [task],
			supported: true,
			running_ids: ['a'],
			active_runs: { a: { run_id: 'new', stopping: false } },
		}),
		'automation_list'
	);
	mockCommand(
		'agent_session',
		() => ({ runs: [run, { ...run, run_id: 'old', status: 'succeeded' }] }),
		'automation_runs'
	);
	mockCommand(
		'agent_session',
		(args) => {
			stop(args?.payload);
			return { stopping: true };
		},
		'automation_stop'
	);
	renderWithProviders(
		<AutomationsPage
			workspaces={[{ root: '/ws/husk', name: 'husk' }]}
			defaultWorkspace="/ws/husk"
			onClose={vi.fn()}
			onOpenSession={vi.fn()}
		/>
	);
	await screen.findByText(task.name);
	expect(screen.getByText('运行中')).toBeInTheDocument();
	expect(
		screen.getByRole('switch', { name: '启用 夜间检查' })
	).not.toBeChecked();
	expect(screen.queryByRole('button', { name: '立即运行' })).toBeNull();
	expect(screen.getAllByRole('switch')).toHaveLength(1);
	await user.click(screen.getByRole('button', { name: '停止本次运行' }));
	expect(stop).toHaveBeenCalledWith({ id: 'a', run_id: 'new' });
	await user.click(screen.getByRole('button', { name: '运行记录' }));
	expect(screen.getAllByRole('button', { name: '停止本次运行' })).toHaveLength(
		1
	);
});

test('editing a paused task preserves its state without a dialog switch', async () => {
	const user = userEvent.setup();
	const save = vi.fn();
	const task = {
		id: 'a',
		name: '日报',
		workspace: '/ws/husk',
		prompt: '检查',
		schedule: { kind: 'every', interval_secs: 3600 },
		enabled: false,
	};
	mockCommand(
		'agent_session',
		() => ({ tasks: [task], supported: true, running_ids: [] }),
		'automation_list'
	);
	mockCommand('agent_session', () => ({ runs: [] }), 'automation_runs');
	mockCommand(
		'agent_session',
		(args) => {
			save(args?.payload);
			return { task };
		},
		'automation_save'
	);
	renderWithProviders(
		<AutomationsPage
			workspaces={[{ root: '/ws/husk', name: 'husk' }]}
			defaultWorkspace="/ws/husk"
			onClose={vi.fn()}
			onOpenSession={vi.fn()}
		/>
	);
	await user.click(await screen.findByRole('button', { name: '编辑任务' }));
	expect(within(screen.getByRole('dialog')).queryByRole('switch')).toBeNull();
	await user.click(screen.getByRole('button', { name: '保存' }));
	expect(save).toHaveBeenCalledWith(
		expect.objectContaining({ id: 'a', enabled: false })
	);
});

test('empty task list omits duplicate create button when toolbar has add action', async () => {
	mockCommand(
		'agent_session',
		() => ({
			supported: true,
			tasks: [],
			running_ids: [],
			runs_count: 0,
			server_time: 150,
			system_timezone: 'Asia/Shanghai',
			load_error: null,
		}),
		'automation_list'
	);
	mockCommand('agent_session', () => ({ runs: [] }), 'automation_runs');

	renderWithProviders(
		<AutomationsPage
			workspaces={[{ root: '/ws/husk', name: 'husk' }]}
			defaultWorkspace="/ws/husk"
			onClose={vi.fn()}
			onOpenSession={vi.fn()}
		/>
	);

	expect(await screen.findByText('暂无自动任务')).toBeInTheDocument();
	expect(screen.getByRole('button', { name: '添加' })).toBeInTheDocument();
	expect(screen.queryByRole('button', { name: '添加自动任务' })).toBeNull();
});
