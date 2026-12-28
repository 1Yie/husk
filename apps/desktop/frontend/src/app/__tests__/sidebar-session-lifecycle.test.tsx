import userEvent from '@testing-library/user-event';
import type { ComponentProps, ReactNode } from 'react';
import {
	act,
	fireEvent,
	render,
	screen,
	waitFor,
} from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { TooltipProvider } from '@/components/ui/tooltip';
import { useSshProjects } from '@/features/terminal/stores/ssh-projects';
import { App } from '../App';
import { streams } from '@/stores/session-stream';
import { useAgentStore } from '@/stores/agent-store';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { deferred, emitTauriEvent, mockCommand, tauri } from '@/test/tauri';
import type { ProjectSessionRow, SidebarSummary } from '@/types';

// Keep the real App, session hook, view store and Tauri boundary. Only replace
// heavy rendering surfaces; these tests exercise boot/navigation/eviction.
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
vi.mock(
	'@/features/chat/components/session-sidebar/index',
	async (importOriginal) => {
		const actual =
			await importOriginal<
				typeof import('@/features/chat/components/session-sidebar/index')
			>();
		return {
			SessionSidebar: (props: ComponentProps<typeof actual.SessionSidebar>) => (
				<>
					<button onClick={props.onNew}>new session</button>
					<button onClick={() => props.onOpenSession('/a', 70)}>open 70</button>
					<button onClick={() => props.onOpenSession('/b', 41)}>
						open b 41
					</button>
					<button onClick={() => props.onOpenSession('/b', 2)}>open b 2</button>
					<actual.SessionSidebar {...props} />
				</>
			),
		};
	}
);
vi.mock('@/components/title-bar', () => ({
	TitleBar: ({ title }: { title: string }) => (
		<div data-testid="active-title">{title}</div>
	),
}));
vi.mock('@/features/chat/components/chat-stream', () => ({
	ChatStream: ({
		loading,
		onLoadOlder,
	}: {
		loading: boolean;
		onLoadOlder?: () => Promise<boolean>;
	}) => (
		<div data-testid="chat-stream" data-loading={String(loading)}>
			<button onClick={onLoadOlder}>load older</button>
		</div>
	),
}));
vi.mock('@/features/chat/components/composer-bar', () => ({
	ComposerBar: ({
		onEnsureSession,
	}: {
		onEnsureSession?: (
			draft: Record<string, unknown>
		) => Promise<number | null>;
	}) => (
		<button data-testid="composer" onClick={() => void onEnsureSession?.({})}>
			send
		</button>
	),
}));
vi.mock('@/features/chat/components/dock', () => ({ SessionDock: () => null }));
vi.mock('@/features/settings/pages/index', () => ({
	SettingsPage: () => null,
}));
vi.mock('@/features/update/hooks/use-update', () => ({
	useStartupUpdateCheck: () => {},
}));
vi.mock('@/features/update/components/update-dialog', () => ({
	UpdateDialog: () => null,
}));
vi.mock('@/features/chat/components/workspace-loading-veil/index', () => ({
	WorkspaceLoadingVeil: ({ visible }: { visible: boolean }) =>
		visible ? <div data-testid="switch-veil" /> : null,
}));
vi.mock('@/components/window-resize-edges', () => ({
	WindowResizeEdges: () => null,
}));

const row = (id: number): ProjectSessionRow => ({
	id,
	title: `session ${id}`,
	preview: '',
	updated_at: id,
	active: true,
	running: false,
	pinned: false,
	archived: false,
});
beforeEach(() => {
	streams.clear();
	useAgentStore.setState(useAgentStore.getInitialState(), true);
});
function install() {
	const state = { active: 2, generation: '1' };
	mockCommand(
		'agent_session',
		() => ({ root: '/a', name: 'a', active: state.active, recents: [] }),
		'workspace_info'
	);
	const summary = (): SidebarSummary => ({
		generation: state.generation,
		projects: [
			{
				root: '/a',
				name: 'a',
				last_opened: 0,
				current: true,
				total: 100,
				archived_total: 0,
			},
		],
		recents: [
			{
				root: '/a',
				project: 'a',
				current: true,
				row: { ...row(70), active: false },
			},
		],
		active: { root: '/a', project: 'a', current: true, row: row(state.active) },
	});
	mockCommand('agent_session', summary, 'sidebar');
	mockCommand(
		'agent_session',
		() => ({
			generation: state.generation,
			root: '/a',
			archived: false,
			rows: [],
			next_cursor: null,
		}),
		'sidebar_page'
	);
	const open = vi.fn((args: Record<string, unknown> | undefined) => {
		state.active = args!.id as number;
		state.generation = String(Number(state.generation) + 1);
		return { active: state.active, history: [] };
	});
	mockCommand('agent_session', open, 'open');
	mockCommand(
		'agent_session',
		() => {
			state.active = 101;
			state.generation = '9';
			return { active: 101 };
		},
		'new'
	);
	return { state, open, summary };
}
const flush = async () => {
	await act(async () => {
		await Promise.resolve();
	});
};

async function confirmSessionAction(op: 'delete' | 'fork') {
	install();
	const target = { root: '/b', session: 2 };
	let pending = false;
	mockCommand(
		'agent_session',
		() => (pending ? { id: 9, target } : null),
		'peek_notification_click'
	);
	const ack = vi.fn(() => {
		pending = false;
		return null;
	});
	mockCommand('agent_session', ack, 'ack_notification_click');
	mockCommand(
		'agent_session',
		() => ({ root: '/b', name: 'b', active: 2, history: [] }),
		'switch_workspace'
	);
	for (const root of ['/a', '/b'])
		useAgentStore.getState().loadView(root, 2, emptyView());
	render(<App />);
	await flush();
	const title = screen
		.getAllByText('session 2')
		.find((node) => node.closest('[role="button"]'))!;
	fireEvent.contextMenu(title);
	await flush();
	fireEvent.click(
		screen.getByRole('menuitem', {
			name: op === 'delete' ? '删除会话' : 'Fork 会话',
		})
	);
	await flush();
	const confirm = screen.getByRole('button', {
		name: op === 'delete' ? '删除' : 'Fork',
	});
	return {
		confirm,
		ack,
		notify: async () => {
			pending = true;
			await act(async () =>
				emitTauriEvent('husk://notification-click', target)
			);
			await flush();
		},
	};
}

test.each(['delete', 'fork'] as const)(
	'a notification invalidates an old %s confirmation',
	async (op) => {
		const { confirm, notify, ack } = await confirmSessionAction(op);
		const mutate = vi.fn();
		mockCommand('agent_session', mutate, op);
		await notify();
		expect(ack).toHaveBeenCalledWith(
			expect.objectContaining({ payload: { id: 9 } })
		);
		expect(useAgentStore.getState()).toMatchObject({
			workspaceRoot: '/b',
			activeId: 2,
		});
		expect(screen.queryByRole('dialog')).toBeNull();
		fireEvent.click(confirm);
		await flush();
		expect(mutate).not.toHaveBeenCalled();
		expect(useAgentStore.getState().views.has('/b:2')).toBe(true);
	}
);

test.each(['delete', 'fork'] as const)(
	'a late %s response cannot select a session in the notified workspace',
	async (op) => {
		const { confirm, notify, ack } = await confirmSessionAction(op);
		const pending = deferred<unknown>();
		const mutate = vi.fn(() => pending.promise);
		mockCommand('agent_session', mutate, op);
		fireEvent.click(confirm);
		await flush();
		await notify();
		await act(async () =>
			pending.resolve(
				op === 'delete'
					? { active: 3, deleted: 2, history: [], warnings: [] }
					: { active: 3, id: 3, history: [] }
			)
		);
		await flush();
		expect(mutate).toHaveBeenCalledWith(
			expect.objectContaining({ path: '/a', id: 2 })
		);
		expect(ack).toHaveBeenCalledOnce();
		expect(useAgentStore.getState()).toMatchObject({
			workspaceRoot: '/b',
			activeId: 2,
		});
		expect(useAgentStore.getState().views.has('/b:2')).toBe(true);
		expect(useAgentStore.getState().views.has('/a:2')).toBe(op === 'fork');
	}
);

test('a rejected deletion keeps the original view and surfaces the error', async () => {
	const { confirm } = await confirmSessionAction('delete');
	mockCommand(
		'agent_session',
		() => Promise.reject('pending Code Mode'),
		'delete'
	);
	fireEvent.click(confirm);
	await flush();
	expect(useAgentStore.getState().views.has('/a:2')).toBe(true);
	expect(
		(await screen.findAllByText(/pending Code Mode/)).length
	).toBeGreaterThan(0);
});

test('a committed deletion evicts only its target when the next view fails', async () => {
	const { confirm } = await confirmSessionAction('delete');
	mockCommand(
		'agent_session',
		() => ({
			active: 3,
			deleted: 2,
			view_failed: true,
			warnings: ['failed to read next view'],
		}),
		'delete'
	);
	fireEvent.click(confirm);
	await flush();
	expect(useAgentStore.getState().views.has('/a:2')).toBe(false);
	expect(useAgentStore.getState().views.has('/b:2')).toBe(true);
	expect(useAgentStore.getState().views.has('/a:3')).toBe(false);
	expect(
		(await screen.findAllByText(/failed to read next view/)).length
	).toBeGreaterThan(0);
});

test.each(['delete', 'fork'] as const)(
	'a confirmed %s mounts the returned session',
	async (op) => {
		const { confirm } = await confirmSessionAction(op);
		mockCommand(
			'agent_session',
			() =>
				op === 'delete'
					? { active: 3, deleted: 2, history: [], warnings: [] }
					: { active: 3, id: 3, history: [] },
			op
		);
		fireEvent.click(confirm);
		await flush();
		expect(useAgentStore.getState()).toMatchObject({
			workspaceRoot: '/a',
			activeId: 3,
		});
		expect(useAgentStore.getState().views.has('/a:3')).toBe(true);
		expect(useAgentStore.getState().views.has('/a:2')).toBe(op === 'fork');
	}
);

test('a late older page cannot prepend to either view after switching projects', async () => {
	install();
	const pending = deferred<unknown>();
	const page = vi.fn(() => pending.promise);
	mockCommand('agent_session', page, 'history_page');
	mockCommand(
		'agent_session',
		() => ({ root: '/b', name: 'b', active: 2, history: [] }),
		'switch_workspace'
	);
	mockCommand(
		'agent_session',
		() => ({ active: 2, history: [], history_total: 4 }),
		'open'
	);
	mockCommand(
		'agent_session',
		() => ({ known_project: true, row: row(2) }),
		'sidebar_row'
	);
	render(<App />);
	await flush();
	fireEvent.click(screen.getByText('load older'));
	await flush();
	expect(page).toHaveBeenCalledWith(
		expect.objectContaining({ path: '/a', id: 2, payload: { before: 4 } })
	);
	fireEvent.click(screen.getByText('open b 2'));
	await flush();
	await act(async () =>
		pending.resolve({ history: [{ role: 'user', content: 'only A' }] })
	);
	await flush();
	for (const key of ['/a:2', '/b:2']) {
		expect(useAgentStore.getState().views.get(key)?.historyStart).toBe(4);
	}
});

test('a rejected cross-project switch keeps both parts of the confirmed selection', async () => {
	const { state, open } = install();
	mockCommand(
		'agent_session',
		() => Promise.reject('switch failed'),
		'switch_workspace'
	);
	render(<App />);
	await flush();
	fireEvent.click(screen.getByText('open b 41'));
	await flush();
	expect(open).toHaveBeenCalledTimes(1);
	expect(useAgentStore.getState()).toMatchObject({
		workspaceRoot: '/a',
		activeId: state.active,
	});
	expect(state.active).toBe(2);
	await waitFor(() =>
		expect(screen.getByTestId('chat-stream')).toHaveAttribute(
			'data-loading',
			'false'
		)
	);
});

test('when open fails after a switch, recover the actual selection from the host', async () => {
	install();
	render(<App />);
	await flush();
	mockCommand(
		'agent_session',
		() => ({ root: '/b', name: 'b', active: 3, history: [] }),
		'switch_workspace'
	);
	mockCommand(
		'agent_session',
		() => ({ root: '/b', name: 'b', active: 3, recents: [] }),
		'workspace_info'
	);
	mockCommand('agent_session', () => Promise.reject('open failed'), 'open');
	fireEvent.click(screen.getByText('open b 41'));
	await flush();
	expect(useAgentStore.getState()).toMatchObject({
		workspaceRoot: '/b',
		activeId: 3,
	});
});

test('a later click back into the first project wins an in-flight switch', async () => {
	const { state, open } = install();
	const pending = deferred<void>();
	let host = '/a';
	const opened: string[] = [];
	mockCommand(
		'agent_session',
		async (args) => {
			const root = String(args?.path);
			if (root === '/b') await pending.promise;
			host = root;
			return { root, name: root, active: 2, history: [] };
		},
		'switch_workspace'
	);
	mockCommand(
		'agent_session',
		(args) => {
			opened.push(host + ':' + args?.id);
			return open(args);
		},
		'open'
	);
	render(<App />);
	await flush();
	fireEvent.click(screen.getByText('open b 41'));
	await flush();
	fireEvent.click(screen.getByText('open 70'));
	await act(async () => pending.resolve());
	await flush();
	expect(opened.at(-1)).toBe('/a:70');
	expect(host).toBe('/a');
	expect(state.active).toBe(70);
	expect(useAgentStore.getState()).toMatchObject({
		workspaceRoot: '/a',
		activeId: 70,
	});
});

test('opening the same numeric id in another project addresses the new root', async () => {
	const { open } = install();
	mockCommand(
		'agent_session',
		() => ({ root: '/b', name: 'b', active: 1, history: [] }),
		'switch_workspace'
	);
	render(<App />);
	await flush();
	fireEvent.click(screen.getByText('open b 2'));
	await flush();
	expect(open).toHaveBeenLastCalledWith(
		expect.objectContaining({ id: 2, path: '/b' })
	);
	expect(useAgentStore.getState()).toMatchObject({
		workspaceRoot: '/b',
		activeId: 2,
	});
});

test('boot restores the independently returned older active row, not the first visible recent', async () => {
	const { open } = install();
	render(<App />);
	await flush();
	expect(open.mock.calls[0][0]?.id).toBe(2);
	expect(useAgentStore.getState().activeId).toBe(2);
	expect(screen.getByTestId('active-title')).toHaveTextContent('session 2');
	expect(
		tauri.invoke.mock.calls.some(([, args]) => args?.op === 'projects')
	).toBe(false);
});

test('leaving an off-page persisted conversation does not delete its cached view', async () => {
	install();
	useAgentStore.getState().loadView('/a', 2, emptyView());
	const exists = vi.fn(() => ({ known_project: true, row: row(2) }));
	mockCommand('agent_session', exists, 'sidebar_row');
	render(<App />);
	await flush();
	fireEvent.click(screen.getByText('open 70'));
	await flush();
	expect(exists).toHaveBeenCalledWith(
		expect.objectContaining({ path: '/a', id: 2 })
	);
	expect(useAgentStore.getState().views.has('/a:2')).toBe(true);
	expect(useAgentStore.getState().activeId).toBe(70);
});

test('new session stays in draft mode until the first send creates it', async () => {
	install();
	useAgentStore.getState().loadView('/a', 2, emptyView());
	useAgentStore.getState().loadView('/b', 2, emptyView());
	render(<App />);
	await flush();
	fireEvent.click(screen.getByText('new session'));
	await flush();
	expect(tauri.invoke.mock.calls.some(([, args]) => args?.op === 'new')).toBe(
		false
	);
	expect(useAgentStore.getState().activeId).toBe(0);
	expect(screen.getByTestId('composer')).toBeInTheDocument();
	expect(screen.getByTestId('chat-stream')).toHaveAttribute(
		'data-loading',
		'false'
	);
	expect(useAgentStore.getState().views.has('/a:2')).toBe(true);
	expect(useAgentStore.getState().views.has('/b:2')).toBe(true);

	fireEvent.click(screen.getByTestId('composer'));
	await flush();
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'new',
		path: '/a',
	});
	expect(useAgentStore.getState().activeId).toBe(101);
	expect(useAgentStore.getState().views.has('/a:101')).toBe(true);
	expect(useAgentStore.getState().views.has('/b:2')).toBe(true);
});

test('switching sessions while in draft mode discards the draft without creating a session', async () => {
	const { open } = install();
	render(<App />);
	await flush();
	open.mockClear();
	fireEvent.click(screen.getByText('new session'));
	await flush();
	expect(useAgentStore.getState().activeId).toBe(0);
	fireEvent.click(screen.getByText('open 70'));
	await flush();
	expect(tauri.invoke.mock.calls.some(([, args]) => args?.op === 'new')).toBe(
		false
	);
	expect(open).toHaveBeenLastCalledWith(
		expect.objectContaining({ path: '/a', id: 70 })
	);
	expect(useAgentStore.getState().activeId).toBe(70);
});

test('archive-only boot resolves to welcome, preserves archive navigation, and new restores a real composer', async () => {
	vi.useFakeTimers();
	const { state, open } = install();
	const archived = { ...row(9), active: false, archived: true };
	const summary = (): SidebarSummary => ({
		generation: state.generation,
		projects: [
			{
				root: '/a',
				name: 'a',
				last_opened: 0,
				current: true,
				total: state.active ? 1 : 0,
				archived_total: 1,
			},
		],
		recents: [],
		active: state.active
			? { root: '/a', project: 'a', current: true, row: row(state.active) }
			: null,
	});
	state.active = 0;
	const startup = deferred<SidebarSummary>();
	mockCommand('agent_session', () => startup.promise, 'sidebar');
	const pages = vi.fn((args: Record<string, unknown> | undefined) => ({
		generation: state.generation,
		root: '/a',
		archived: Boolean((args?.payload as { archived: boolean }).archived),
		rows: (args?.payload as { archived: boolean }).archived ? [archived] : [],
		next_cursor: null,
	}));
	mockCommand('agent_session', pages, 'sidebar_page');
	render(<App />);
	await flush();
	expect(
		screen.queryByText('或从左侧「会话」列表新建')
	).not.toBeInTheDocument();
	await act(async () => {
		startup.resolve(summary());
	});
	await act(async () => {
		await vi.advanceTimersByTimeAsync(80);
	});
	expect(open).not.toHaveBeenCalled();
	expect(useAgentStore.getState().activeId).toBe(0);
	expect(screen.queryByTestId('switch-veil')).not.toBeInTheDocument();
	expect(screen.getByText('或从左侧「会话」列表新建')).toBeInTheDocument();
	expect(screen.queryByTestId('composer')).not.toBeInTheDocument();
	expect(screen.queryByTestId('chat-stream')).not.toBeInTheDocument();
	fireEvent.click(screen.getByRole('button', { name: '已归档 1' }));
	await flush();
	expect(screen.getByText('session 9')).toBeInTheDocument();
	expect(pages.mock.calls.at(-1)?.[0]?.payload).toMatchObject({
		archived: true,
	});
	mockCommand('agent_session', summary, 'sidebar');
	fireEvent.click(screen.getAllByRole('button', { name: '新建会话' }).at(-1)!);
	await flush();
	await act(async () => {
		await vi.advanceTimersByTimeAsync(80);
	});
	expect(useAgentStore.getState().activeId).toBe(0);
	expect(tauri.invoke.mock.calls.some(([, args]) => args?.op === 'new')).toBe(
		false
	);
	expect(screen.getByTestId('composer')).toBeInTheDocument();
	expect(screen.getByTestId('chat-stream')).toHaveAttribute(
		'data-loading',
		'false'
	);
	expect(open).not.toHaveBeenCalled(); // A late boot summary cannot reopen over draft.
	fireEvent.click(screen.getByTestId('composer'));
	await flush();
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'new',
		path: '/a',
	});
	expect(useAgentStore.getState().activeId).toBe(101);
});

test('a failed startup summary is not mistaken for a successful no-active welcome', async () => {
	install();
	mockCommand(
		'agent_session',
		() => Promise.reject(new Error('offline')),
		'sidebar'
	);
	render(<App />);
	await flush();
	expect(
		screen.queryByText('或从左侧「会话」列表新建')
	).not.toBeInTheDocument();
	expect(screen.getByText('会话列表加载失败，重试')).toBeInTheDocument();
});

test('even a workspace-less welcome waits for a successful summary instead of flashing during boot', async () => {
	install();
	mockCommand(
		'agent_session',
		() => ({ root: '', name: '', recents: [] }),
		'workspace_info'
	);
	const startup = deferred<SidebarSummary>();
	mockCommand('agent_session', () => startup.promise, 'sidebar');
	render(<App />);
	await flush();
	expect(
		screen.queryByRole('button', { name: '创建项目…' })
	).not.toBeInTheDocument();
	await act(async () => {
		startup.resolve({
			generation: 'empty',
			projects: [],
			recents: [],
			active: null,
		});
	});
	expect(screen.getByRole('button', { name: '创建项目…' })).toBeInTheDocument();
	expect(screen.queryByTestId('composer')).not.toBeInTheDocument();
});

test('switching back from office without projects returns to welcome without a dialog', async () => {
	install();
	let office = false;
	mockCommand(
		'agent_session',
		() => ({
			root: office ? '/office' : '',
			name: office ? '工作' : '',
			office_root: '/office',
			is_office: office,
			active: 0,
			recents: [],
		}),
		'workspace_info'
	);
	mockCommand(
		'agent_session',
		() => ({
			generation: office ? 'office' : 'welcome',
			projects: [
				{
					root: '/office',
					name: '工作',
					current: office,
					office: true,
					last_opened: 0,
					total: 0,
					archived_total: 0,
				},
			],
			recents: [],
			active: null,
		}),
		'sidebar'
	);
	mockCommand(
		'agent_session',
		() => {
			office = true;
			return { root: '/office', name: '工作', active: 0, history: [] };
		},
		'switch_workspace'
	);
	mockCommand(
		'agent_session',
		() => {
			office = false;
		},
		'leave_office'
	);
	render(<App />);
	await flush();
	const build = screen.getByRole('button', { name: '切换到编程模式' });
	expect(build).toHaveAttribute('aria-pressed', 'true');
	fireEvent.click(screen.getByRole('button', { name: '切换到工作模式' }));
	await flush();
	expect(build).toHaveAttribute('aria-pressed', 'false');
	fireEvent.click(build);
	await flush();
	expect(build).toHaveAttribute('aria-pressed', 'true');
	expect(screen.getByRole('button', { name: '创建项目…' })).toBeVisible();
	expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
	expect(useAgentStore.getState().workspaceRoot).toBe('');
});

test('removing the last project while drafting restores the workspace picker', async () => {
	install();
	render(<App />);
	await flush();
	fireEvent.click(screen.getByText('new session'));
	await flush();
	expect(screen.getByTestId('composer')).toBeInTheDocument();
	mockCommand(
		'agent_session',
		() => ({ removed_active: true }),
		'remove_workspace'
	);
	mockCommand(
		'agent_session',
		() => ({ root: '', name: '', recents: [] }),
		'workspace_info'
	);
	mockCommand(
		'agent_session',
		() => ({
			generation: 'removed',
			projects: [],
			recents: [],
			active: null,
		}),
		'sidebar'
	);
	fireEvent.contextMenu(screen.getByRole('button', { name: '项目操作' }));
	await flush();
	fireEvent.click(screen.getByRole('menuitem', { name: '移除项目' }));
	await flush();
	fireEvent.click(screen.getByRole('button', { name: '移除' }));
	await flush();
	expect(screen.getByRole('button', { name: '创建项目…' })).toBeVisible();
	expect(screen.queryByTestId('composer')).not.toBeInTheDocument();
});

test('a local active pointer is not replaced by an older successful no-active summary', async () => {
	install();
	useAgentStore.setState({ activeId: 101 });
	mockCommand(
		'agent_session',
		() => ({
			generation: 'old',
			projects: [
				{
					root: '/a',
					name: 'a',
					current: true,
					last_opened: 0,
					total: 0,
					archived_total: 1,
				},
			],
			recents: [],
			active: null,
		}),
		'sidebar'
	);
	render(<App />);
	await flush();
	expect(useAgentStore.getState().activeId).toBe(101);
	expect(
		screen.queryByText('或从左侧「会话」列表新建')
	).not.toBeInTheDocument();
	expect(screen.getByTestId('composer')).toBeInTheDocument();
});

test('renaming a bounded sidebar title reads and saves the complete Unicode title on demand', async () => {
	const { summary } = install();
	const fullTitle = '中文🙂 long title '.repeat(100);
	const displayTitle = [...fullTitle].slice(0, 512).join('');
	mockCommand(
		'agent_session',
		() => {
			const s = summary();
			s.active!.row.title = displayTitle;
			return s;
		},
		'sidebar'
	);
	const title = vi.fn(() => ({ title: fullTitle }));
	const save = vi.fn(() => ({ renamed: true }));
	mockCommand('agent_session', title, 'session_title');
	mockCommand('agent_session', save, 'rename');
	render(<App />);
	await flush();
	expect(title).not.toHaveBeenCalled();
	const sidebarTitle = screen
		.getAllByText(displayTitle)
		.find((el) => el.closest('[role="button"]'))!;
	fireEvent.contextMenu(sidebarTitle);
	await flush();
	fireEvent.click(screen.getByRole('menuitem', { name: '重命名' }));
	await flush();
	expect(title).toHaveBeenCalledWith(
		expect.objectContaining({ path: '/a', id: 2 })
	);
	expect(screen.getByRole('textbox')).toHaveValue(fullTitle);
	fireEvent.click(screen.getByRole('button', { name: '保存' }));
	await flush();
	expect(save).toHaveBeenCalledWith(
		expect.objectContaining({
			path: '/a',
			id: 2,
			payload: { title: fullTitle },
		})
	);
});

test('workspace creation stays in the form until confirmed and submits one complete selection', async () => {
	install();
	const user = userEvent.setup();
	const primary = vi.fn(() => ({
		path: '/fresh',
		name: '已有项目',
		links: saved,
	}));
	const switchProject = vi.fn(() => ({
		root: '/fresh',
		name: 'fresh',
		active: 1,
		history: [],
	}));
	const saved = [{ path: '/saved', access: 'read' }];
	mockCommand('agent_session', primary, 'pick_workspace_dir');

	mockCommand('agent_session', () => '/extra', 'pick_link_dir');
	mockCommand('agent_session', switchProject, 'switch_workspace');
	render(
		<TooltipProvider>
			<App />
		</TooltipProvider>
	);
	await flush();
	const click = async (name: string) =>
		user.click(await screen.findByRole('button', { name }));
	await click('创建项目');
	expect(primary).not.toHaveBeenCalled();
	expect(screen.getByRole('button', { name: '创建' })).toBeDisabled();
	await click('添加');
	await screen.findByText('saved');
	await click('添加文件夹');
	await screen.findByText('extra');
	expect(screen.getByLabelText('项目名称')).toHaveValue('已有项目');
	await click('移除主目录及列表中的关联目录');
	expect(screen.queryByText('extra')).not.toBeInTheDocument();
	expect(screen.getByRole('button', { name: '创建' })).toBeDisabled();
	await click('取消');
	expect(switchProject).not.toHaveBeenCalled();
	await click('创建项目');
	expect(screen.queryByText('extra')).not.toBeInTheDocument();
	await user.type(screen.getByLabelText('项目名称'), '  编辑器  ');
	await click('添加');
	await screen.findByText('saved');
	await click('添加文件夹');
	await click('/extra 的权限');
	await user.click(await screen.findByRole('menuitemradio', { name: '只读' }));
	expect(switchProject).not.toHaveBeenCalled();
	await click('创建');
	await waitFor(() =>
		expect(switchProject).toHaveBeenCalledWith({
			op: 'switch_workspace',
			path: '/fresh',
			payload: {
				sidebar: true,
				links: {
					name: '编辑器',
					before: saved,
					after: [...saved, { path: '/extra', access: 'read' }],
				},
			},
		})
	);
	expect(
		screen.queryByRole('dialog', { name: '创建项目' })
	).not.toBeInTheDocument();
});

test('project source menu keeps addresses separate and waits for the selected directory', async () => {
	install();
	const user = userEvent.setup();
	const pick = vi
		.fn((): string | null => null)
		.mockReturnValueOnce('/mnt/work')
		.mockReturnValueOnce('/src');
	const prepare = vi.fn((args?: Record<string, unknown>) => ({
		path: args?.path === '/src' ? '/src/repo' : args?.path,
		name: null,
		links: [],
	}));
	mockCommand('agent_session', prepare, 'prepare_workspace_dir');
	mockCommand('agent_session', pick, 'pick_workspace_dir');
	const activate = vi.fn();
	mockCommand('agent_session', activate, 'switch_workspace');
	render(
		<TooltipProvider>
			<App />
		</TooltipProvider>
	);
	await flush();
	const click = async (name: string | RegExp) =>
		user.click(await screen.findByRole('button', { name }));
	const choose = async (name: string) => {
		await click(/^工作区来源/);
		await user.click(await screen.findByRole('menuitemradio', { name }));
	};
	await click('创建项目');
	const expectPrompt = (prompt: string) =>
		expect(
			screen.getByRole('button', { name: /^工作区来源/ })
		).toHaveTextContent(prompt);
	expectPrompt('在此电脑上添加文件夹');
	await choose('SSH');
	expectPrompt('通过 SSH 连接远程文件夹');
	expect(screen.queryByText('选择本地空文件夹')).not.toBeInTheDocument();
	await click('挂载到本地');
	expect(screen.getByRole('button', { name: '挂载并添加' })).toBeDisabled();
	await click('选择本地空文件夹');
	expect(pick).toHaveBeenLastCalledWith({
		op: 'pick_workspace_dir',
		payload: { source: 'ssh' },
	});
	expect(screen.getByText('/mnt/work')).toBeInTheDocument();
	await user.type(screen.getByLabelText('SSH 目录地址'), 'dev@build:/work');
	await choose('Git');
	expectPrompt('从 Git 仓库克隆到本地');
	expect(screen.getByLabelText('Git 仓库地址')).toHaveValue('');
	await user.type(
		screen.getByLabelText('Git 仓库地址'),
		' https://example.org/repo.git '
	);
	expect(screen.getByRole('button', { name: '克隆并添加' })).toBeDisabled();
	await click('选择本地父目录');
	expect(pick).toHaveBeenLastCalledWith({
		op: 'pick_workspace_dir',
		payload: { source: 'git' },
	});
	await click(/更改/);
	expect(screen.getByRole('button', { name: /更改/ })).toHaveTextContent(
		'/src/repo'
	);
	expect(prepare).not.toHaveBeenCalled();
	await click('克隆并添加');
	expect(prepare).toHaveBeenLastCalledWith({
		op: 'prepare_workspace_dir',
		path: '/src',
		payload: { source: 'git', address: 'https://example.org/repo.git' },
	});
	await screen.findByText('repo');
	await choose('SSH');
	expect(screen.getByText('/mnt/work')).toBeInTheDocument();
	await click('挂载并添加');
	expect(prepare).toHaveBeenLastCalledWith({
		op: 'prepare_workspace_dir',
		path: '/mnt/work',
		payload: { source: 'ssh', address: 'dev@build:/work' },
	});
	await screen.findByText('work');
	await choose('网络共享');
	expectPrompt('从网络共享添加文件夹');
	expect(screen.getByRole('region', { name: '工作区' })).toBeInTheDocument();
	await click('已挂载');
	await click('选择已挂载的文件夹');
	expect(pick).toHaveBeenLastCalledWith({
		op: 'pick_workspace_dir',
		payload: { source: 'remote' },
	});
	expect(screen.getByRole('button', { name: '创建' })).toBeEnabled();
	expect(activate).not.toHaveBeenCalled();
});

test('promoting a folder reads its grants and keeps newly chosen siblings', async () => {
	install();
	const user = userEvent.setup();
	const saved = [{ path: '/other', access: 'read' }];
	mockCommand(
		'agent_session',
		() => ({
			path: '/one',
			name: null,
			links: [{ path: '/old', access: 'readwrite' }],
		}),
		'pick_workspace_dir'
	);
	mockCommand(
		'agent_session',
		vi.fn().mockReturnValueOnce('/two').mockReturnValueOnce('/three'),
		'pick_link_dir'
	);
	mockCommand(
		'agent_session',
		() => ({ path: '/two', name: '新主目录', links: saved }),
		'workspace_setup'
	);
	const activate = vi.fn(() => ({
		root: '/two',
		name: '新主目录',
		active: 1,
		history: [],
	}));
	mockCommand('agent_session', activate, 'switch_workspace');
	render(
		<TooltipProvider>
			<App />
		</TooltipProvider>
	);
	await flush();
	const click = async (name: string) =>
		user.click(await screen.findByRole('button', { name }));
	await click('创建项目');
	await click('添加');
	await click('添加文件夹');
	await click('添加文件夹');
	await click('将 /two 设为主目录');
	await screen.findByDisplayValue('新主目录');
	expect(activate).not.toHaveBeenCalled();
	await click('创建');
	expect(activate).toHaveBeenCalledWith({
		op: 'switch_workspace',
		path: '/two',
		payload: {
			sidebar: true,
			links: {
				before: saved,
				after: [
					...saved,
					{ path: '/one', access: 'read' },
					{ path: '/three', access: 'readwrite' },
				],
			},
		},
	});
});
test('remote SSH opens the saved terminal directly without picking or activating a local folder', async () => {
	install();
	const user = userEvent.setup();
	const pick = vi.fn();
	const activate = vi.fn();
	mockCommand('agent_session', pick, 'pick_workspace_dir');
	mockCommand('agent_session', activate, 'switch_workspace');
	render(
		<TooltipProvider>
			<App />
		</TooltipProvider>
	);
	await flush();
	await user.click(await screen.findByRole('button', { name: '创建项目' }));
	await user.click(await screen.findByRole('button', { name: /^工作区来源/ }));
	await user.click(await screen.findByRole('menuitemradio', { name: 'SSH' }));
	await user.type(screen.getByLabelText('SSH 目录地址'), 'dev@build:/work');
	await user.click(screen.getByRole('button', { name: '连接远程终端' }));
	expect(useSshProjects.getState().pending).toEqual({
		address: 'dev@build:/work',
		name: 'work',
	});
	expect(pick).not.toHaveBeenCalled();
	expect(activate).not.toHaveBeenCalled();
	await user.click(
		await screen.findByRole('button', { name: '移除 SSH 项目 work' })
	);
	expect(useSshProjects.getState().projects).toHaveLength(0);
});

test('the project menu previews the new primary without switching or granting access on cancel', async () => {
	install();
	const user = userEvent.setup();
	const activate = vi.fn();
	const grant = vi.fn();
	mockCommand('agent_session', activate, 'switch_workspace');
	mockCommand('agent_session', grant, 'link_root');
	mockCommand(
		'agent_session',
		() => [{ path: '/b', access: 'read' }],
		'linked_roots'
	);
	mockCommand(
		'agent_session',
		() => ({ path: '/b', name: 'Project B', links: [] }),
		'workspace_setup'
	);
	render(
		<TooltipProvider>
			<App />
		</TooltipProvider>
	);
	await flush();
	const row = await screen.findByRole('button', { name: 'a 100' });
	await user.pointer({ target: row, keys: '[MouseRight]' });
	await user.click(await screen.findByRole('menuitem', { name: '关联工作区' }));
	await user.click(
		await screen.findByRole('button', { name: '将 /b 设为主目录' })
	);
	await screen.findByRole('dialog', { name: '设置主目录' });
	expect(screen.getByLabelText('项目名称')).toHaveValue('Project B');
	expect(screen.getByRole('button', { name: '/a 的权限' })).toHaveTextContent(
		'只读'
	);
	await user.click(screen.getByRole('button', { name: '取消' }));
	expect(activate).not.toHaveBeenCalled();
	expect(grant).not.toHaveBeenCalled();
});

test('Remote waits for a folder selection after handing SMB sign-in to the system', async () => {
	install();
	const user = userEvent.setup();
	const handoff = vi.fn();
	const pick = vi.fn(() => ({
		path: '/Volumes/projects/demo',
		name: null,
		links: [],
	}));
	const activate = vi.fn();
	mockCommand('agent_session', handoff, 'open_workspace_share');
	mockCommand('agent_session', pick, 'pick_workspace_dir');
	mockCommand('agent_session', activate, 'switch_workspace');
	render(
		<TooltipProvider>
			<App />
		</TooltipProvider>
	);
	await flush();
	const click = async (name: string | RegExp) =>
		user.click(await screen.findByRole('button', { name }));
	await click('创建项目');
	await click(/^工作区来源/);
	await user.click(
		await screen.findByRole('menuitemradio', { name: '网络共享' })
	);
	expect(screen.getByRole('button', { name: '在系统中连接' })).toBeDisabled();
	await user.type(
		screen.getByLabelText('SMB 共享地址'),
		' smb://nas/projects '
	);
	await click('在系统中连接');
	expect(handoff).toHaveBeenCalledWith({
		op: 'open_workspace_share',
		payload: { address: 'smb://nas/projects' },
	});
	expect(pick).not.toHaveBeenCalled();
	expect(screen.getByRole('button', { name: '创建' })).toBeDisabled();
	await click('选择已挂载的文件夹');
	await screen.findByText('demo');
	expect(screen.getByRole('button', { name: '创建' })).toBeEnabled();
	expect(activate).not.toHaveBeenCalled();
});

test('focus repairs a lost terminal event without selecting or restarting the actor', async () => {
	vi.useFakeTimers();
	const { open } = install();
	const stream = { instance: 4, sequence: 7, running: false, conflict: false };
	mockCommand('agent_session', () => ({ stream }), 'stream_status');
	const recover = vi.fn(() => ({
		active: 2,
		history: [
			{ role: 'user', content: 'saved question' },
			{ role: 'assistant', content: 'saved answer' },
		],
		stream,
		revision: 'rev7',
	}));
	mockCommand('agent_session', recover, 'recover_view');
	render(<App />);
	await flush();
	await act(async () => {
		await vi.advanceTimersByTimeAsync(100);
	});
	expect(screen.getByTestId('chat-stream')).toHaveAttribute(
		'data-loading',
		'false'
	);
	const current = () => useAgentStore.getState().views.get('/a:2');
	streams.snapshot('/a:2', { ...stream, running: true, sequence: 6 });
	act(() =>
		useAgentStore.setState((s) => ({
			views: new Map(s.views).set('/a:2', {
				...emptyView(),
				state: 'ScanningWorkspace',
				streaming: true,
			}),
		}))
	);
	fireEvent.focus(window);
	await flush();
	expect(current()?.historyRevision).toBe('rev7');
	expect(current()?.items.at(-1)).toMatchObject({ text: 'saved answer' });
	expect(current()?.streaming).toBeFalsy();
	expect(open).toHaveBeenCalledTimes(1);
	fireEvent.focus(window);
	await flush();
	expect(recover).toHaveBeenCalledTimes(1);
});

test('a conflict needs an explicit discard and replaces the stale buffer', async () => {
	install();
	let conflict = true;
	const open = vi.fn((args?: Record<string, unknown>) => {
		if ((args?.payload as { discard_conflict?: boolean })?.discard_conflict)
			conflict = false;
		return {
			active: 2,
			history: [{ role: 'user', content: conflict ? 'stale' : 'new history' }],
			stream: {
				instance: conflict ? 4 : 5,
				sequence: 0,
				running: false,
				conflict,
			},
		};
	});
	mockCommand('agent_session', open, 'open');
	render(<App />);
	expect(
		await screen.findByRole('button', { name: '保留本地副本' })
	).toBeVisible();
	fireEvent.click(
		screen.getByRole('button', { name: '放弃本地更改并重新加载' })
	);
	await waitFor(() =>
		expect(useAgentStore.getState().views.get('/a:2')?.instance).toBe(5)
	);
	expect(useAgentStore.getState().views.get('/a:2')?.items[0]).toMatchObject({
		text: 'new history',
	});
	expect(screen.queryByText('保留本地副本')).toBeNull();
});

test('dropView and dropWorkspaceViews clear stream cursors and browser storage keys', () => {
	const store = useAgentStore.getState();
	store.loadView('/a', 2, emptyView());
	store.loadView('/a', 3, emptyView());
	store.loadView('/ab', 2, emptyView());
	streams.snapshot('/a:2', {
		instance: 1,
		sequence: 5,
		running: false,
		conflict: false,
	});
	streams.snapshot('/a:3', {
		instance: 1,
		sequence: 7,
		running: false,
		conflict: false,
	});
	streams.snapshot('/ab:2', {
		instance: 1,
		sequence: 9,
		running: false,
		conflict: false,
	});
	sessionStorage.setItem('husk.browser.["/a",2]', 'open');
	sessionStorage.setItem('husk.browser.["/a",3]', 'open');
	sessionStorage.setItem('husk.browser.["/ab",2]', 'open');

	store.dropView('/a', 2);
	expect(useAgentStore.getState().views.has('/a:2')).toBe(false);
	expect(
		streams.newer('/a:2', {
			instance: 1,
			sequence: 1,
			running: false,
			conflict: false,
		})
	).toBe(false);
	expect(sessionStorage.getItem('husk.browser.["/a",2]')).toBeNull();
	expect(sessionStorage.getItem('husk.browser.["/a",3]')).toBe('open');

	store.dropWorkspaceViews('/a');
	expect(useAgentStore.getState().views.has('/a:3')).toBe(false);
	expect(useAgentStore.getState().views.has('/ab:2')).toBe(true);
	expect(
		streams.newer('/a:3', {
			instance: 1,
			sequence: 1,
			running: false,
			conflict: false,
		})
	).toBe(false);
	expect(
		streams.newer('/ab:2', {
			instance: 1,
			sequence: 1,
			running: false,
			conflict: false,
		})
	).toBe(true);
	expect(sessionStorage.getItem('husk.browser.["/a",3]')).toBeNull();
	expect(sessionStorage.getItem('husk.browser.["/ab",2]')).toBe('open');
	sessionStorage.clear();
});

test('archiving the active session switches away when the backend returns a replacement', async () => {
	const { open } = install();
	mockCommand(
		'agent_session',
		() => ({ archived: true, switched: true, active: 70, warnings: [] }),
		'archive'
	);
	render(<App />);
	await flush();
	const title = screen
		.getAllByText('session 2')
		.find((node) => node.closest('[role="button"]'))!;
	fireEvent.contextMenu(title);
	await flush();
	fireEvent.click(screen.getByRole('menuitem', { name: '归档' }));
	await flush();
	fireEvent.click(screen.getByRole('button', { name: '归档' }));
	await flush();
	expect(useAgentStore.getState().activeId).toBe(70);
	expect(open).toHaveBeenLastCalledWith(
		expect.objectContaining({ path: '/a', id: 70 })
	);
});

test('re-clicking new session enters draft mode without reloading or creating on the host', async () => {
	const { state } = install();
	const activeChildren = vi.fn(() => ({ children: [], approvals: [] }));
	mockCommand('agent_session', activeChildren, 'active_children');
	mockCommand(
		'agent_session',
		() => {
			state.active = 2;
			return { active: 2 };
		},
		'new'
	);
	render(<App />);
	await flush();
	activeChildren.mockClear();
	fireEvent.click(screen.getByText('new session'));
	await flush();
	fireEvent.click(screen.getByText('new session'));
	await flush();
	expect(activeChildren).not.toHaveBeenCalled();
	expect(tauri.invoke.mock.calls.some(([, args]) => args?.op === 'new')).toBe(
		false
	);
	expect(useAgentStore.getState().activeId).toBe(0);
});
