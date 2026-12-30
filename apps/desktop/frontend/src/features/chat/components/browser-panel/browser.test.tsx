import {
	render,
	screen,
	fireEvent,
	waitFor,
	act,
} from '@testing-library/react';
import { vi, test, expect } from 'vitest';
import { mockCommand, emitTauriEvent } from '@/test/tauri';
import { useDockStore, availableDockTabs } from '../dock/state';
import { useBrowserDock } from '../dock/use-browser-dock';
import BrowserPanel from './index';

function host(clock = { version: 0 }) {
	type Tab = { key: string; url: string; loading: boolean };
	const tabs: Tab[] = [];
	let active = '';
	return (call?: Record<string, unknown>) => {
		const args = call?.args as { url?: string; tab?: string; action?: string };
		if (call?.action === 'pageAddress')
			return 'https://example.org/current?q=a#fragment';
		if (call?.action !== 'pageTabs' && call?.action !== 'pageState') return;
		if (!tabs.length || args?.action === 'new') {
			active = crypto.randomUUID();
			tabs.push({ key: active, url: '', loading: false });
		}
		if (args?.url) Object.assign(tabs[0], { url: args.url, loading: true });
		if (args?.action === 'close') {
			tabs.splice(
				tabs.findIndex((t) => t.key === args.tab),
				1
			);
			active = tabs[0]?.key ?? '';
		}
		return {
			version: ++clock.version,
			active,
			tabs: tabs.map((t) => ({ ...t })),
		};
	};
}
test('browser is opt-in and only opens on the matching conversation', async () => {
	const counts = { artifacts: 0, jobs: 0, changes: 1, subagents: 0 };
	expect(availableDockTabs(counts, { browserOpen: true })).toEqual([
		'files',
		'changes',
	]);
	expect(
		availableDockTabs(counts, { browserOpen: true, webTab: true })
	).toEqual(['files', 'changes', 'browser']);
	vi.stubGlobal('__TAURI_INTERNALS__', {});
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	useDockStore.setState({ open: false, tab: 'tools' });
	function Driver() {
		const on = useBrowserDock('/one', 1, false, 'tools');
		return <span>{String(on)}</span>;
	}
	render(<Driver />);
	await screen.findByText('false');
	const accept = vi.fn();
	mockCommand('browser_control', accept);
	act(() =>
		emitTauriEvent('browser-activity', {
			root: '/one',
			id: 1,
			status: 'pageIntent',
			request: 10,
		})
	);
	expect(accept).toHaveBeenCalledWith({
		root: '/one',
		id: 1,
		action: 'pageAccept',
		args: { request: 10 },
	});
	expect(useDockStore.getState().open).toBe(false);
	const event = (root: string, id: number) =>
		act(() => emitTauriEvent('browser-activity', { root, id, open: true }));
	event('/two', 1);
	event('/one', 2);
	expect(useDockStore.getState().open).toBe(false);
	event('/one', 1);
	expect(useDockStore.getState()).toMatchObject({ tab: 'browser', open: true });
});
test('agent opens a shared native tab and an old event cannot steal focus', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	mockCommand('browser_control', host());
	render(<BrowserPanel root="/project" id={77} />);
	await screen.findByRole('tab', { name: '新标签页' });
	const update = (version: number, active: string) =>
		act(() =>
			emitTauriEvent('browser-activity', {
				root: '/project',
				id: 77,
				status: 'pages',
				pages: {
					version,
					active,
					tabs: [
						{ key: 'a', url: 'https://example.org/', title: 'A' },
						{ key: 'b', url: 'https://example.org/', title: 'B' },
					],
				},
			})
		);
	update(300, 'b');
	update(200, 'a');
	expect(screen.getByRole('tab', { name: 'B' })).toHaveAttribute(
		'aria-selected',
		'true'
	);
	expect(screen.getByLabelText('网址')).not.toHaveAttribute('readonly');
	expect(screen.queryByText(/接管|交还/)).toBeNull();
});
test('disabled browser still shows the clicked address and its settings entry', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: false } }));
	const commands = vi.fn(host());
	mockCommand('browser_control', commands);
	useDockStore.getState().openWeb('/project', 1, 'https://example.org/help');
	const settings = vi.fn();
	window.addEventListener('husk:open-settings', settings, { once: true });
	render(<BrowserPanel root="/project" id={1} />);
	expect(
		await screen.findByDisplayValue('https://example.org/help')
	).toBeVisible();
	expect(commands).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole('button', { name: '打开浏览器设置' }));
	expect(settings).toHaveBeenCalledWith(
		expect.objectContaining({ detail: { page: 'browser' } })
	);
	act(() =>
		emitTauriEvent('browser-activity', { settings: true, enabled: true })
	);
	await screen.findByRole('tab', { name: 'example.org' });
	expect(screen.queryByText('启动临时浏览器')).toBeNull();
});

test('links open in the matching native tab and stopping is task scoped', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	const clock = { version: 0 };
	const commands = vi.fn(host(clock));
	mockCommand('browser_control', commands);
	const bounds = vi
		.spyOn(HTMLElement.prototype, 'getBoundingClientRect')
		.mockReturnValue(new DOMRect(100, 80, 360, 480));
	try {
		useDockStore.getState().openWeb('/project', 9, 'https://example.org/');
		const panel = render(<BrowserPanel root="/project" id={8} key="eight" />);
		expect(await screen.findByRole('tab', { name: '新标签页' })).toBeVisible();
		expect(screen.getByLabelText('网址')).toHaveFocus();
		panel.rerender(<BrowserPanel root="/project" id={9} key="nine" />);
		expect(
			await screen.findByRole('tab', { name: 'example.org' })
		).toHaveAttribute('aria-selected', 'true');
		await waitFor(() =>
			expect(commands).toHaveBeenCalledWith(
				expect.objectContaining({
					action: 'pageShow',
					id: 9,
					args: expect.objectContaining({
						url: 'https://example.org/',
						width: 360,
					}),
				})
			)
		);
		expect(useDockStore.getState().webRequest).toBeUndefined();
		const show = commands.mock.calls.find(
			([call]) => call?.action === 'pageShow'
		)![0]!;

		const changed = (loading: boolean) =>
			act(() =>
				emitTauriEvent('browser-activity', {
					root: '/project',
					id: 9,
					tab: (show.args as { tab: string }).tab,
					status: 'pages',
					pages: {
						version: ++clock.version,
						active: (show.args as { tab: string }).tab,
						tabs: [
							{
								key: (show.args as { tab: string }).tab,
								url: 'https://example.org/',
								loading,
							},
						],
					},
				})
			);
		expect(screen.getByRole('tab')).toHaveAttribute('aria-busy', 'true');
		expect(screen.queryByText('正在加载')).toBeNull();
		changed(false);
		panel.rerender(
			<BrowserPanel root="/project" id={9} key="nine" workspaceCovered />
		);
		expect(screen.queryByLabelText('网页内容')).toBeNull();
		expect(commands).toHaveBeenCalledWith(
			expect.objectContaining({ action: 'pageHide' })
		);
		panel.rerender(<BrowserPanel root="/project" id={9} key="nine" />);
		expect(await screen.findByLabelText('网页内容')).toBeVisible();
		fireEvent.click(screen.getByLabelText('站点信息'));
		expect(await screen.findByText('HTTPS 连接')).toBeVisible();
		fireEvent.click(screen.getByLabelText('关闭站点信息'));
		fireEvent.change(screen.getByLabelText('网址'), {
			target: { value: 'https://draft.invalid' },
		});
		const external = vi.fn(() => ({ success: true }));
		mockCommand('agent_session', external);
		fireEvent.click(screen.getByLabelText('在系统浏览器中打开'));
		await waitFor(() =>
			expect(external).toHaveBeenCalledWith({
				op: 'open_url',
				payload: { url: 'https://example.org/current?q=a#fragment' },
			})
		);
		expect(screen.queryByText('正在加载')).toBeNull();
		changed(true);
		expect(screen.getByRole('tab')).toHaveAttribute('aria-busy', 'true');
		changed(false);
		expect(screen.getByRole('tab')).toHaveAttribute('aria-busy', 'false');
		for (const action of ['openUrl', 'manual', 'start', 'status'])
			expect(commands).not.toHaveBeenCalledWith(
				expect.objectContaining({ action })
			);
		const event = {
			root: '/project',
			id: 9,
			task: 5,
			origin: 'https://example.org',
			summary: '填写城市',
		};
		act(() =>
			emitTauriEvent('browser-activity', { ...event, status: 'pageActive' })
		);
		const status = screen.getByRole('button', { name: '停止智能体操作' });
		expect(status.nextElementSibling).toBe(screen.getByLabelText('更多网页操作'));
		expect(screen.queryByText('智能体正在操作')).toBeNull();
		expect(status.querySelector('[data-variant="B4"]')).toBeInTheDocument();
		act(() =>
			emitTauriEvent('browser-activity', { ...event, status: 'pagePaused' })
		);
		expect(status).toHaveAccessibleDescription('已暂停，等待你完成操作');
		expect(status.querySelector('[data-variant="B4"]')).toBeNull();
		act(() =>
			emitTauriEvent('browser-activity', { ...event, status: 'pagePrivate' })
		);
		expect(status).toHaveAccessibleDescription('请完成敏感输入，离开输入框后自动继续');
		act(() =>
			emitTauriEvent('browser-activity', { ...event, status: 'pageActive' })
		);
		fireEvent.click(await screen.findByLabelText('停止智能体操作'));
		expect(commands).toHaveBeenCalledWith(
			expect.objectContaining({
				action: 'pageStop',
				args: { task: 5 },
			})
		);
		act(() =>
			emitTauriEvent('browser-activity', { ...event, status: 'pageIdle' })
		);
		expect(screen.queryByLabelText('停止智能体操作')).toBeNull();
		fireEvent.click(screen.getByLabelText('新建标签页'));
		await waitFor(() => expect(screen.getAllByRole('tab')).toHaveLength(2));
		expect(screen.getByLabelText('网址')).toHaveFocus();
		fireEvent.click(screen.getByLabelText('关闭 新标签页'));
		await waitFor(() => expect(screen.getAllByRole('tab')).toHaveLength(1));
		expect(useDockStore.getState().tab).toBe('browser');
		fireEvent.click(screen.getByLabelText('关闭 example.org'));
		expect(useDockStore.getState().tab).toBe('tools');
	} finally {
		bounds.mockRestore();
	}
});

test('browser actions start directly and stop is scoped to the active task', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	const handle = vi.fn(host());
	mockCommand('browser_control', handle);
	render(<BrowserPanel root="/project" id={51} />);
	await waitFor(() => expect(handle).toHaveBeenCalled());
	const activity = { root: '/project', id: 51, origin: 'https://example.org' };
	act(() =>
		emitTauriEvent('browser-activity', {
			...activity,
			status: 'pageActive',
			task: 60,
		})
	);
	expect(await screen.findByLabelText('停止智能体操作')).toBeVisible();
	expect(screen.queryByText(/始终允许|允许本次任务|仅本次允许/)).toBeNull();
	fireEvent.click(await screen.findByLabelText('停止智能体操作'));
	expect(handle).toHaveBeenCalledWith(
		expect.objectContaining({
			action: 'pageStop',
			args: { task: 60 },
		})
	);
});

test('localhost defaults to http, loading toggles stop button, and pageState restores live activity', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	const tabKey = crypto.randomUUID();
	const commands = vi.fn((call?: Record<string, unknown>) => {
		if (call?.action === 'pageState') {
			return {
				version: 1,
				active: tabKey,
				tabs: [
					{
						key: tabKey,
						url: '',
						loading: false,
						canGoBack: false,
						canGoForward: false,
					},
				],
				activity: { status: 'pageActive', task: 88 },
			};
		}
		if (call?.action === 'pageTabs') {
			const args = call?.args as { url?: string };
			return {
				version: 2,
				active: tabKey,
				tabs: [
					{
						key: tabKey,
						url: args?.url ?? '',
						loading: true,
						canGoBack: false,
						canGoForward: false,
					},
				],
			};
		}
	});
	mockCommand('browser_control', commands);
	render(<BrowserPanel root="/tmp/project" id={12} />);
	// Activity from pageState is restored immediately on mount.
	expect(await screen.findByLabelText('停止智能体操作')).toBeVisible();

	const address = screen.getByLabelText('网址');
	fireEvent.change(address, { target: { value: 'localhost:3000/docs' } });
	fireEvent.keyDown(address, { key: 'Enter' });

	await waitFor(() =>
		expect(commands).toHaveBeenCalledWith(
			expect.objectContaining({
				action: 'pageTabs',
				args: expect.objectContaining({
					action: 'open',
					url: 'http://localhost:3000/docs',
				}),
			})
		)
	);
	expect(screen.getByLabelText('后退')).toBeDisabled();
	expect(screen.getByLabelText('前进')).toBeDisabled();
	fireEvent.click(screen.getByLabelText('停止加载'));
	expect(commands).toHaveBeenCalledWith(
		expect.objectContaining({
			action: 'pageStopLoad',
			args: { tab: tabKey },
		})
	);
	// Events using canonical macOS `/private/tmp/...` still match `/tmp/...`.
	act(() =>
		emitTauriEvent('browser-activity', {
			root: '/private/tmp/project',
			id: 12,
			status: 'pageIdle',
		})
	);
	expect(screen.queryByLabelText('停止智能体操作')).toBeNull();
});

test('non-overlapping poppers on the left do not hide the native browser view', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	const tabKey = crypto.randomUUID();
	const commands = vi.fn((call?: Record<string, unknown>) => {
		if (call?.action === 'pageState') {
			return {
				version: 1,
				active: tabKey,
				tabs: [{ key: tabKey, url: 'https://example.org/app', loading: false }],
			};
		}
	});
	mockCommand('browser_control', commands);
	const origRect = HTMLElement.prototype.getBoundingClientRect;
	const rectSpy = vi
		.spyOn(HTMLElement.prototype, 'getBoundingClientRect')
		.mockImplementation(function (this: HTMLElement) {
			if (this.hasAttribute('data-radix-popper-content-wrapper')) {
				const x = Number(this.getAttribute('data-test-x') ?? 0);
				return new DOMRect(x, 80, 120, 40);
			}
			if (this.getAttribute('aria-label') === '网页内容') {
				return new DOMRect(700, 60, 400, 600);
			}
			return origRect.call(this);
		});
	try {
		render(<BrowserPanel root="/project" id={33} />);
		await waitFor(() =>
			expect(commands).toHaveBeenCalledWith(
				expect.objectContaining({ action: 'pageShow' })
			)
		);
		commands.mockClear();

		// A tooltip / popover on the left (x=50..170) does not overlap the browser (x=700..1100).
		const leftPopper = document.createElement('div');
		leftPopper.setAttribute('data-radix-popper-content-wrapper', '');
		leftPopper.setAttribute('data-test-x', '50');
		document.body.appendChild(leftPopper);
		await act(
			() => new Promise((r) => requestAnimationFrame(() => r(undefined)))
		);
		expect(commands).not.toHaveBeenCalledWith(
			expect.objectContaining({ action: 'pageHide' })
		);
		leftPopper.remove();

		// A popover overlapping the right browser (x=750..870) DOES hide it with cover=true.
		const rightPopper = document.createElement('div');
		rightPopper.setAttribute('data-radix-popper-content-wrapper', '');
		rightPopper.setAttribute('data-test-x', '750');
		document.body.appendChild(rightPopper);
		await waitFor(() =>
			expect(commands).toHaveBeenCalledWith(
				expect.objectContaining({
					action: 'pageHide',
					args: expect.objectContaining({ cover: true }),
				})
			)
		);
		rightPopper.remove();
	} finally {
		rectSpy.mockRestore();
	}
});

test('pageIntent waits while workspaceCovered is true and accepts once uncovered', async () => {
	vi.stubGlobal('__TAURI_INTERNALS__', {});
	const accept = vi.fn();
	mockCommand('browser_control', accept);
	function Driver({ covered }: { covered: boolean }) {
		useBrowserDock('/project', 44, false, 'tools', covered);
		return null;
	}
	const view = render(<Driver covered />);
	act(() =>
		emitTauriEvent('browser-activity', {
			root: '/project',
			id: 44,
			status: 'pageIntent',
			request: 91,
		})
	);
	expect(accept).not.toHaveBeenCalledWith(
		expect.objectContaining({ action: 'pageAccept' })
	);
	view.rerender(<Driver covered={false} />);
	await waitFor(() =>
		expect(accept).toHaveBeenCalledWith({
			root: '/project',
			id: 44,
			action: 'pageAccept',
			args: { request: 91 },
		})
	);
});

test('address bar ignores Chinese/English IME Enter and Escape across WebKit event orders', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	const commands = vi.fn(host());
	mockCommand('browser_control', commands);
	render(<BrowserPanel root="/project" id={61} />);
	await screen.findByRole('tab', { name: '新标签页' });

	// Blank tab should not hardcode a localhost:3000 shortcut button.
	expect(screen.queryByRole('button', { name: 'localhost:3000' })).toBeNull();

	const address = screen.getByLabelText('网址');
	expect(address).toHaveFocus();
	commands.mockClear();

	const imeCases = [
		{ label: 'active composition', isComposing: true, keyCode: 13 },
		{
			label: 'WebKit compositionend before keydown (229)',
			isComposing: false,
			keyCode: 229,
		},
		{
			label: 'macOS IME compositionend before keydown (13)',
			isComposing: false,
			keyCode: 13,
		},
	];

	for (const ime of imeCases) {
		fireEvent.compositionStart(address);
		fireEvent.change(address, { target: { value: 'baidu' } });
		if (!ime.isComposing) fireEvent.compositionEnd(address);
		fireEvent.keyDown(address, {
			key: 'Enter',
			isComposing: ime.isComposing,
			keyCode: ime.keyCode,
		});
		if (ime.isComposing) fireEvent.compositionEnd(address);

		expect(commands).not.toHaveBeenCalled();
		expect(address).toHaveValue('baidu');
		expect(address).toHaveFocus();
	}

	// Cancelling IME with Escape must not wipe draft or blur the address bar.
	fireEvent.compositionStart(address);
	fireEvent.compositionEnd(address);
	fireEvent.keyDown(address, { key: 'Escape', isComposing: false, keyCode: 27 });
	expect(address).toHaveValue('baidu');
	expect(address).toHaveFocus();

	// Typing the rest of the domain and pressing a real Enter navigates normally.
	fireEvent.change(address, { target: { value: 'baidu.com' } });
	fireEvent.keyDown(address, { key: 'Enter', isComposing: false, keyCode: 13 });
	await waitFor(() =>
		expect(commands).toHaveBeenCalledWith(
			expect.objectContaining({
				action: 'pageTabs',
				args: expect.objectContaining({
					action: 'open',
					url: 'https://baidu.com/',
				}),
			})
		)
	);
});

test('find-in-page ignores IME Enter/Escape and active.url updates keep an active address draft', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	const tabKey = crypto.randomUUID();
	const commands = vi.fn((call?: Record<string, unknown>) => {
		if (call?.action === 'pageState') {
			return {
				version: 1,
				active: tabKey,
				tabs: [
					{ key: tabKey, url: 'https://example.org/start', loading: false },
				],
			};
		}
		if (call?.action === 'pageFind') return true;
	});
	mockCommand('browser_control', commands);
	render(<BrowserPanel root="/project" id={62} />);
	await screen.findByRole('tab', { name: 'example.org' });

	// Editing the address bar survives a background redirect/SPA URL update.
	const address = screen.getByLabelText('网址');
	act(() => address.focus());
	fireEvent.change(address, { target: { value: 'baidu' } });
	act(() =>
		emitTauriEvent('browser-activity', {
			root: '/project',
			id: 62,
			status: 'pages',
			pages: {
				version: 2,
				active: tabKey,
				tabs: [
					{ key: tabKey, url: 'https://example.org/redirected', loading: false },
				],
			},
		})
	);
	expect(address).toHaveValue('baidu');
	expect(address).toHaveFocus();

	// Open find-in-page via Cmd+F (Cmd+Shift+F must NOT trigger it).
	fireEvent.keyDown(window, { key: 'f', metaKey: true, shiftKey: true });
	expect(screen.queryByLabelText('在页面中查找')).toBeNull();
	fireEvent.keyDown(window, { key: 'f', metaKey: true });
	const findInput = await screen.findByLabelText('在页面中查找');

	commands.mockClear();
	fireEvent.compositionStart(findInput);
	fireEvent.change(findInput, { target: { value: '测试' } });
	fireEvent.compositionEnd(findInput);
	fireEvent.keyDown(findInput, {
		key: 'Enter',
		isComposing: false,
		keyCode: 229,
	});
	expect(commands).not.toHaveBeenCalledWith(
		expect.objectContaining({ action: 'pageFind' })
	);

	// Real Enter after composition triggers pageFind.
	fireEvent.keyDown(findInput, {
		key: 'Enter',
		isComposing: false,
		keyCode: 13,
	});
	await waitFor(() =>
		expect(commands).toHaveBeenCalledWith(
			expect.objectContaining({
				action: 'pageFind',
				args: expect.objectContaining({
					tab: tabKey,
					query: '测试',
					backwards: false,
				}),
			})
		)
	);
});

test('browser tab strip hides scrollbars, translates wheel scroll, and toggles left/right edge shadows', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	mockCommand('browser_control', host());
	render(<BrowserPanel root="/project" id={63} />);
	const tablist = await screen.findByRole('tablist', { name: '网页标签' });
	expect(tablist).toHaveClass('no-scrollbar');

	const frame = tablist.parentElement!;
	const stripBar = frame.parentElement!;
	// The tab cap resolves against the tab bar's definite inline-size container
	// rather than a cyclic `100%` on the auto-sized scroller, keeping `+` snug
	// beside long-titled tabs.
	expect(stripBar).toHaveClass('@container');
	const firstTabWrap = (await screen.findByRole('tab', { name: '新标签页' }))
		.parentElement!;
	expect(firstTabWrap.className).toContain('100cqi');
	expect(firstTabWrap.className).not.toContain('min(12rem,100%)');

	const leftShadow = frame.querySelector('[data-x-shadow="left"]')!;
	const rightShadow = frame.querySelector('[data-x-shadow="right"]')!;
	expect(leftShadow).toHaveAttribute('data-on', 'false');
	expect(rightShadow).toHaveAttribute('data-on', 'false');

	Object.defineProperty(tablist, 'clientWidth', {
		configurable: true,
		value: 200,
	});
	Object.defineProperty(tablist, 'scrollWidth', {
		configurable: true,
		value: 460,
	});
	tablist.scrollLeft = 0;

	fireEvent.scroll(tablist);
	expect(leftShadow).toHaveAttribute('data-on', 'false');
	expect(rightShadow).toHaveAttribute('data-on', 'true');

	// Vertical wheel over overflowing tab strip scrolls horizontally and reveals both shadows.
	fireEvent.wheel(tablist, { deltaY: 100 });
	expect(tablist.scrollLeft).toBe(100);
	fireEvent.scroll(tablist);
	expect(leftShadow).toHaveAttribute('data-on', 'true');
	expect(rightShadow).toHaveAttribute('data-on', 'true');

	// Reaching the far right hides the right edge shadow.
	tablist.scrollLeft = 260;
	fireEvent.scroll(tablist);
	expect(leftShadow).toHaveAttribute('data-on', 'true');
	expect(rightShadow).toHaveAttribute('data-on', 'false');
});
