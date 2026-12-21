import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { toast } from '@/lib/toast';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { renderWithProviders } from '@/test/render';
import { deferred, mockCommand } from '@/test/tauri';
import { SessionSidebar } from '../index';
import { ComposerBar } from '../../composer-bar';
import { LinkedRootsDialog } from '@/components/linked-roots';

vi.mock('@/lib/toast', () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

const panel = (root = '/a') => (
	<LinkedRootsDialog target={{ root, returnFocus: null }} onClose={vi.fn()} />
);
const layer = (path: string) => [{ path, access: 'read' }];
const button = (name: string) => screen.getByRole('button', { name });

test('a late list cannot overwrite another project', async () => {
	const held = deferred<unknown>();
	mockCommand(
		'agent_session',
		(a) => (a?.path === '/a' ? held.promise : layer('/new')),
		'linked_roots'
	);
	const { rerender } = renderWithProviders(panel());
	rerender(panel('/b'));
	await screen.findByText('/new');
	await act(async () => held.resolve(layer('/old')));
	expect(screen.queryByText('/old')).not.toBeInTheDocument();
	expect(screen.getByText('/new')).toBeInTheDocument();
});

test('a delayed refresh cannot undo a confirmed edit and unavailable entries are removable only', async () => {
	const user = userEvent.setup();
	const slow = deferred<unknown>();
	const linked = { path: '/linked', access: 'readwrite' };
	const gone = { path: '/gone', access: null };
	const rows = [linked, gone];
	const updated = { ...linked, access: 'read' };
	const list = vi
		.fn()
		.mockResolvedValueOnce(rows)
		.mockRejectedValueOnce(new Error('failed'))
		.mockImplementation(() => slow.promise);
	mockCommand('agent_session', list, 'linked_roots');
	mockCommand('agent_session', () => [updated, gone], 'set_link_access');
	const remove = vi
		.fn()
		.mockRejectedValueOnce('try again')
		.mockResolvedValue([updated]);
	mockCommand('agent_session', remove, 'unlink_root');
	renderWithProviders(panel());
	await screen.findByText('/linked');
	expect(screen.queryByText('本会话')).not.toBeInTheDocument();
	expect(screen.getByText('已失效')).toBeInTheDocument();
	expect(button('/linked 的权限')).toHaveTextContent('读写');
	await user.click(screen.getAllByRole('button', { name: '取消关联' })[1]);
	await user.click(await screen.findByRole('button', { name: '重试' }));
	expect(list).toHaveBeenCalledTimes(3);
	await user.click(button('/linked 的权限'));
	await user.click(await screen.findByRole('menuitemradio', { name: '只读' }));
	await waitFor(() =>
		expect(button('/linked 的权限')).toHaveTextContent('只读')
	);
	await act(async () => slow.resolve(rows));
	expect(button('/linked 的权限')).toHaveTextContent('只读');
	await user.click(screen.getAllByRole('button', { name: '取消关联' })[1]);
	expect(remove).toHaveBeenCalledWith(
		expect.objectContaining({ path: '/a', payload: { path: '/gone' } })
	);
	expect(screen.queryByText('/gone')).not.toBeInTheDocument();
});

test('a failed edit and failed reread keep the last confirmed row until retry', async () => {
	const user = userEvent.setup();
	let failure = false;
	mockCommand(
		'agent_session',
		() => {
			if (failure) throw new Error('read failed');
			return layer('/keep');
		},
		'linked_roots'
	);
	mockCommand(
		'agent_session',
		() => {
			throw 'write failed';
		},
		'set_link_access'
	);
	renderWithProviders(panel());
	await screen.findByText('/keep');
	failure = true;
	await user.click(button('/keep 的权限'));
	await user.click(await screen.findByRole('menuitemradio', { name: '读写' }));
	expect(toast.error).toHaveBeenCalledWith('write failed');
	expect(button('/keep 的权限')).toHaveTextContent('只读');
	await screen.findByText('关联目录读取失败');
	failure = false;
	await user.click(button('重试'));
	await waitFor(() =>
		expect(screen.queryByText('关联目录读取失败')).not.toBeInTheDocument()
	);
	expect(screen.getByText('/keep')).toBeInTheDocument();
});

test('an old mutation cannot replace the new workspace or release its busy state', async () => {
	const user = userEvent.setup();
	const previous = deferred<unknown>();
	const current = deferred<unknown>();
	const list = vi.fn((a) => layer(a.path === '/a' ? '/before' : '/after'));
	mockCommand('agent_session', list, 'linked_roots');
	mockCommand(
		'agent_session',
		(a) => (a?.path === '/a' ? previous.promise : current.promise),
		'unlink_root'
	);
	const { rerender } = renderWithProviders(panel(''));
	expect(list).not.toHaveBeenCalled();
	expect(
		screen.queryByRole('button', { name: '添加目录' })
	).not.toBeInTheDocument();
	rerender(panel());
	await screen.findByText('/before');
	await user.click(button('取消关联'));
	rerender(panel('/b'));
	await screen.findByText('/after');
	await user.click(button('取消关联'));
	await act(async () => previous.resolve(layer('/wrong')));
	expect(screen.getByText('/after')).toBeInTheDocument();
	expect(button('取消关联')).toBeDisabled();
	await act(async () => current.resolve([]));
	expect(screen.queryByText('/after')).not.toBeInTheDocument();
});

test('switching while a folder picker is open discards the stale choice', async () => {
	const user = userEvent.setup();
	const dialog = deferred<string>();
	const add = vi.fn(() => layer('/picked'));
	mockCommand('agent_session', () => layer('/keep'), 'linked_roots');
	mockCommand('agent_session', () => dialog.promise, 'pick_link_dir');
	mockCommand('agent_session', add, 'link_root');
	const { rerender } = renderWithProviders(panel());
	await user.click(await screen.findByRole('button', { name: '添加目录' }));
	rerender(panel('/b'));
	await act(async () => dialog.resolve('/picked'));
	expect(add).not.toHaveBeenCalled();
});

test('the composer no longer reads or manages linked directories', () => {
	const list = vi.fn();
	mockCommand('agent_session', list, 'linked_roots');
	renderWithProviders(
		<ComposerBar view={emptyView()} workspaceRoot="/a" sessionKey="/a:1" />
	);
	expect(
		screen.queryByRole('button', { name: '关联工作区' })
	).not.toBeInTheDocument();
	expect(list).not.toHaveBeenCalled();
});

test.each(['context', 'more'])(
	'%s suppresses the project path until a new hover after Escape',
	async (menu) => {
		const user = userEvent.setup();
		renderWithProviders(
			<SessionSidebar
				projects={[
					{
						root: '/workspace/husk',
						name: 'husk',
						current: true,
						last_opened: 0,
						sessions: [],
					},
				]}
				onNew={() => {}}
				onOpenSession={() => {}}
			/>
		);
		const row = button('husk');
		await user.hover(row);
		expect(await screen.findByRole('tooltip')).toHaveTextContent(
			'/workspace/husk'
		);
		if (menu === 'context')
			await user.pointer({ target: row, keys: '[MouseRight]' });
		else await user.click(row.querySelector('[aria-label="项目操作"]')!);
		await screen.findByRole('menuitem', { name: '关联工作区' });
		expect(
			screen.queryByRole('tooltip', { hidden: true })
		).not.toBeInTheDocument();
		await user.keyboard('{Escape}');
		await waitFor(() =>
			expect(screen.queryByRole('menu')).not.toBeInTheDocument()
		);
		await user.unhover(row);
		expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
		await user.hover(row);
		expect(await screen.findByRole('tooltip')).toHaveTextContent(
			'/workspace/husk'
		);
	}
);

test.each(['context', 'more'])(
	'%s manages an empty inactive project without switching',
	async (menu) => {
		const user = userEvent.setup();
		const list = vi.fn(() => []);
		const add = vi.fn(() => layer('/picked'));
		mockCommand('agent_session', list, 'linked_roots');
		mockCommand('agent_session', () => '/picked', 'pick_link_dir');
		mockCommand('agent_session', add, 'link_root');
		const open = vi.fn();
		const projects = ['/a', '/b'].map((root, i) => ({
			root,
			name: root.slice(1),
			current: i === 0,
			last_opened: 0,
			sessions: i
				? []
				: [
						{
							id: 1,
							title: 'current',
							updated_at: i,
							active: true,
							running: false,
							pinned: false,
							preview: '',
						},
					],
		}));
		renderWithProviders(
			<SessionSidebar
				projects={projects}
				activeId={1}
				onNew={() => {}}
				onOpenSession={open}
				onSwitchWorkspace={open}
			/>
		);
		expect(list).not.toHaveBeenCalled();
		await user.pointer({
			target: screen.getAllByText('current')[0],
			keys: '[MouseRight]',
		});
		await screen.findByRole('menuitem', { name: '复制会话 ID' });
		expect(
			screen.queryByRole('menuitem', { name: '关联工作区' })
		).not.toBeInTheDocument();
		await user.keyboard('{Escape}');
		const row = button('b');
		if (menu === 'context')
			await user.pointer({ target: row, keys: '[MouseRight]' });
		else await user.click(row.querySelector('[aria-label="项目操作"]')!);
		await user.click(
			await screen.findByRole('menuitem', { name: '关联工作区' })
		);
		await screen.findByRole('dialog', { name: '关联工作区' });
		expect(list).toHaveBeenCalledWith({ op: 'linked_roots', path: '/b' });
		expect(screen.queryByText('本会话')).not.toBeInTheDocument();
		await user.click(await screen.findByRole('button', { name: '添加目录' }));
		await screen.findByText('/picked');
		expect(add).toHaveBeenCalledWith({
			op: 'link_root',
			path: '/b',
			payload: { path: '/picked', access: 'readwrite' },
		});
		await user.keyboard('{Escape}');
		await waitFor(() => expect(row).toHaveFocus());
		expect(row).toHaveAttribute('aria-expanded', 'false');
		expect(open).not.toHaveBeenCalled();
	}
);
