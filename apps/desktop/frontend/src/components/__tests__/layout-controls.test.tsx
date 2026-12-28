import { fireEvent, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { MainLayout } from '@/app/layout/main-layout';
import { useLayoutStore } from '@/app/layout/layout-store';
import { useDockStore } from '@/features/chat/components/dock/state';
import { SessionSidebar } from '@/features/chat/components/session-sidebar';
import { LeftSidebarToggle, RightSidebarToggle } from '../layout-controls';
import { isMac } from '@/lib/platform';
import { isLayoutResizing } from '@/lib/layout-resize';

vi.mock('@/lib/platform', async (original) => ({
	...(await original<object>()),
	isMac: true,
	framedShell: true,
}));
vi.mock('@tauri-apps/api/core', async () => ({
	invoke: (await import('@/test/tauri')).tauri.invoke,
	convertFileSrc: (path: string) => `asset://localhost/${path}`,
	isTauri: () => false,
}));

beforeEach(() => {
	useLayoutStore.setState({ sidebarOpen: true, terminalOpen: false });
	useDockStore.setState({
		open: false,
		tab: 'changes',
		browserOpen: false,
		filesTab: 'changes',
		width: 300,
	});
});

function shell() {
	return renderWithProviders(
		<MainLayout
			sidebar={<button>原有会话状态</button>}
			terminal={<div>终端保留区</div>}
		>
			<div>
				<LeftSidebarToggle />
				<RightSidebarToggle />
			</div>
			<div>主内容</div>
		</MainLayout>
	);
}

test.each([true, false])(
	'Mac header omits branding with mode controls: %s',
	(withModes) => {
		const { container } = renderWithProviders(
			<SessionSidebar
				projects={[]}
				hasWorkspace={false}
				onNew={() => {}}
				onOpenSession={() => {}}
				onSwitchMode={withModes ? vi.fn() : undefined}
			/>
		);
		const header = container.querySelector('.session-navigation-panel')!
			.firstElementChild as HTMLElement;
		expect(header.querySelector('img')).toBeNull();
		expect(within(header).queryByText('Husk', { exact: true })).toBeNull();
		expect(header.querySelector('.w-\\[55px\\]')).not.toBeNull();
		expect(header).toHaveAttribute('data-tauri-drag-region', 'deep');
		expect(
			within(header).queryAllByRole('button', {
				name: /切换到(编程|工作)模式/,
			})
		).toHaveLength(withModes ? 2 : 0);
	}
);

test('the left toggle stays reachable while navigation is collapsed without unmounting it', async () => {
	const user = userEvent.setup();
	shell();
	const main = document.querySelector('.main-col');
	const terminal = screen.getByText('终端保留区');
	const content = screen.getByText('主内容');
	await user.click(screen.getByRole('button', { name: '收起会话侧栏' }));
	const collapsed = screen.getByRole('button', { name: '展开会话侧栏' });
	expect(collapsed).toHaveAttribute('aria-expanded', 'false');
	const navigation = document.getElementById('session-navigation');
	expect(navigation).toHaveAttribute('aria-hidden', 'true');
	expect(navigation).toHaveAttribute('inert');
	expect(navigation).toHaveStyle({ width: '0px' });
	expect(screen.getByText('原有会话状态')).toBeInTheDocument();
	expect(screen.getByText('终端保留区')).toBeInTheDocument();
	expect(document.querySelector('.main-col')).toBe(main);
	expect(screen.getByText('终端保留区')).toBe(terminal);
	expect(screen.getByText('主内容')).toBe(content);
	await user.click(collapsed);
	expect(navigation).toHaveAttribute('aria-hidden', 'false');
	expect(navigation).not.toHaveAttribute('inert');
	expect(document.querySelector('.main-col')).toBe(main);
	expect(screen.getByText('终端保留区')).toBe(terminal);
});

test('on macOS the collapsed toggle clears the traffic lights, easing with the sidebar', async () => {
	vi.resetModules();
	vi.doMock('@/lib/platform', async (original) => ({
		...(await original<object>()),
		isMac: true,
	}));
	const { LeftSidebarToggle: MacToggle } = await import('../layout-controls');
	const { useLayoutStore: store } = await import('@/app/layout/layout-store');
	store.setState({ sidebarOpen: true });
	const view = renderWithProviders(<MacToggle />);
	const lane = screen
		.getByRole('button', { name: '收起会话侧栏' })
		.closest('div.flex-none') as HTMLElement;
	expect(lane).toHaveClass('pl-0', 'transition-[padding]', 'duration-300');
	await userEvent
		.setup()
		.click(screen.getByRole('button', { name: '收起会话侧栏' }));
	expect(lane).toHaveClass('pl-[65px]');
	view.unmount();
	vi.doUnmock('@/lib/platform');
});

test('activity preferences survive sidebar changes and a reload of an older layout', async () => {
	localStorage.setItem(
		'husk.layout.v1',
		JSON.stringify({ sidebarOpen: false })
	);
	vi.resetModules();
	const { useLayoutStore: store } = await import('@/app/layout/layout-store');
	expect(store.getState()).toMatchObject({
		sidebarOpen: false,
		activityPlacement: 'sidebar',
		activityTodos: true,
		activityJobs: true,
	});
	store
		.getState()
		.setActivity({ activityPlacement: 'composer', activityJobs: false });
	store.getState().toggleSidebar();
	vi.resetModules();
	const { useLayoutStore: restored } =
		await import('@/app/layout/layout-store');
	expect(restored.getState()).toMatchObject({
		sidebarOpen: true,
		activityPlacement: 'composer',
		activityTodos: true,
		activityJobs: false,
	});
});

test('the right toggle changes visibility without selecting a different tab', async () => {
	const user = userEvent.setup();
	shell();
	await user.click(screen.getByRole('button', { name: '展开工具侧栏' }));
	expect(useDockStore.getState()).toMatchObject({ open: true, tab: 'changes' });
	await user.click(screen.getByRole('button', { name: '收起工具侧栏' }));
	expect(useDockStore.getState().open).toBe(false);
	expect(useDockStore.getState().tab).toBe('changes');
	expect(
		screen.getByRole('button', { name: '展开工具侧栏' })
	).toBeInTheDocument();
});

test('terminal shortcut toggles the panel once and ignores key repeats', () => {
	shell();
	// Bindings use the platform's primary modifier, so the dispatch must too.
	const mod = isMac ? { metaKey: true } : { ctrlKey: true };
	fireEvent.keyDown(window, { key: 'j', ...mod, shiftKey: true });
	expect(useLayoutStore.getState().terminalOpen).toBe(true);
	fireEvent.keyDown(window, { key: 'j', ...mod, shiftKey: true, repeat: true });
	expect(useLayoutStore.getState().terminalOpen).toBe(true);
	fireEvent.keyDown(window, { key: 'j', ...mod, shiftKey: true });
	expect(useLayoutStore.getState().terminalOpen).toBe(false);
});

test('sidebar keyboard widths remain window-local and survive collapse without replacing content', async () => {
	shell();
	const root = document.querySelector('.main-layout') as HTMLElement;
	Object.defineProperty(root, 'clientWidth', { value: 1280 });
	const handle = screen.getByRole('separator', { name: '调整会话侧栏宽度' });
	const main = document.querySelector('.main-col');
	const stored = JSON.stringify(localStorage);
	fireEvent.keyDown(handle, { key: 'ArrowRight' });
	expect(root.style.getPropertyValue('--session-sidebar-width')).toBe('264px');
	expect(handle).toHaveAttribute('aria-valuenow', '264');
	expect(JSON.stringify(localStorage)).toBe(stored);
	await userEvent
		.setup()
		.click(screen.getByRole('button', { name: '收起会话侧栏' }));
	expect(handle).not.toBeVisible();
	const mod = isMac ? { metaKey: true } : { ctrlKey: true };
	fireEvent.keyDown(window, { key: 'j', ...mod, shiftKey: true });
	expect(useLayoutStore.getState().terminalOpen).toBe(true);
	await userEvent
		.setup()
		.click(screen.getByRole('button', { name: '展开会话侧栏' }));
	expect(root.style.getPropertyValue('--session-sidebar-width')).toBe('264px');
	expect(document.querySelector('.main-col')).toBe(main);
	fireEvent.keyDown(handle, { key: 'End' });
	expect(root.style.getPropertyValue('--session-sidebar-width')).toBe('480px');
	fireEvent.keyDown(handle, { key: 'Home' });
	fireEvent.keyDown(handle, { key: 'ArrowLeft' });
	expect(root.style.getPropertyValue('--session-sidebar-width')).toBe('200px');
	expect(handle).toHaveAttribute('aria-valuemin', '200');
	// `.main-layout` isolates its own stacking context so the resize handle
	// stays underneath the z-40 settings overlay on non-glass platforms.
	expect(root).toHaveClass('isolate', 'z-0');
	expect(handle).toHaveClass('z-20');
	expect(handle).not.toHaveClass('z-50');
});

test('the sidebar lets go before a later hover can resize it', () => {
	shell();
	const handle = screen.getByRole('separator', { name: '调整会话侧栏宽度' });
	const pointer = { pointerId: 17, isPrimary: true, buttons: 1, clientX: 240 };
	vi.spyOn(handle, 'hasPointerCapture').mockReturnValue(true);
	const release = vi.spyOn(handle, 'releasePointerCapture');
	fireEvent.pointerDown(handle, pointer);
	fireEvent.pointerCancel(window, { pointerId: 18 });
	fireEvent.lostPointerCapture(handle, { pointerId: 18 });
	expect(handle).toHaveAttribute('data-resizing');
	fireEvent.pointerMove(window, { ...pointer, clientX: 285 });
	fireEvent.pointerMove(window, { ...pointer, buttons: 0, clientX: 35 });
	expect(release).toHaveBeenCalledWith(17);
	expect(isLayoutResizing()).toBe(false);
	expect(handle).not.toHaveAttribute('data-resizing');
	fireEvent.pointerUp(window, { pointerId: 17, clientX: 35 });
	expect(handle).toHaveAttribute('aria-valuenow', '240');
});

test('covering the workspace cancels a captured sidebar drag before the next move', () => {
	const workspace = (covered: boolean) => (
		<MainLayout sidebar={null} workspaceCovered={covered}>
			{null}
		</MainLayout>
	);
	const { rerender } = renderWithProviders(workspace(false));
	const handle = screen.getByRole('separator', { name: '调整会话侧栏宽度' });
	const pointer = { pointerId: 17, isPrimary: true, buttons: 1, clientX: 240 };
	vi.spyOn(handle, 'hasPointerCapture').mockReturnValue(true);
	const release = vi.spyOn(handle, 'releasePointerCapture');
	fireEvent.pointerDown(handle, pointer);
	expect(handle).toHaveAttribute('data-resizing');
	rerender(workspace(true));
	expect(release).toHaveBeenCalledWith(17);
	expect(handle).not.toHaveAttribute('data-resizing');
	fireEvent.pointerMove(window, { ...pointer, clientX: 30 });
	fireEvent.pointerUp(window, { pointerId: 17, clientX: 30 });
	expect(handle).toHaveAttribute('aria-valuenow', '240');
	expect(isLayoutResizing()).toBe(false);
});

test('an expired pointer cannot leave the sidebar in resize mode', () => {
	shell();
	const handle = screen.getByRole('separator', { name: '调整会话侧栏宽度' });
	vi.spyOn(handle, 'setPointerCapture').mockImplementationOnce(() => {
		throw new DOMException('inactive pointer', 'NotFoundError');
	});
	fireEvent.pointerDown(handle, { pointerId: 5, isPrimary: true, button: 0 });
	expect(handle).not.toHaveAttribute('data-resizing');
	expect(isLayoutResizing()).toBe(false);
});

test('the terminal entry sits apart at the far end of the sidebar footer', async () => {
	const user = userEvent.setup();
	const toggle = vi.fn();
	renderWithProviders(
		<SessionSidebar
			projects={[]}
			version="0.3.11"
			hasWorkspace={false}
			onNew={() => {}}
			onOpenSession={() => {}}
			onToggleTerminal={toggle}
		/>
	);
	const notifications = screen.getByRole('button', { name: '通知' });
	const terminal = screen.getByRole('button', { name: '打开终端' });
	expect(
		notifications.compareDocumentPosition(terminal) &
			Node.DOCUMENT_POSITION_FOLLOWING
	).not.toBe(0);
	// Not in the settings/notifications group: its own group, pushed right.
	expect(terminal.parentElement?.contains(notifications)).toBe(false);
	expect(terminal.closest('.ml-auto')).not.toBeNull();
	await user.click(terminal);
	expect(toggle).toHaveBeenCalledOnce();
});

test('the terminal button reads live state without its parent subscribing', async () => {
	renderWithProviders(
		<SessionSidebar
			projects={[]}
			version="0.3.11"
			hasWorkspace={false}
			onNew={() => {}}
			onOpenSession={() => {}}
			onToggleTerminal={useLayoutStore.getState().toggleTerminal}
		/>
	);
	await userEvent
		.setup()
		.click(screen.getByRole('button', { name: '打开终端' }));
	expect(screen.getByRole('button', { name: '隐藏终端' })).toHaveAttribute(
		'aria-pressed',
		'true'
	);
	await userEvent
		.setup()
		.click(screen.getByRole('button', { name: '隐藏终端' }));
	expect(screen.getByRole('button', { name: '打开终端' })).toHaveAttribute(
		'aria-pressed',
		'false'
	);
});
