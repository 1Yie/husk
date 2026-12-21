import {
	act,
	fireEvent,
	screen,
	waitFor,
	within,
} from '@testing-library/react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { ChatPage } from '../index';
import { RightSidebarToggle } from '@/components/layout-controls';
import { useDockStore } from '@/features/chat/components/dock/state';
import {
	clearWorkspaceChanges,
	workspaceChangesNow,
} from '@/features/chat/components/changes-panel/workspace-changes';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { useAgentStore } from '@/stores/agent-store';
import { renderWithProviders } from '@/test/render';
import { mockCommand } from '@/test/tauri';

vi.mock('@/components/title-bar', () => ({
	TitleBar: () => <RightSidebarToggle />,
}));
vi.mock('@/features/chat/components/chat-stream', () => ({
	ChatStream: () => null,
}));
vi.mock('@/features/chat/components/composer-bar', () => ({
	ComposerBar: () => null,
}));

beforeEach(() => {
	clearWorkspaceChanges();
	useAgentStore.setState(useAgentStore.getInitialState(), true);
	useAgentStore.setState({ workspaceRoot: '/project', activeId: 1 });
	useDockStore.setState({
		open: false,
		tab: 'changes',
		browserOpen: false,
		filesTab: 'changes',
		width: 300,
	});
	mockCommand('agent_session', () => ({ jobs: [] }), 'bg_list');
	mockCommand(
		'agent_session',
		() => ({ repo: false, files: [] }),
		'workspace_changes'
	);
	const view = emptyView();
	view.changes = [
		{
			path: 'src/main.ts',
			kind: 'update',
			adds: 1,
			dels: 1,
			fuzzy: false,
			patches: [{ n: 1, tool: 'fuzzy_patch', diff: '@@ -1 +1 @@\n-old\n+new' }],
		},
	];
	useAgentStore.getState().loadView('/project', 1, view, { historyStart: 0 });
});
afterEach(() => clearWorkspaceChanges());

function chat(sessionId: number) {
	return (
		<ChatPage
			title="会话"
			workspaceRoot="/project"
			sessionKey={`/project:${sessionId}`}
			sessionId={sessionId}
		/>
	);
}

test('restored changes leave the sidebar collapsed until explicitly opened', async () => {
	renderWithProviders(chat(1));
	await waitFor(() => expect(workspaceChangesNow('/project').repo).toBe(false));
	const frame = document.getElementById(
		'workspace-tools-sidebar'
	)?.parentElement;
	expect(frame).toHaveStyle({ width: '0px' });
	expect(frame).toHaveAttribute('aria-hidden', 'true');

	fireEvent.click(screen.getByRole('button', { name: '展开工具侧栏' }));
	expect(frame).toHaveAttribute('aria-hidden', 'false');
	expect(screen.getByRole('tab', { name: /^改动/ })).toBeVisible();
	fireEvent.click(screen.getByRole('button', { name: '收起工具侧栏' }));
	expect(frame).toHaveStyle({ width: '0px' });
	expect(frame).toHaveAttribute('aria-hidden', 'true');
	expect(useDockStore.getState().tab).toBe('changes');
});

test('switching sessions collapses the sidebar and new artifacts leave it closed', async () => {
	const { rerender } = renderWithProviders(chat(1));
	await waitFor(() => expect(workspaceChangesNow('/project').repo).toBe(false));
	fireEvent.click(screen.getByRole('button', { name: '展开工具侧栏' }));
	expect(useDockStore.getState().open).toBe(true);
	act(() => useAgentStore.setState({ activeId: 2 }));
	rerender(chat(2));
	expect(useDockStore.getState().open).toBe(false);

	mockCommand('agent_session', () => ({ 'report.pdf': true }), 'stat_paths');
	const view = emptyView();
	view.artifacts = [
		{
			path: 'report.pdf',
			name: 'report.pdf',
			ext: 'pdf',
			tool: 'office_create',
			updatedAt: 0,
		},
	];
	await act(async () => {
		useAgentStore.getState().loadView('/project', 2, view, { historyStart: 0 });
	});
	expect(useDockStore.getState().open).toBe(false);
	fireEvent.click(screen.getByRole('button', { name: '展开工具侧栏' }));
	expect(screen.getByRole('tab', { name: /^产物/ })).toBeVisible();
});

test('working mode shows read-only files without changes or fetching git', async () => {
	const git = vi.fn(() => ({ repo: true, files: [] }));
	const listFiles = vi.fn(() => ({ path: '', entries: [], truncated: false }));
	mockCommand('agent_session', git, 'workspace_changes');
	mockCommand('workspace_list_files', listFiles);
	useDockStore.setState({ open: true, tab: 'files', browserOpen: true });
	renderWithProviders(
		<ChatPage
			title="工作"
			workspaceRoot="/project"
			officeMode
			sessionKey="/project:1"
			sessionId={1}
		/>
	);
	const browser = await screen.findByRole('region', { name: '预览工作区文件' });
	const tree = within(browser).getByLabelText('工作区目录');
	expect(await within(tree).findByText('此目录为空')).toBeVisible();
	expect(listFiles).toHaveBeenCalledWith({ root: '/project', path: '' });
	expect(screen.getByRole('tab', { name: /^文件/ })).toBeVisible();
	expect(screen.getByRole('tab', { name: /^文件/ })).toHaveAttribute(
		'aria-selected',
		'true'
	);
	expect(screen.queryByRole('tab', { name: /^改动/ })).toBeNull();
	expect(screen.queryByRole('tab', { name: '工具' })).toBeNull();
	expect(screen.queryByText('工作区工具')).toBeNull();
	expect(git).not.toHaveBeenCalled();
});

test('a changed filename opens its file while the chevron keeps the patch toggle', async () => {
	mockCommand('workspace_list_files', () => ({
		path: '',
		entries: [],
		truncated: false,
	}));
	const read = vi.fn(() => ({
		kind: 'text',
		path: 'src/main.ts',
		name: 'main.ts',
		text: 'test',
		size: 4,
	}));
	mockCommand('workspace_preview_file', read);
	renderWithProviders(chat(1));
	await waitFor(() => expect(workspaceChangesNow('/project').repo).toBe(false));
	fireEvent.click(screen.getByRole('button', { name: '展开工具侧栏' }));
	fireEvent.click(screen.getByRole('button', { name: '收起差异' }));
	expect(screen.getByRole('button', { name: '展开差异' })).toBeVisible();
	fireEvent.click(screen.getByText('main.ts'));
	await waitFor(() =>
		expect(read).toHaveBeenCalledWith({ root: '/project', path: 'src/main.ts' })
	);
	expect(screen.getByRole('tab', { name: '文件' })).toHaveAttribute(
		'aria-selected',
		'true'
	);
});
