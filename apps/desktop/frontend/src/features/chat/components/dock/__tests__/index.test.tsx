import { act, fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { SessionDock } from '../index';
import { readFileSync } from 'node:fs';
import { URL as NodeURL } from 'node:url';
import { useLayoutStore } from '@/app/layout/layout-store';
import { isLayoutResizing } from '@/lib/layout-resize';
import { deferred, mockCommand } from '@/test/tauri';
import { useWorkspaceChanges } from '@/features/chat/hooks/use-workspace-changes';
import {
	clearWorkspaceChanges,
	refreshWorkspaceChanges,
} from '@/features/chat/components/changes-panel/workspace-changes';
import {
	DOCK_DEFAULT_WIDTH,
	DOCK_MAX_WIDTH,
	DOCK_MIN_WIDTH,
	useDockStore,
} from '../state';
import type {
	Artifact,
	BgJob,
	FileChange,
} from '@/features/chat/hooks/stream-view';

const change = (path: string): FileChange => ({
	path,
	kind: 'update',
	patches: [{ n: 1, tool: 'fuzzy_patch', diff: '@@ -1 +1 @@\n-old\n+new' }],
	adds: 1,
	dels: 1,
	fuzzy: false,
});

const job = (): BgJob => ({
	id: 'bg-1',
	command: 'cargo test',
	state: { kind: 'running' },
	started_at_ms: 1,
	elapsed_ms: 1000,
	notify: true,
	has_own_sink: false,
});

const artifact = (path: string): Artifact => ({
	path,
	name: path.split('/').pop()!,
	ext: path.split('.').pop()!,
	tool: 'office_create',
	updatedAt: 0,
});

const dragPointer = {
	pointerId: 7,
	pointerType: 'mouse',
	isPrimary: true,
	button: 0,
	buttons: 1,
	clientX: 500,
};

beforeEach(() => {
	clearWorkspaceChanges();
	localStorage.clear();
	useDockStore.setState({
		open: true,
		tab: 'changes',
		browserOpen: false,
		width: DOCK_DEFAULT_WIDTH,
	});
	useLayoutStore.setState({ terminalOpen: false });
});

describe('unified session dock', () => {
	function WorkspaceDock({ root = '/project' }: { root?: string }) {
		const state = useWorkspaceChanges(root);
		return (
			<SessionDock
				root={root}
				changes={state.files}
				workspaceChanges={state}
				artifacts={[]}
			/>
		);
	}

	test('an initial Git failure is not a clean empty workspace and retry can recover', async () => {
		mockCommand(
			'agent_session',
			() => Promise.reject('workspace_changes_failed: unreadable index'),
			'workspace_changes'
		);
		render(<WorkspaceDock />);
		expect(screen.getByText('正在读取工作区改动')).toBeVisible();
		expect(screen.queryByText('当前没有未提交改动')).not.toBeInTheDocument();
		await act(async () => {
			await Promise.resolve();
		});
		expect(screen.getByRole('alert')).toHaveTextContent('尚未成功读取');
		expect(screen.getByRole('alert')).toHaveTextContent(
			'workspace_changes_failed: unreadable index'
		);
		expect(screen.queryByText('当前没有未提交改动')).not.toBeInTheDocument();

		const retry = deferred<{ repo: boolean; files: [] }>();
		mockCommand('agent_session', () => retry.promise, 'workspace_changes');
		fireEvent.click(screen.getByRole('button', { name: '重新读取工作区改动' }));
		expect(
			screen.getByRole('button', { name: '重新读取工作区改动' })
		).toBeDisabled();
		expect(screen.getByRole('alert')).toHaveTextContent('尚未成功读取');
		await act(async () => {
			retry.resolve({ repo: true, files: [] });
			await Promise.resolve();
		});
		expect(screen.queryByRole('alert')).not.toBeInTheDocument();
		expect(screen.queryByText('正在读取工作区改动')).not.toBeInTheDocument();
		expect(screen.queryByText('工作区改动读取失败')).not.toBeInTheDocument();
		expect(
			screen.getByRole('button', { name: '查看工作区改动' })
		).toBeDisabled();
	});

	test('a failed refresh retains file rows with an explicit stale warning', async () => {
		mockCommand(
			'agent_session',
			() => ({
				repo: true,
				files: [
					{
						path: 'retained.ts',
						kind: 'update',
						adds: 1,
						dels: 0,
						diff: '',
						binary: false,
						truncated: false,
					},
				],
			}),
			'workspace_changes'
		);
		render(<WorkspaceDock />);
		await act(async () => {
			await Promise.resolve();
		});
		expect(screen.getByText('retained.ts')).toBeVisible();

		mockCommand(
			'agent_session',
			() => Promise.reject('index read denied'),
			'workspace_changes'
		);
		await act(async () => {
			await refreshWorkspaceChanges('/project');
		});
		expect(screen.getByText('retained.ts')).toBeVisible();
		expect(screen.getByRole('alert')).toHaveTextContent(
			'显示上次成功结果，可能已过期'
		);
		expect(screen.getByRole('alert')).toHaveTextContent('index read denied');

		mockCommand(
			'agent_session',
			() => ({ repo: true, files: [] }),
			'workspace_changes'
		);
		await act(async () => {
			fireEvent.click(
				screen.getByRole('button', { name: '重新读取工作区改动' })
			);
			await Promise.resolve();
		});
		expect(screen.queryByRole('alert')).not.toBeInTheDocument();
		expect(screen.queryByText('retained.ts')).not.toBeInTheDocument();
		expect(screen.queryByText('工作区改动读取失败')).not.toBeInTheDocument();
		expect(
			screen.getByRole('button', { name: '查看工作区改动' })
		).toBeDisabled();
	});

	test('even a previously empty snapshot is stale, not clean, after a failed refresh', async () => {
		mockCommand(
			'agent_session',
			() => ({ repo: true, files: [] }),
			'workspace_changes'
		);
		render(<WorkspaceDock />);
		await act(async () => {
			await Promise.resolve();
		});
		expect(screen.queryByRole('alert')).not.toBeInTheDocument();
		expect(screen.queryByText('正在读取工作区改动')).not.toBeInTheDocument();
		mockCommand(
			'agent_session',
			() => Promise.reject('scan failed'),
			'workspace_changes'
		);
		await act(async () => {
			await refreshWorkspaceChanges('/project');
		});
		expect(screen.getByRole('alert')).toHaveTextContent(
			'显示上次成功结果，可能已过期'
		);
		expect(screen.getByRole('alert')).toHaveTextContent('工作区改动读取失败');
		expect(screen.queryByText('当前没有未提交改动')).not.toBeInTheDocument();
	});

	test('tab captions retain their complete names and counts', () => {
		render(
			<SessionDock
				root="/workspace"
				changes={[change('a.ts')]}
				artifacts={[artifact('report.pdf')]}
				jobs={[job()]}
			/>
		);
		const tabs = screen.getAllByRole('tab');
		expect(tabs.length).toBeGreaterThan(2);
		for (const tab of tabs) {
			expect(tab).toHaveClass('flex-none', 'whitespace-nowrap');
			expect(tab.querySelector('span')).not.toHaveClass('truncate');
			expect(tab.querySelector('svg')).toHaveClass('flex-none');
		}
		expect(screen.getByRole('tab', { name: '改动（1 个文件）' })).toBeVisible();
		expect(screen.getByRole('button', { name: '工作区工具' })).toHaveClass(
			'flex-none'
		);
	});

	test('the width handle shares a continuous neutral edge line with hover and drag feedback', () => {
		const style = document.createElement('style');
		const css = readFileSync(
			new NodeURL('../../../../../index.css', import.meta.url),
			'utf8'
		);
		const start = css.indexOf('.layout-resize-grip {');
		style.textContent = css.slice(start, css.indexOf('@media', start));
		document.head.append(style);
		try {
			const rules = Array.from(style.sheet?.cssRules ?? []);
			const rule = (selector: string) =>
				rules.find(
					(entry) =>
						'selectorText' in entry &&
						(entry as CSSStyleRule).selectorText
							.split(',')
							.some((s) => s.trim() === selector)
				) as CSSStyleRule | undefined;
			const grip = rule('.layout-resize-grip::after')?.style;
			expect(grip?.width).toBe('2px');
			expect(grip?.top).toBe('8px');
			expect(grip?.bottom).toBe('8px');
			expect(grip?.left).toBe('50%');
			expect(Number(grip?.opacity)).toBe(0);
			for (const selector of [
				'.layout-resize-grip:hover::after',
				'.layout-resize-grip:focus-visible::after',
			]) {
				expect(Number(rule(selector)?.style.opacity)).toBe(0.7);
			}
			expect(
				Number(rule('.layout-resize-grip[data-resizing]::after')?.style.opacity)
			).toBe(1);
			expect(
				rule('.layout-resize-grip[data-resizing]::after')?.style.background
			).toBe('var(--husk-fg-muted)');
		} finally {
			style.remove();
		}
	});

	test.each([
		'pointerup',
		'pointercancel',
		'lostpointercapture',
		'blur',
		'escape',
		'buttons released',
		'hide',
		'covered',
	])('width feedback and pending frames clear on %s', async (ending) => {
		const { rerender } = render(
			<SessionDock changes={[]} artifacts={[]} open />
		);
		const handle = screen.getByRole('separator', { name: '调整侧栏宽度' });
		expect(handle).toHaveClass('workspace-dock__separator');
		expect(handle).not.toHaveAttribute('data-resizing');
		vi.spyOn(handle, 'hasPointerCapture').mockReturnValue(true);
		const release = vi.spyOn(handle, 'releasePointerCapture');
		fireEvent.pointerDown(handle, dragPointer);
		expect(isLayoutResizing()).toBe(true);
		expect(handle).toHaveAttribute('data-resizing');
		fireEvent.pointerLeave(handle);
		expect(handle).toHaveAttribute('data-resizing');
		fireEvent.pointerMove(window, { ...dragPointer, clientX: 460 });
		expect(localStorage.getItem('husk.dock.v1')).toBeNull();
		const cancel = vi.spyOn(window, 'cancelAnimationFrame');
		if (ending === 'hide') {
			rerender(<SessionDock changes={[]} artifacts={[]} open={false} />);
		} else if (ending === 'covered') {
			rerender(<SessionDock changes={[]} artifacts={[]} workspaceCovered />);
		} else if (ending === 'blur') {
			fireEvent.blur(window);
		} else if (ending === 'escape') {
			fireEvent.keyDown(handle, { key: 'ArrowLeft' });
			fireEvent.keyDown(window, { key: 'Escape' });
		} else if (ending === 'buttons released') {
			fireEvent.pointerMove(window, {
				...dragPointer,
				buttons: 0,
				clientX: 250,
			});
		} else {
			fireEvent(
				ending === 'lostpointercapture' ? handle : window,
				new PointerEvent(ending, { ...dragPointer, buttons: 0, clientX: 460 })
			);
		}
		expect(release).toHaveBeenCalledWith(dragPointer.pointerId);
		expect(isLayoutResizing()).toBe(false);
		if (ending !== 'pointerup') {
			expect(localStorage.getItem('husk.dock.v1')).toBeNull();
			expect(useDockStore.getState().width).toBe(DOCK_DEFAULT_WIDTH);
		}
		expect(handle).not.toHaveAttribute('data-resizing');
		expect(cancel).toHaveBeenCalled();
		cancel.mockRestore();
		const endedWidth = useDockStore.getState().width;
		fireEvent.pointerMove(window, { ...dragPointer, clientX: 400 });
		fireEvent.pointerUp(window, { ...dragPointer, buttons: 0, clientX: 400 });
		await act(
			() => new Promise((r) => requestAnimationFrame(() => r(undefined)))
		);
		expect(useDockStore.getState().width).toBe(endedWidth);
		expect(handle).toHaveAttribute('aria-valuenow', String(endedWidth));
		rerender(<SessionDock changes={[]} artifacts={[]} open />);
		expect(handle).not.toHaveAttribute('data-resizing');
	});

	test('only the primary button and owning pointer can resize the dock', () => {
		render(<SessionDock changes={[]} artifacts={[]} />);
		const handle = screen.getByRole('separator', { name: '调整侧栏宽度' });
		fireEvent.pointerDown(handle, { ...dragPointer, button: 2, buttons: 2 });
		fireEvent.pointerDown(handle, { ...dragPointer, isPrimary: false });
		expect(handle).not.toHaveAttribute('data-resizing');
		fireEvent.pointerDown(handle, dragPointer);
		const other = { ...dragPointer, pointerId: 8, clientX: 300 };
		fireEvent.pointerDown(handle, other);
		fireEvent.pointerMove(window, other);
		fireEvent.pointerCancel(window, other);
		fireEvent.lostPointerCapture(handle, other);
		fireEvent.pointerUp(window, other);
		expect(handle).toHaveAttribute('data-resizing');
		fireEvent.pointerUp(window, { ...dragPointer, buttons: 0, clientX: 465 });
		expect(useDockStore.getState().width).toBe(DOCK_DEFAULT_WIDTH + 35);
		expect(isLayoutResizing()).toBe(false);
	});

	test('unmount releases capture and cancels an outstanding dock resize', () => {
		const { unmount } = render(<SessionDock changes={[]} artifacts={[]} />);
		const handle = screen.getByRole('separator', { name: '调整侧栏宽度' });
		vi.spyOn(handle, 'hasPointerCapture').mockReturnValue(true);
		const release = vi.spyOn(handle, 'releasePointerCapture');
		fireEvent.pointerDown(handle, dragPointer);
		fireEvent.pointerMove(window, { ...dragPointer, clientX: 410 });
		unmount();
		expect(isLayoutResizing()).toBe(false);
		expect(release).toHaveBeenCalledWith(dragPointer.pointerId);
		fireEvent.pointerUp(window, { ...dragPointer, buttons: 0, clientX: 410 });
		expect(localStorage.getItem('husk.dock.v1')).toBeNull();
	});

	test('the workspace tools home uses a house icon without changing tool cards', () => {
		render(
			<SessionDock changes={[change('a.ts')]} artifacts={[]} jobs={[job()]} />
		);
		const home = screen.getByRole('button', { name: '工作区工具' });
		expect(home.querySelector('svg')).toHaveAttribute('data-icon', 'house');
		expect(home.querySelector('svg')).toHaveClass('h-3.5', 'w-3.5');
		expect(
			screen.getByRole('tab', { name: /后台/ }).querySelector('svg')
		).toHaveAttribute('data-icon', 'square-terminal');
		fireEvent.click(home);
		expect(
			screen.getByRole('button', { name: /打开终端/ }).querySelector('svg')
		).toHaveAttribute('data-icon', 'square-terminal');
	});

	test('tools and the file browser preserve the remembered deliverable view', () => {
		act(() => useDockStore.getState().setTab('artifacts'));
		act(() => useDockStore.getState().setTab('tools'));
		expect(useDockStore.getState().filesTab).toBe('artifacts');
		act(() => useDockStore.getState().setTab('files'));
		expect(useDockStore.getState().filesTab).toBe('artifacts');
	});

	test('holds changes and artifacts as two views of one sidebar', () => {
		render(
			<SessionDock
				changes={[change('a.ts')]}
				artifacts={[artifact('out/report.docx')]}
			/>
		);
		// Both views are always present, whatever the workspace mode.
		expect(screen.getByRole('tab', { name: /改动/ })).toBeTruthy();
		expect(screen.getByRole('tab', { name: /产物/ })).toBeTruthy();
		expect(screen.getAllByText('a.ts').length).toBeGreaterThan(0);
		fireEvent.click(screen.getByRole('tab', { name: /产物/ }));
		expect(screen.getByText('report.docx')).toBeInTheDocument();
		expect(screen.queryByText('a.ts')).not.toBeInTheDocument();
	});

	test('a view with nothing in it is not offered', () => {
		render(<SessionDock changes={[]} artifacts={[artifact('out/a.pdf')]} />);
		expect(screen.queryByRole('tab', { name: /改动/ })).not.toBeInTheDocument();
		expect(screen.getByRole('tab', { name: /产物/ })).toBeInTheDocument();
		expect(screen.getByText('a.pdf')).toBeInTheDocument();
	});

	test('a stored view whose list emptied out falls back to the other one', () => {
		useDockStore.setState({ tab: 'artifacts' });
		render(<SessionDock changes={[change('a.ts')]} artifacts={[]} />);
		expect(screen.getAllByText('a.ts').length).toBeGreaterThan(0);
		expect(
			screen.getByRole('tab', { name: /改动/ }).getAttribute('aria-selected')
		).toBe('true');
	});

	test('an empty session still offers usable workspace tools', () => {
		render(<SessionDock changes={[]} artifacts={[]} />);
		expect(screen.queryByRole('tab')).not.toBeInTheDocument();
		expect(screen.getByText('工作区工具')).toBeInTheDocument();
		expect(
			screen.getByRole('button', { name: /查看工作区改动/ })
		).toBeDisabled();
		fireEvent.click(screen.getByRole('button', { name: /打开终端/ }));
		expect(useLayoutStore.getState().terminalOpen).toBe(true);
	});

	test('a previous launch can restore the layout but cannot reopen the dock', async () => {
		localStorage.setItem(
			'husk.dock.v1',
			JSON.stringify({
				open: true,
				tab: 'artifacts',
				width: 375,
			})
		);
		vi.resetModules();
		const { useDockStore: restored } = await import('../state');
		expect(restored.getState()).toMatchObject({
			open: false,
			tab: 'artifacts',
			width: 375,
		});
	});

	test('the file browser is created by its home action and can return to the empty home', async () => {
		mockCommand('workspace_list_files', () => ({
			path: '',
			entries: [],
			truncated: false,
		}));
		renderWithProviders(
			<SessionDock root="/fixture" changes={[]} artifacts={[]} />
		);
		expect(screen.queryByRole('tab')).toBeNull();
		fireEvent.click(screen.getByRole('button', { name: '预览工作区文件' }));
		expect(await screen.findByRole('tab', { name: '文件' })).toHaveAttribute(
			'aria-selected',
			'true'
		);
		expect(screen.queryByRole('tab', { name: '工具' })).toBeNull();
		fireEvent.click(await screen.findByRole('button', { name: '返回侧栏' }));
		expect(screen.queryByRole('tab')).toBeNull();
		expect(screen.getByText('工作区工具')).toBeVisible();
	});

	test('the tools home stays reachable once lists have content', async () => {
		mockCommand('workspace_list_files', () => ({
			path: '',
			entries: [],
			truncated: false,
		}));
		renderWithProviders(
			<SessionDock
				root="/fixture"
				changes={[change('a.ts')]}
				artifacts={[]}
				jobs={[job()]}
			/>
		);
		expect(screen.getByRole('tab', { name: /^改动/ })).toHaveAttribute(
			'aria-selected',
			'true'
		);
		fireEvent.click(screen.getByRole('button', { name: '工作区工具' }));
		expect(screen.getByRole('heading', { name: '工作区工具' })).toBeVisible();
		expect(screen.getByRole('tab', { name: /^改动/ })).toHaveAttribute(
			'aria-selected',
			'false'
		);
		fireEvent.click(screen.getByRole('button', { name: '预览工作区文件' }));
		expect(await screen.findByRole('tab', { name: '文件' })).toHaveAttribute(
			'aria-selected',
			'true'
		);
	});

	test('working mode retains read-only files while filtering changes', () => {
		useDockStore.setState({ tab: 'files', browserOpen: true });
		render(
			<SessionDock
				officeMode
				changes={[change('a.ts')]}
				artifacts={[artifact('report.docx')]}
			/>
		);
		expect(screen.getByRole('tab', { name: /^文件/ })).toHaveAttribute(
			'aria-selected',
			'true'
		);
		expect(screen.queryByRole('tab', { name: /^改动/ })).toBeNull();
		expect(screen.getByRole('tab', { name: /^产物/ })).toHaveAttribute(
			'aria-selected',
			'false'
		);
	});

	test("working mode's empty home offers files and terminal while filtering git actions", () => {
		render(
			<SessionDock officeMode root="/fixture" changes={[]} artifacts={[]} />
		);
		expect(screen.queryByRole('tab')).toBeNull();
		expect(
			screen.getByRole('button', { name: '预览工作区文件' })
		).toBeEnabled();
		expect(screen.queryByRole('button', { name: '查看工作区改动' })).toBeNull();
		expect(screen.getByRole('button', { name: '打开终端' })).toBeEnabled();
	});

	test('selected tabs have no bottom underline or sidebar close button', () => {
		render(<SessionDock changes={[change('a.ts')]} artifacts={[]} />);
		const selected = screen.getByRole('tab', { name: /^改动/ });
		expect(selected).not.toHaveClass('border-b-2');
		expect(selected).not.toHaveClass('border-[var(--husk-accent)]');
		expect(screen.queryByRole('button', { name: '关闭侧栏' })).toBeNull();
	});

	test("the page's `open` prop wins over the store flag", () => {
		const { container } = render(
			<SessionDock changes={[]} artifacts={[]} open={false} />
		);
		const frame = container.firstElementChild as HTMLElement;
		expect(frame.getAttribute('aria-hidden')).toBe('true');
		expect(frame.style.width).toBe('0px');
		// The store still says open — this is the page's decision, not the dock's.
		expect(useDockStore.getState().open).toBe(true);
	});

	test('width drags within bounds and persists', () => {
		render(<SessionDock changes={[change('a.ts')]} artifacts={[]} />);
		const handle = screen.getByRole('separator', { name: '调整侧栏宽度' });
		fireEvent.keyDown(handle, { key: 'ArrowRight' });
		expect(useDockStore.getState().width).toBe(DOCK_DEFAULT_WIDTH - 24);
		for (let i = 0; i < 40; i++)
			fireEvent.keyDown(handle, { key: 'ArrowRight' });
		expect(useDockStore.getState().width).toBe(DOCK_MIN_WIDTH);
		for (let i = 0; i < 40; i++)
			fireEvent.keyDown(handle, { key: 'ArrowLeft' });
		expect(useDockStore.getState().width).toBe(DOCK_MAX_WIDTH);
		const saved = JSON.parse(localStorage.getItem('husk.dock.v1')!);
		expect(saved.width).toBe(DOCK_MAX_WIDTH);
		expect(saved).not.toHaveProperty('open');
	});

	test('a pointer drag commits its width once, on release', async () => {
		render(<SessionDock changes={[change('a.ts')]} artifacts={[]} />);
		const handle = screen.getByRole('separator', { name: '调整侧栏宽度' });
		fireEvent.pointerDown(handle, dragPointer);
		fireEvent.pointerMove(window, { ...dragPointer, clientX: 460 });
		// The panel follows the pointer on the next frame…
		await act(
			() => new Promise((r) => requestAnimationFrame(() => r(undefined)))
		);
		expect(handle.getAttribute('aria-valuenow')).toBe(
			String(DOCK_DEFAULT_WIDTH + 40)
		);
		// …but nothing is written while the drag is live.
		expect(useDockStore.getState().width).toBe(DOCK_DEFAULT_WIDTH);
		expect(localStorage.getItem('husk.dock.v1')).toBeNull();
		fireEvent.pointerMove(window, { ...dragPointer, clientX: 450 });
		fireEvent.pointerUp(window, { ...dragPointer, buttons: 0, clientX: 450 });
		expect(useDockStore.getState().width).toBe(DOCK_DEFAULT_WIDTH + 50);
		expect(JSON.parse(localStorage.getItem('husk.dock.v1')!).width).toBe(
			DOCK_DEFAULT_WIDTH + 50
		);
	});

	test('the column eases open and shut, except under a drag', () => {
		const { container, rerender } = render(
			<SessionDock changes={[change('a.ts')]} artifacts={[]} open={false} />
		);
		const frame = container.firstElementChild as HTMLElement;
		// Eased, not snapped: a one-frame re-flow of the stream throws the
		// reader's place in WebKit, which has no scroll anchoring.
		expect(frame.className).toMatch(/transition-\[width\]/);
		expect(frame.style.width).toBe('0px');
		rerender(<SessionDock changes={[change('a.ts')]} artifacts={[]} open />);
		expect(frame.style.width).toBe(`${DOCK_DEFAULT_WIDTH}px`);
		fireEvent.pointerDown(
			screen.getByRole('separator', { name: '调整侧栏宽度' }),
			dragPointer
		);
		expect(frame.className).not.toMatch(/transition/);
		fireEvent.pointerUp(window, { ...dragPointer, buttons: 0 });
	});

	test('a snapped switch applies open and shut without the slide', () => {
		const { container, rerender } = render(
			<SessionDock
				changes={[change('a.ts')]}
				artifacts={[]}
				open={false}
				snap
			/>
		);
		const frame = container.firstElementChild as HTMLElement;
		const aside = frame.querySelector('aside') as HTMLElement;
		// A session switch is a jump: neither the column nor the slide animates.
		expect(frame.className).not.toMatch(/transition/);
		expect(aside.className).not.toMatch(/transition/);
		rerender(
			<SessionDock changes={[change('a.ts')]} artifacts={[]} open snap />
		);
		expect(frame.style.width).toBe(`${DOCK_DEFAULT_WIDTH}px`);
		expect(frame.className).not.toMatch(/transition/);
		expect(aside.className).not.toMatch(/transition/);
		// Without the snap the column eases its width while the inner panel
		// stays untransformed — animating transform alongside width stalls
		// WebKit when large diffs are expanded.
		rerender(
			<SessionDock changes={[change('a.ts')]} artifacts={[]} open={false} />
		);
		expect(frame.className).toMatch(/transition-\[width\]/);
		expect(aside.className).not.toMatch(/transition/);
		expect(aside.className).not.toMatch(/translate-x-full/);
	});

	test('background jobs get their own 后台 view', () => {
		const job: BgJob = {
			id: 'bg-1',
			command: 'cargo test',
			state: { kind: 'done', label: 'exited(0)', code: 0, reason: 'exited' },
			started_at_ms: 1,
			elapsed_ms: 2000,
			notify: true,
			has_own_sink: false,
		};
		// The job rows carry tooltips, which need the app's providers.
		renderWithProviders(
			<SessionDock changes={[change('a.ts')]} artifacts={[]} jobs={[job]} />
		);
		const tab = screen.getByRole('tab', { name: '后台（1 个任务）' });
		fireEvent.click(tab);
		expect(useDockStore.getState().tab).toBe('jobs');
		expect(screen.getByText('cargo test')).toBeInTheDocument();
		expect(screen.getByText('清除已结束')).toBeInTheDocument();
		expect(screen.queryByText('a.ts')).not.toBeInTheDocument();
	});

	test('a restored job is a record: readable, prunable, not controllable', () => {
		const job: BgJob = {
			id: 'bg-1',
			command: 'cargo test',
			state: { kind: 'done', label: '应用已退出', code: null, reason: 'error' },
			started_at_ms: 1,
			elapsed_ms: 2000,
			notify: true,
			has_own_sink: false,
			restored: true,
			log_tail: 'test result: FAILED. 3 passed; 1 failed\n',
		};
		renderWithProviders(
			<SessionDock changes={[]} artifacts={[]} jobs={[job]} />
		);
		fireEvent.click(screen.getByRole('tab', { name: '后台（1 个任务）' }));
		// The record can be dropped, so the bulk action counts it…
		expect(screen.getByText('清除已结束')).toBeInTheDocument();
		// …and the row offers its own removal, but nothing that needs a process.
		expect(
			screen.queryByRole('button', { name: '终止' })
		).not.toBeInTheDocument();
		fireEvent.click(screen.getByRole('button', { name: /bg-1/ }));
		// The log file went with the process; the saved tail is what is left.
		expect(
			screen.getByText('test result: FAILED. 3 passed; 1 failed')
		).toBeInTheDocument();
		expect(
			screen.getByRole('button', { name: '移除记录' })
		).toBeInTheDocument();
	});

	test('a restored job saved before tails existed says so', () => {
		const job: BgJob = {
			id: 'bg-1@1',
			command: 'cargo test',
			state: { kind: 'done', label: 'exited(0)', code: 0, reason: 'exited' },
			started_at_ms: 1,
			elapsed_ms: 2000,
			notify: true,
			has_own_sink: true,
			restored: true,
		};
		renderWithProviders(
			<SessionDock changes={[]} artifacts={[]} jobs={[job]} />
		);
		fireEvent.click(screen.getByRole('tab', { name: '后台（1 个任务）' }));
		fireEvent.click(screen.getByRole('button', { name: /bg-1@1/ }));
		expect(screen.getByText('（未保存输出）')).toBeInTheDocument();
	});

	test('改动 and 后台 switch back and forth in one sidebar', () => {
		const job: BgJob = {
			id: 'bg-1',
			command: 'cargo test',
			state: { kind: 'running' },
			started_at_ms: 1,
			elapsed_ms: 1000,
			notify: true,
			has_own_sink: false,
		};
		renderWithProviders(
			<SessionDock changes={[change('a.ts')]} artifacts={[]} jobs={[job]} />
		);
		const changesTab = screen.getByRole('tab', { name: /改动/ });
		const jobsTab = screen.getByRole('tab', { name: '后台（1 个任务）' });
		// The file list is what the dock opens on.
		expect(changesTab.getAttribute('aria-selected')).toBe('true');

		fireEvent.click(jobsTab);
		expect(useDockStore.getState().tab).toBe('jobs');
		expect(jobsTab.getAttribute('aria-selected')).toBe('true');
		expect(changesTab.getAttribute('aria-selected')).toBe('false');
		expect(screen.getByText('cargo test')).toBeInTheDocument();
		expect(screen.queryByText('a.ts')).not.toBeInTheDocument();

		fireEvent.click(changesTab);
		expect(useDockStore.getState().tab).toBe('changes');
		expect(screen.getAllByText('a.ts').length).toBeGreaterThan(0);
		expect(screen.queryByText('cargo test')).not.toBeInTheDocument();
	});

	test('a stored 后台 view falls back once the jobs are gone', () => {
		useDockStore.setState({ tab: 'jobs' });
		render(<SessionDock changes={[change('a.ts')]} artifacts={[]} jobs={[]} />);
		expect(screen.queryByRole('tab', { name: /后台/ })).not.toBeInTheDocument();
		expect(screen.getAllByText('a.ts').length).toBeGreaterThan(0);
	});

	test('后台 is a detour: the file view you were on is the one you return to', () => {
		useDockStore.setState({ tab: 'artifacts', filesTab: 'artifacts' });
		renderWithProviders(
			<SessionDock
				changes={[change('a.ts')]}
				artifacts={[artifact('b.pdf')]}
				jobs={[job()]}
			/>
		);
		fireEvent.click(screen.getByRole('tab', { name: '后台（1 个任务）' }));
		expect(useDockStore.getState()).toMatchObject({
			tab: 'jobs',
			filesTab: 'artifacts',
		});
		fireEvent.click(screen.getByRole('tab', { name: /产物/ }));
		expect(useDockStore.getState().filesTab).toBe('artifacts');
		// Persisted, so the next launch comes back to 产物 too.
		expect(JSON.parse(localStorage.getItem('husk.dock.v1')!)).toMatchObject({
			tab: 'artifacts',
			filesTab: 'artifacts',
		});
	});

	test('running children get their own 子代理 view', () => {
		renderWithProviders(
			<SessionDock
				changes={[change('a.ts')]}
				artifacts={[]}
				subagents={[
					{
						childId: 1,
						name: 'review #1',
						task: '检查鉴权',
						status: 'running',
					},
				]}
			/>
		);
		fireEvent.click(screen.getByRole('tab', { name: '子代理（1 个）' }));
		expect(useDockStore.getState().tab).toBe('subagents');
		expect(screen.getByText('review #1')).toBeInTheDocument();
		expect(screen.getByText('检查鉴权')).toBeInTheDocument();
		// The steer rides with the row, in the sidebar instead of a popover.
		expect(screen.getByPlaceholderText('插话…')).toBeInTheDocument();
		expect(screen.queryByText('a.ts')).not.toBeInTheDocument();
	});

	test('子代理 is a detour too: the file view you were on is the one you return to', () => {
		useDockStore.setState({ tab: 'artifacts', filesTab: 'artifacts' });
		renderWithProviders(
			<SessionDock
				changes={[change('a.ts')]}
				artifacts={[artifact('b.pdf')]}
				subagents={[
					{
						childId: 2,
						name: 'review #1',
						task: '检查鉴权',
						status: 'running',
					},
				]}
			/>
		);
		fireEvent.click(screen.getByRole('tab', { name: /子代理/ }));
		expect(useDockStore.getState()).toMatchObject({
			tab: 'subagents',
			filesTab: 'artifacts',
		});
	});

	test('a finished child keeps the 子代理 view: verdict and report, no steer', () => {
		renderWithProviders(
			<SessionDock
				changes={[]}
				artifacts={[]}
				subagents={[
					{
						childId: 3,
						name: 'review #1',
						task: '检查鉴权',
						status: 'done',
						report: '结论：无问题',
					},
				]}
			/>
		);
		expect(
			screen
				.getByRole('tab', { name: '子代理（1 个）' })
				.getAttribute('aria-selected')
		).toBe('true');
		expect(screen.getByText('已完成')).toBeInTheDocument();
		expect(screen.queryByPlaceholderText('插话…')).not.toBeInTheDocument();
		fireEvent.click(screen.getByRole('button', { name: '报告' }));
		expect(screen.getByText('结论：无问题')).toBeInTheDocument();
	});

	test('a stored 子代理 view falls back once the children are gone', () => {
		useDockStore.setState({ tab: 'subagents' });
		render(
			<SessionDock changes={[change('a.ts')]} artifacts={[]} subagents={[]} />
		);
		expect(
			screen.queryByRole('tab', { name: /子代理/ })
		).not.toBeInTheDocument();
		expect(screen.getAllByText('a.ts').length).toBeGreaterThan(0);
	});

	test('the active view and open state survive a remount', () => {
		const first = render(
			<SessionDock changes={[change('a.ts')]} artifacts={[artifact('b.pdf')]} />
		);
		fireEvent.click(screen.getByRole('tab', { name: /产物/ }));
		first.unmount();
		render(
			<SessionDock changes={[change('a.ts')]} artifacts={[artifact('b.pdf')]} />
		);
		expect(
			screen.getByRole('tab', { name: /产物/ }).getAttribute('aria-selected')
		).toBe('true');
		expect(screen.getByText('b.pdf')).toBeInTheDocument();
	});
});
