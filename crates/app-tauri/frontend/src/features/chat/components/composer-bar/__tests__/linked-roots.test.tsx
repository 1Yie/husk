import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { toast } from 'sonner';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { renderWithProviders } from '@/test/render';
import { deferred, mockCommand } from '@/test/tauri';
import { ComposerBar } from '../index';

vi.mock('sonner', () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

const panel = (root = '/a', id = 1) => (
	<ComposerBar
		view={emptyView()}
		workspaceRoot={root}
		sessionKey={`${root}:${id}`}
	/>
);
const layer = (path: string) => ({
	workspace: [],
	session: [{ path, scope: 'session', access: 'read' }],
});
const button = (name: string) => screen.getByRole('button', { name });

test('a late list cannot overwrite another project with the same id', async () => {
	const user = userEvent.setup();
	const held = deferred<unknown>();
	mockCommand(
		'agent_session',
		(a) => (a?.path === '/a' ? held.promise : layer('/new')),
		'linked_roots'
	);
	const { rerender } = renderWithProviders(panel());
	rerender(panel('/b'));
	await user.click(button('关联工作区'));
	await screen.findByText('/new');
	await act(async () => held.resolve(layer('/old')));
	expect(screen.queryByText('/old')).not.toBeInTheDocument();
	expect(screen.getByText('/new')).toBeInTheDocument();
});

test('a delayed refresh cannot undo a confirmed edit and unavailable entries are removable only', async () => {
	const user = userEvent.setup();
	const slow = deferred<unknown>();
	const both = { path: '/both', scope: 'both', access: 'readwrite' };
	const gone = { path: '/gone', scope: 'workspace', access: null };
	const rows = { workspace: [both, gone], session: [] };
	const updated = { ...both, access: 'read' };
	const list = vi
		.fn()
		.mockResolvedValueOnce(rows)
		.mockImplementation(() => slow.promise);
	mockCommand('agent_session', list, 'linked_roots');
	mockCommand(
		'agent_session',
		() => ({ workspace: [updated, gone], session: [] }),
		'set_link_access'
	);
	const remove = vi.fn(() => ({ workspace: [updated], session: [] }));
	mockCommand('agent_session', remove, 'unlink_root');
	renderWithProviders(panel());
	await user.click(button('关联工作区'));
	await screen.findByText('/both');
	expect(screen.getByText('工作区和会话')).toBeInTheDocument();
	expect(screen.getByText('已失效')).toBeInTheDocument();
	expect(button('读写')).toHaveAttribute('aria-pressed', 'true');
	await user.click(button('只读'));
	await waitFor(() =>
		expect(button('只读')).toHaveAttribute('aria-pressed', 'true')
	);
	await act(async () => slow.resolve(rows));
	expect(button('只读')).toHaveAttribute('aria-pressed', 'true');
	await user.click(screen.getAllByRole('button', { name: '取消关联' })[1]);
	expect(remove).toHaveBeenCalledWith(
		expect.objectContaining({ id: 1, path: '/a', payload: { path: '/gone' } })
	);
	expect(screen.queryByText('/gone')).not.toBeInTheDocument();
});

test('a failed edit and failed reread keep the last confirmed row until reopening', async () => {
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
	await user.click(button('关联工作区'));
	await screen.findByText('/keep');
	failure = true;
	await user.click(button('读写'));
	expect(toast.error).toHaveBeenCalledWith('write failed');
	expect(button('只读')).toHaveAttribute('aria-pressed', 'true');
	await screen.findByText('关联目录读取失败，请重新打开菜单');
	failure = false;
	await user.keyboard('{Escape}');
	await waitFor(() => expect(button('关联工作区')).toHaveFocus());
	await user.keyboard('{Enter}');
	await waitFor(() =>
		expect(
			screen.queryByText('关联目录读取失败，请重新打开菜单')
		).not.toBeInTheDocument()
	);
	expect(screen.getByText('/keep')).toBeInTheDocument();
});

test('an old mutation cannot replace the new session or release its busy state', async () => {
	const user = userEvent.setup();
	const previous = deferred<unknown>();
	const current = deferred<unknown>();
	const list = vi.fn((a) => layer(a.id === 1 ? '/before' : '/after'));
	mockCommand('agent_session', list, 'linked_roots');
	mockCommand(
		'agent_session',
		(a) => (a?.id === 1 ? previous.promise : current.promise),
		'unlink_root'
	);
	const { rerender } = renderWithProviders(panel('/a', 0));
	expect(list).not.toHaveBeenCalled();
	expect(
		screen.queryByRole('button', { name: '关联工作区' })
	).not.toBeInTheDocument();
	rerender(panel());
	await user.click(button('关联工作区'));
	await screen.findByText('/before');
	await user.click(button('取消关联'));
	rerender(panel('/a', 2));
	await screen.findByText('/after');
	await user.click(button('取消关联'));
	await act(async () => previous.resolve(layer('/wrong')));
	expect(screen.getByText('/after')).toBeInTheDocument();
	expect(button('取消关联')).toBeDisabled();
	await act(async () => current.resolve({ workspace: [], session: [] }));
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
	await user.click(button('关联工作区'));
	await user.click(button('添加目录'));
	rerender(panel('/a', 2));
	await act(async () => dialog.resolve('/picked'));
	expect(add).not.toHaveBeenCalled();
});
