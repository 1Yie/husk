import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { useLayoutStore } from '@/app/layout/layout-store';
import { bindingLabel } from '@/lib/shortcuts';
import { defaultBindings } from '@/lib/shortcuts';
import { WorkspaceNavigationContext } from '@/lib/workspace-navigation';
import { mockCommand } from '@/test/tauri';
import { WorkspaceTools } from '../workspace-tools';

beforeEach(() => {
	useLayoutStore.setState({ terminalOpen: false });
});

test('workspace actions retain their behavior and the full root remains available', () => {
	const onBrowser = vi.fn();
	const onFiles = vi.fn();
	const onReview = vi.fn();
	const root = '/home/user/projects/a-very-long-workspace-name';
	render(
		<WorkspaceTools
			root={root}
			hasChanges
			onBrowser={onBrowser}
			onFiles={onFiles}
			onReview={onReview}
		/>
	);

	expect(screen.getByRole('heading', { name: '工作区工具' })).toBeVisible();
	expect(screen.getByTitle(root)).toHaveTextContent(root);
	fireEvent.click(screen.getByRole('button', { name: '预览工作区文件' }));
	fireEvent.click(screen.getByRole('button', { name: '查看工作区改动' }));
	fireEvent.click(screen.getByRole('button', { name: '打开浏览器' }));
	expect(onBrowser).toHaveBeenCalledOnce();
	expect(onFiles).toHaveBeenCalledOnce();
	expect(onReview).toHaveBeenCalledOnce();

	const terminal = screen.getByRole('button', { name: '打开终端' });
	expect(terminal.querySelector('kbd')).toHaveTextContent(
		bindingLabel(defaultBindings().terminal)
	);
	fireEvent.click(terminal);
	expect(useLayoutStore.getState().terminalOpen).toBe(true);
});

test('empty workspaces disable file and Git actions', () => {
	render(
		<WorkspaceTools
			root=""
			hasChanges={false}
			onBrowser={vi.fn()}
			onFiles={vi.fn()}
			onReview={vi.fn()}
		/>
	);
	expect(screen.getByRole('button', { name: '预览工作区文件' })).toBeDisabled();
	expect(screen.getByRole('button', { name: '查看工作区改动' })).toBeDisabled();
	expect(screen.queryByText('当前没有未提交改动')).toBeNull();
	expect(screen.getByRole('button', { name: '打开终端' })).toBeEnabled();
});

test('the file entry can select a workspace before previewing', () => {
	const onOpenWorkspace = vi.fn();
	const onFiles = vi.fn();
	render(
		<WorkspaceTools
			root=""
			hasChanges={false}
			onBrowser={vi.fn()}
			onFiles={onFiles}
			onReview={vi.fn()}
			onOpenWorkspace={onOpenWorkspace}
		/>
	);
	fireEvent.click(screen.getByRole('button', { name: '预览工作区文件' }));
	expect(onOpenWorkspace).toHaveBeenCalledOnce();
	expect(onFiles).not.toHaveBeenCalled();
});

test('office mode offers read-only files, browser and terminal while keeping changes unavailable', () => {
	const onFiles = vi.fn();
	const onReview = vi.fn();
	render(
		<WorkspaceTools
			root="/workspace"
			hasChanges
			onBrowser={vi.fn()}
			onFiles={onFiles}
			onReview={onReview}
			officeMode
		/>
	);
	expect(screen.getAllByRole('button')).toHaveLength(3);
	fireEvent.click(screen.getByRole('button', { name: '预览工作区文件' }));
	expect(onFiles).toHaveBeenCalledOnce();
	const terminal = screen.getByRole('button', { name: '打开终端' });
	expect(terminal).toBeVisible();
	fireEvent.click(terminal);
	expect(useLayoutStore.getState().terminalOpen).toBe(true);
	expect(screen.queryByRole('button', { name: '查看工作区改动' })).toBeNull();
	expect(onReview).not.toHaveBeenCalled();
});

test('omnibox searches workspace files, opens URLs, and ignores IME confirmation Enter', async () => {
	mockCommand(
		'agent_session',
		() => [{ path: 'src/app/App.tsx', name: 'App.tsx' }],
		'list_files'
	);
	const navigation = {
		root: '/workspace',
		linked: [],
		openFile: vi.fn(),
		openWeb: vi.fn(),
	};
	render(
		<WorkspaceNavigationContext.Provider value={navigation}>
			<WorkspaceTools
				root="/workspace"
				hasChanges={false}
				onBrowser={vi.fn()}
				onFiles={vi.fn()}
				onReview={vi.fn()}
			/>
		</WorkspaceNavigationContext.Provider>
	);

	const input = screen.getByLabelText('搜索文件或输入 URL');
	fireEvent.focus(input);
	fireEvent.change(input, { target: { value: 'App.tsx' } });
	expect(await screen.findByRole('option', { name: /App\.tsx/ })).toBeVisible();
	fireEvent.keyDown(input, { key: 'Enter' });
	expect(navigation.openFile).toHaveBeenCalledWith({
		path: 'src/app/App.tsx',
	});

	// IME Enter confirmation must not submit a URL prematurely.
	fireEvent.focus(input);
	fireEvent.compositionStart(input);
	fireEvent.change(input, { target: { value: 'baidu.com' } });
	fireEvent.compositionEnd(input);
	fireEvent.keyDown(input, { key: 'Enter', isComposing: false, keyCode: 229 });
	expect(navigation.openWeb).not.toHaveBeenCalled();

	// Real Enter opens the normalized URL in the sidebar browser.
	fireEvent.keyDown(input, { key: 'Enter', isComposing: false, keyCode: 13 });
	expect(navigation.openWeb).toHaveBeenCalledWith('https://baidu.com/');

	// Local authority defaults to http://.
	fireEvent.focus(input);
	fireEvent.change(input, { target: { value: 'localhost:5173' } });
	fireEvent.keyDown(input, { key: 'Enter', isComposing: false, keyCode: 13 });
	await waitFor(() =>
		expect(navigation.openWeb).toHaveBeenCalledWith('http://localhost:5173/')
	);
});
