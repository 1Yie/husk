import { SURFACE_FROSTED } from '@/lib/theme';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { test, expect, vi } from 'vitest';
import { mockCommand } from '@/test/tauri';
import { WorkspaceNavigationContext } from '@/lib/workspace-navigation';
import { registerCommand } from '@/lib/command-registry';
import { rememberFile } from '@/features/workspace-files/lib/recent-files';
import { GlobalSearch } from './index';

const empty = { files: [], hits: [], sessions: [], more: false, skipped: 0 };
function mount() {
	const openFile = vi.fn(),
		onSession = vi.fn(),
		onClose = vi.fn();
	mockCommand(
		'agent_session',
		() =>
			['alpha', 'beta'].map((name, i) => ({
				name,
				root: '/' + name,
				sessions: [
					{
						id: 3,
						title: 'Chat ' + name,
						updated_at: i,
						preview: 'content ' + i,
					},
				],
			})),
		'projects'
	);
	render(
		<WorkspaceNavigationContext.Provider
			value={{ root: '/alpha', linked: [], openFile, openWeb: vi.fn() }}
		>
			<GlobalSearch root="/alpha" onClose={onClose} onSession={onSession} />
		</WorkspaceNavigationContext.Provider>
	);
	const input = screen.getByRole('combobox');
	return {
		openFile,
		onSession,
		onClose,
		input,
		query: (value: string) => fireEvent.change(input, { target: { value } }),
	};
}
test('searches previews across projects and opens by workspace and session', async () => {
	const { input, query, onSession, onClose } = mount();
	expect(input).toHaveFocus();
	await screen.findByText('Chat beta');
	fireEvent.keyDown(input, { key: 'Tab' });
	expect(screen.getByRole('button', { name: '聊天' })).toHaveAttribute(
		'aria-pressed',
		'true'
	);
	mockCommand(
		'agent_session',
		() => ({
			...empty,
			sessions: [
				{
					root: '/beta',
					project: 'beta',
					id: 3,
					title: 'Chat beta',
					excerpt: 'older content 1',
				},
			],
		}),
		'global_search'
	);
	query('CONTENT 1');
	await screen.findByText('older content 1');
	expect(screen.queryByText('Chat alpha')).toBeNull();
	fireEvent.keyDown(input, { key: 'Enter', isComposing: true });
	expect(onSession).not.toHaveBeenCalled();
	fireEvent.keyDown(input, { key: 'Enter' });
	expect(onSession).toHaveBeenCalledWith('/beta', 3);
	expect(onClose).toHaveBeenCalledOnce();
});
test('runs the selected shortcut and keeps file history scoped to the root', async () => {
	const open = vi.fn();
	const dispose = registerCommand('terminal', open);
	try {
		rememberFile('/alpha', 'a.ts');
		rememberFile('/beta', 'b.ts');
		const { input } = mount();
		await screen.findByText('Chat beta');
		expect(screen.getByText('a.ts')).toBeVisible();
		expect(screen.queryByText('b.ts')).toBeNull();
		expect(screen.queryByText('快捷操作')).toBeNull();
		fireEvent.click(screen.getByRole('button', { name: '操作' }));
		expect(screen.queryByText('打开文件夹')).toBeNull();
		expect(screen.queryByText('新对话')).toBeNull();
		fireEvent.keyDown(input, { key: 'ArrowDown' });
		fireEvent.keyDown(input, { key: 'Enter' });
		expect(open).toHaveBeenCalledOnce();
	} finally {
		dispose();
	}
});
test('file and text selections use the workspace preview and exact line', async () => {
	const search = vi.fn(({ payload }) =>
		payload.scope === 'files'
			? { ...empty, files: ['src/example.ts'] }
			: {
					...empty,
					hits: [
						{ path: 'src/demo.ts', line: 27, excerpt: 'const example = true' },
					],
				}
	);
	mockCommand('agent_session', search, 'global_search');
	const { query, openFile } = mount();
	fireEvent.click(screen.getByRole('button', { name: '文件' }));
	query('example');
	fireEvent.click(await screen.findByTitle('src/example.ts'));
	expect(openFile).toHaveBeenCalledWith({ path: 'src/example.ts' });
	expect(search.mock.calls[0][0].payload.scope).toBe('files');
	fireEvent.click(screen.getByRole('button', { name: '文本' }));
	fireEvent.click(await screen.findByText('const example = true'));
	expect(openFile).toHaveBeenLastCalledWith({ path: 'src/demo.ts', line: 27 });
});
test('older responses never replace the new query', async () => {
	let finish!: (rows: unknown) => void;
	const old = new Promise<unknown>((resolve) => {
		finish = resolve;
	});
	const list = vi
		.fn()
		.mockReturnValueOnce(old)
		.mockResolvedValue({ ...empty, files: ['two.ts'] });
	mockCommand('agent_session', list, 'global_search');
	const cancel = vi.fn();
	mockCommand('agent_session', cancel, 'cancel_search');
	const { query } = mount();
	fireEvent.click(screen.getByRole('button', { name: '文件' }));
	query('one');
	await waitFor(() => expect(list).toHaveBeenCalled());
	query('two');
	await screen.findByText('two.ts');
	expect(cancel.mock.calls[0][0].payload.ticket).toBe(
		list.mock.calls[0][0].payload.ticket
	);
	finish({ ...empty, files: ['one.ts'] });
	await waitFor(() => expect(screen.getByText('two.ts')).toBeVisible());
	expect(screen.queryByText('one.ts')).toBeNull();
});

test('clearing a search keeps keyboard navigation in the current category', async () => {
	const { input, query } = mount();
	await screen.findByText('Chat beta');
	fireEvent.click(screen.getByRole('button', { name: '聊天' }));
	query('alpha');
	expect(screen.queryByText('Chat beta')).toBeNull();
	const clear = screen.getByRole('button', { name: '清除搜索' });
	clear.focus();
	fireEvent.click(clear);
	expect(input).toHaveFocus();
	expect(input).toHaveValue('');
	expect(screen.getByText('Chat beta')).toBeVisible();
	expect(screen.getByRole('button', { name: '聊天' })).toHaveAttribute(
		'aria-pressed',
		'true'
	);
});

test('keeps the frosted search dialog and scope controls above the results', async () => {
	const { input } = mount();
	await screen.findByText('Chat beta');
	const panel = screen.getByRole('dialog', { name: '全局搜索' });
	expect(input).toHaveAttribute('placeholder', '搜索...');
	expect(panel).toHaveClass(...SURFACE_FROSTED.split(' '), 'shadow-popup');
	expect(panel).not.toHaveClass('bg-card');
	expect(panel).not.toHaveClass('dark:bg-card');
	expect(panel).not.toHaveClass('before:bg-inherit');
	const scopes = screen.getByRole('group', { name: '搜索范围' });
	expect(scopes.nextElementSibling).toBe(screen.getByRole('listbox'));
});

test('appends the next page and matches abbreviated commands', async () => {
	const search = vi
		.fn()
		.mockResolvedValueOnce({ ...empty, files: ['first.ts'], more: true })
		.mockResolvedValue({ ...empty, files: ['second.ts'] });
	mockCommand('agent_session', search, 'global_search');
	const { query } = mount();
	fireEvent.click(screen.getByRole('button', { name: '文件' }));
	query('ts');
	await screen.findByText('first.ts');
	fireEvent.scroll(screen.getByRole('listbox'));
	await screen.findByText('second.ts');
	expect(screen.getByText('first.ts')).toBeVisible();
	expect(search.mock.calls[1][0].payload.offset).toBe(1);
	fireEvent.click(screen.getByRole('button', { name: '操作' }));
	query('trml');
	expect(screen.getByText('终端')).toBeVisible();
	expect(screen.queryByText('插件')).toBeNull();
});

test('all displays names before text and cancels both pending lanes on close', async () => {
	const search = vi.fn(({ payload }) =>
		payload.scope === 'files'
			? { ...empty, files: ['index.ts'] }
			: new Promise(() => {})
	);
	const cancel = vi.fn();
	mockCommand('agent_session', search, 'global_search');
	mockCommand('agent_session', cancel, 'cancel_search');
	const view = render(<GlobalSearch root="/alpha" onClose={() => {}} />);
	fireEvent.change(screen.getByRole('combobox'), {
		target: { value: 'index' },
	});
	await screen.findByText('index.ts');
	await waitFor(() => expect(search).toHaveBeenCalledTimes(3));
	expect(screen.getByRole('listbox')).toHaveAttribute('aria-busy', 'true');
	view.rerender(<GlobalSearch open={false} root="/alpha" onClose={() => {}} />);
	await waitFor(() =>
		expect(
			cancel.mock.calls.map(([args]) => args.payload.scope).sort()
		).toEqual(['chats', 'text'])
	);
});

test('continues a cold index with the original cancellable ticket', async () => {
	const search = vi
		.fn()
		.mockResolvedValueOnce({ indexing: true })
		.mockResolvedValue({
			...empty,
			hits: [{ path: 'src/main.rs', line: 9, excerpt: '检索完成' }],
		});
	mockCommand('agent_session', search, 'global_search');
	const { query } = mount();
	fireEvent.click(screen.getByRole('button', { name: '文本' }));
	query('检索');
	await screen.findByText('检索完成');
	expect(search).toHaveBeenCalledTimes(2);
	expect(search.mock.calls[0][0].payload).toEqual(
		search.mock.calls[1][0].payload
	);
});

test('hover only highlights a clipped row, while arrow keys reveal it', async () => {
	const { input } = mount();
	await screen.findByText('Chat beta');
	fireEvent.click(screen.getByRole('button', { name: '聊天' }));
	const box = screen.getByRole('listbox');
	const [first, second] = screen.getAllByRole('option');
	Object.defineProperty(box, 'clientHeight', { value: 48 });
	for (const [i, row] of [first, second].entries()) {
		Object.defineProperties(row, {
			offsetTop: { value: i * 36 },
			offsetHeight: { value: 36 },
		});
	}
	box.scrollTop = 12;
	function hover(row: HTMLElement) {
		const event = new MouseEvent('mousemove', { bubbles: true });
		Object.defineProperty(event, 'movementY', { value: 1 });
		fireEvent(row, event);
		expect(row).toHaveAttribute('aria-selected', 'true');
		expect(box.scrollTop).toBe(12);
	}
	hover(second);
	hover(first);
	fireEvent.keyDown(input, { key: 'ArrowDown' });
	expect(box.scrollTop).toBe(24);
	fireEvent.keyDown(input, { key: 'ArrowUp' });
	expect(box.scrollTop).toBe(0);
});
