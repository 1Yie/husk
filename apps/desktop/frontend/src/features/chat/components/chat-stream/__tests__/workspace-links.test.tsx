import { renderWithProviders } from '@/test/render';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, test, vi } from 'vitest';
import { MemoStreamdown } from '../markdown-stream';

describe('workspace links in chat Markdown', () => {
	test('opens new-root file URLs after switching the real Markdown processor context', () => {
		const open = vi.fn();
		const { rerender } = render(
			<MemoStreamdown
				text="[source](file:///first/src/a.ts#L12C3)"
				workspaceRoot="/first"
				onOpenWorkspaceFile={open}
			/>
		);
		fireEvent.click(screen.getByRole('link', { name: 'source' }));
		expect(open).toHaveBeenLastCalledWith({
			path: 'src/a.ts',
			line: 12,
			column: 3,
		});
		rerender(
			<MemoStreamdown
				text="[source](file:///second/src/a.ts#L4C2)"
				workspaceRoot="/second"
				onOpenWorkspaceFile={open}
			/>
		);
		fireEvent.click(screen.getByRole('link', { name: 'source' }));
		expect(open).toHaveBeenLastCalledWith({
			path: 'src/a.ts',
			line: 4,
			column: 2,
		});
		expect(open).toHaveBeenCalledTimes(2);
	});

	test('routes file URLs and colon positions before hardening while retaining external safety', () => {
		const open = vi.fn();
		render(
			<MemoStreamdown
				text={
					'[source](file:///repo/src/a.ts#L12C3) [relative](src/a.ts:4:2) [web](https://example.com) [unsafe](javascript:alert%281%29)'
				}
				workspaceRoot="/repo"
				onOpenWorkspaceFile={open}
			/>
		);
		fireEvent.click(screen.getByRole('link', { name: 'source' }));
		expect(open).toHaveBeenLastCalledWith({
			path: 'src/a.ts',
			line: 12,
			column: 3,
		});
		fireEvent.click(screen.getByRole('link', { name: 'relative' }));
		expect(open).toHaveBeenLastCalledWith({
			path: 'src/a.ts',
			line: 4,
			column: 2,
		});
		expect(screen.getByRole('link', { name: 'web' })).toHaveAttribute(
			'href',
			'https://example.com/'
		);
		expect(screen.queryByRole('link', { name: 'unsafe' })).toBeNull();
	});

	test('keeps the default policy without a workspace callback', () => {
		render(<MemoStreamdown text="[source](file:///repo/src/a.ts#L12)" />);
		expect(screen.queryByRole('link', { name: 'source' })).toBeNull();
		expect(screen.getByText(/source \[blocked\]/)).toBeInTheDocument();
	});
});

test('only Markdown file links in answers and explicit user mentions open files', async () => {
	const { WorkspaceNavigationContext } =
		await import('@/lib/workspace-navigation');
	const { SentMessage } = await import('../sent-message');
	const navigation = {
		root: '/repo',
		linked: ['/other'],
		openFile: vi.fn(),
		openWeb: vi.fn(),
	};
	renderWithProviders(
		<WorkspaceNavigationContext.Provider value={navigation}>
			<MemoStreamdown
				surface="answer"
				text={
					'Node.js 和 `Node.js`，Cargo.toml src/plain.ts `src/file.ts:4:3` `@docs/example.md` `obj.method`\n\n[web](https://example.org/page) [source](src/file.ts:4:3) [linked](file:///other/lib/a.rs#L7)\n\n```js\nsrc/ignore.ts\n```'
				}
			/>
			<SentMessage text="@docs/guide.md" workspaceRoot="/repo" />
		</WorkspaceNavigationContext.Provider>
	);
	fireEvent.click(screen.getByRole('link', { name: 'web' }));
	expect(navigation.openWeb).toHaveBeenCalledWith('https://example.org/page');
	expect(screen.getAllByRole('link').map((a) => a.textContent)).toEqual([
		'web',
		'source',
		'linked',
		'guide.md',
	]);
	expect(screen.getByText('Node.js', { selector: 'code' })).toBeVisible();
	for (const name of ['source', 'linked', 'guide.md']) {
		fireEvent.click(screen.getByRole('link', { name }));
	}
	expect(navigation.openFile.mock.calls).toEqual([
		[{ path: 'src/file.ts', line: 4, column: 3 }],
		[{ path: 'lib/a.rs', line: 7, linkedRoot: '/other' }],
		[{ path: 'docs/guide.md' }],
	]);
	expect(screen.queryByRole('link', { name: /ignore|method/ })).toBeNull();
});

test('tool targets open in the dock without losing the detail toggle', async () => {
	const { WorkspaceNavigationContext } =
		await import('@/lib/workspace-navigation');
	const { ToolChips } = await import('../../tool-chips');
	const navigation = {
		root: '/repo',
		linked: [],
		openWeb: vi.fn(),
		openFile: vi.fn(),
	};
	renderWithProviders(
		<WorkspaceNavigationContext.Provider value={navigation}>
			<ToolChips
				rows={[
					{
						id: '1',
						label: 'edit_file',
						chip: '{"path":"src/App.tsx"}',
						detail: ['const x = 2'],
						status: 'done',
					},
					{
						id: '2',
						label: 'web_fetch',
						chip: 'https://example.org/abc',
						status: 'done',
					},
				]}
			/>
		</WorkspaceNavigationContext.Provider>
	);
	const action = screen.getByText('已编辑');
	fireEvent.click(action);
	expect(navigation.openFile).not.toHaveBeenCalled();
	const toggle = screen.getByRole('button', { name: '收起工具详情' });
	expect(toggle).toHaveAttribute('aria-expanded', 'true');
	expect(toggle.parentElement).toBe(action.parentElement);
	expect(toggle).not.toHaveClass('hover:bg-hover');
	const path = screen.getByRole('link', { name: 'src/App.tsx' });
	expect(path.closest('[title]')).toBeNull();
	fireEvent.click(path);
	expect(navigation.openFile).toHaveBeenCalledExactlyOnceWith({
		path: 'src/App.tsx',
	});
	expect(toggle).toHaveAttribute('aria-expanded', 'true');
	fireEvent.click(toggle);
	expect(toggle).toHaveAttribute('aria-expanded', 'false');
	fireEvent.click(screen.getByText('https://example.org/abc'));
	expect(navigation.openWeb).toHaveBeenCalledWith('https://example.org/abc');
});

test('the downloaded image path opens the file without a separate gallery badge', async () => {
	const { WorkspaceNavigationContext } =
		await import('@/lib/workspace-navigation');
	const { ToolChips } = await import('../../tool-chips');
	const navigation = {
		root: '/repo',
		linked: [],
		openWeb: vi.fn(),
		openFile: vi.fn(),
	};
	const path = 'masterkong-iced-tea/assets/classic500.png';
	renderWithProviders(
		<WorkspaceNavigationContext.Provider value={navigation}>
			<ToolChips
				rows={[
					{
						id: 'image',
						label: 'web_download',
						chip: JSON.stringify({
							url: 'https://example.org/image.png',
							path,
						}),
						imagePaths: ['/repo/' + path],
						detail: ['downloaded'],
						status: 'done',
					},
				]}
			/>
		</WorkspaceNavigationContext.Provider>
	);
	const link = screen.getByRole('link', { name: path });
	const toggle = screen.getByRole('button', { name: '展开工具详情' });
	expect(screen.getAllByRole('button')).toEqual([toggle]);
	fireEvent.click(link);
	expect(navigation.openFile).toHaveBeenCalledExactlyOnceWith({ path });
	expect(toggle).toHaveAttribute('aria-expanded', 'false');
	fireEvent.click(toggle);
	expect(toggle).toHaveAttribute('aria-expanded', 'true');
	expect(navigation.openWeb).not.toHaveBeenCalled();
});
