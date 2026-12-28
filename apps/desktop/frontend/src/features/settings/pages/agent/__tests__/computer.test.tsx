import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import { test, expect, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { deferred, emitTauriEvent, mockCommand } from '@/test/tauri';
import type { BrowserConfig } from '@/lib/agent-ipc/browser';
import { toast } from '@/lib/toast';
import { ControlPane } from '../control';

const initial = {
	enabled: true,
	showCursor: true,
	smooth: true,
	clickFeedback: true,
	revision: 'computer-a',
};
const toggle = (name: string) => screen.getByRole('switch', { name });

test('saving a shared switch never dims its neighbors or flashes a mixed state between device replies', async () => {
	const web = { enabled: true, revision: 'web-a' };
	const updated = {
		config: { ...web, disableSmooth: true, revision: 'web-b' },
	};
	const browserWrite = deferred<typeof updated>();
	const computerWrite = deferred<typeof initial>();
	mockCommand('browser_settings', (args) =>
		args?.config ? browserWrite.promise : { config: web }
	);
	mockCommand('computer_settings', (args) =>
		args?.config ? computerWrite.promise : initial
	);
	renderWithProviders(<ControlPane />);
	const smooth = await screen.findByRole('switch', { name: '平滑移动' });
	const switches = screen.getAllByRole('switch');
	expect(switches).toHaveLength(6);
	const verify = () => {
		for (const entry of switches) {
			expect(entry).toBeInTheDocument();
			expect(entry).toBeEnabled();
			expect(entry).toHaveAttribute('aria-checked', String(entry !== smooth));
		}
		expect(screen.queryByText(/当前仅/)).toBeNull();
	};
	fireEvent.click(smooth);
	verify();
	act(() =>
		emitTauriEvent('core://devices', { kind: 'browser', settings: updated })
	);
	verify();
	await act(async () => browserWrite.resolve(updated));
	verify();
	await act(async () => computerWrite.resolve({ ...initial, smooth: false }));
	verify();
});

test('rapid changes use the latest revision without dropping clicks or resubmitting stale fields', async () => {
	const first = deferred<typeof initial>();
	const updated = { ...initial, enabled: false, revision: 'computer-b' };
	const calls = vi.fn(({ config }) =>
		config
			? config.revision === initial.revision
				? first.promise
				: config
			: initial
	);
	mockCommand('computer_settings', calls);
	mockCommand('browser_settings', (args) => ({
		config: args?.config ?? { enabled: true },
	}));
	renderWithProviders(<ControlPane />);
	await screen.findByRole('switch', { name: '平滑移动' });
	const computer = toggle('启用电脑控制');
	fireEvent.click(computer);
	expect(computer).not.toBeChecked();
	expect(toggle('点击反馈')).toBeEnabled();
	fireEvent.click(toggle('点击反馈'));
	expect(toggle('点击反馈')).not.toBeChecked();
	expect(calls).toHaveBeenCalledTimes(2);
	const remote = { ...updated, smooth: false, revision: 'computer-c' };
	act(() =>
		emitTauriEvent('core://devices', {
			kind: 'computer',
			settings: { config: remote },
		})
	);
	await act(async () => first.resolve(updated));
	expect(calls).toHaveBeenCalledTimes(3);
	expect(calls).toHaveBeenLastCalledWith({
		config: { ...remote, clickFeedback: false },
	});
});

test('a failed write rolls back just that field and preserves later clicks', async () => {
	const first = deferred<typeof initial>();
	const report = vi.spyOn(toast, 'error').mockImplementation(() => '');
	const calls = vi.fn(({ config }) =>
		config?.enabled === false ? first.promise : (config ?? initial)
	);
	mockCommand('computer_settings', calls);
	mockCommand('browser_settings', (args) => ({
		config: args?.config ?? { enabled: true },
	}));
	renderWithProviders(<ControlPane />);
	const smooth = await screen.findByRole('switch', { name: '平滑移动' });
	fireEvent.click(toggle('启用电脑控制'));
	fireEvent.click(smooth);
	expect(smooth).not.toBeChecked();
	await act(async () => first.reject(new Error('save failed')));
	expect(report).toHaveBeenCalledWith(
		'保存电脑控制设置失败',
		expect.anything()
	);
	expect(toggle('启用电脑控制')).toBeChecked();
	expect(smooth).not.toBeChecked();
	expect(calls).toHaveBeenLastCalledWith({
		config: { ...initial, smooth: false },
	});
	report.mockRestore();
});

test('device availability updates leave the other device usable and do not show a loading placeholder forever', async () => {
	mount({ enabled: true });
	const smooth = await screen.findByRole('switch', { name: '平滑移动' });
	act(() =>
		emitTauriEvent('core://devices', { kind: 'computer', settings: null })
	);
	expect(screen.getByRole('alert')).toBeVisible();
	expect(toggle('启用浏览器')).toBeEnabled();
	expect(smooth).toBeDisabled();
	act(() =>
		emitTauriEvent('core://devices', {
			kind: 'computer',
			settings: { config: initial },
		})
	);
	expect(smooth).toBeEnabled();
	expect(screen.queryByRole('alert')).toBeNull();
});

function mount(browser: BrowserConfig, computer = initial) {
	const browserCalls = vi.fn(({ config }) => ({ config: config ?? browser }));
	const calls = vi.fn(({ config }) => config ?? computer);
	mockCommand('browser_settings', browserCalls);
	mockCommand('computer_settings', calls);
	renderWithProviders(<ControlPane />);
	return { browserCalls, calls };
}

test('disabling the cursor or computer retains individual preferences', async () => {
	const { calls } = mount({ enabled: false });
	fireEvent.click(await screen.findByRole('switch', { name: '平滑移动' }));
	await waitFor(() => expect(toggle('平滑移动')).not.toBeChecked());
	fireEvent.click(toggle('显示虚拟光标'));
	await waitFor(() => expect(toggle('显示虚拟光标')).not.toBeChecked());
	expect(toggle('点击反馈')).toBeDisabled();
	fireEvent.click(toggle('启用电脑控制'));
	await waitFor(() => expect(toggle('启用电脑控制')).not.toBeChecked());
	expect(toggle('显示虚拟光标')).toBeDisabled();
	expect(calls).toHaveBeenLastCalledWith({
		config: { ...initial, smooth: false, showCursor: false, enabled: false },
	});
});

test.each([
	{ browser: true, blocked: false, computer: false, available: true },
	{ browser: true, blocked: true, computer: true, available: true },
	{ browser: false, blocked: false, computer: true, available: true },
	{ browser: false, blocked: false, computer: false, available: false },
	{ browser: true, blocked: true, computer: false, available: false },
])(
	'cursor availability with browser=$browser, blockAgent=$blocked and computer=$computer',
	async ({ browser, blocked, computer, available }) => {
		mount(
			{ enabled: browser, blockAgent: blocked },
			{ ...initial, enabled: computer }
		);
		await screen.findByRole('switch', { name: '显示虚拟光标' });
		for (const name of ['显示虚拟光标', '平滑移动', '点击反馈']) {
			if (available) expect(toggle(name)).toBeEnabled();
			else expect(toggle(name)).toBeDisabled();
		}
	}
);

test('different saved values are preserved until the user changes that option', async () => {
	const browser = {
		enabled: true,
		blockAgent: false,
		disableCursor: true,
		disableSmooth: false,
		disableClickFeedback: true,
		revision: 'browser-a',
	};
	const computer = { ...initial, smooth: false };
	const { browserCalls, calls } = mount(browser, computer);
	const smooth = await screen.findByRole('switch', { name: '平滑移动' });
	expect(toggle('显示虚拟光标')).toBeChecked();
	expect(toggle('点击反馈')).toBeChecked();
	expect(smooth).toBeChecked();
	expect(browserCalls).toHaveBeenCalledTimes(1);
	expect(calls).toHaveBeenCalledTimes(1);

	fireEvent.click(smooth);
	await waitFor(() => expect(smooth).not.toBeChecked());
	expect(browserCalls).toHaveBeenLastCalledWith({
		action: 'save',
		config: { ...browser, disableSmooth: true },
	});
	expect(calls).toHaveBeenCalledTimes(1);

	await waitFor(() => expect(toggle('点击反馈')).toBeEnabled());
	fireEvent.click(toggle('点击反馈'));
	await waitFor(() => expect(toggle('点击反馈')).not.toBeChecked());
	expect(calls).toHaveBeenLastCalledWith({
		config: { ...computer, clickFeedback: false },
	});
	expect(browserCalls).toHaveBeenCalledTimes(2);
});

test('a shared preference can be enabled without granting browser access', async () => {
	const browser = {
		enabled: true,
		blockAgent: true,
		disableClickFeedback: true,
		revision: 'browser-b',
	};
	const computer = { ...initial, clickFeedback: false };
	const { browserCalls, calls } = mount(browser, computer);
	const feedback = await screen.findByRole('switch', { name: '点击反馈' });
	expect(feedback).not.toBeChecked();
	fireEvent.click(feedback);
	await waitFor(() => expect(feedback).toBeChecked());
	expect(browserCalls).toHaveBeenLastCalledWith({
		action: 'save',
		config: { ...browser, disableClickFeedback: false },
	});
	expect(calls).toHaveBeenLastCalledWith({
		config: { ...computer, clickFeedback: true },
	});
	expect(toggle('允许智能体操作网页')).not.toBeChecked();
});

test('policy changes follow the connected Core and a stale read cannot undo a remote disable', async () => {
	const read = deferred<typeof initial>();
	const calls = vi.fn(({ config }) => config ?? read.promise);
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	mockCommand('computer_settings', calls);
	renderWithProviders(<ControlPane />);
	await waitFor(() => expect(calls).toHaveBeenCalled());
	const next = { ...initial, enabled: false, revision: 'computer-b' };
	act(() =>
		emitTauriEvent('core://devices', {
			kind: 'computer',
			settings: { config: next },
		})
	);
	await act(async () => read.resolve(initial));
	const enabled = toggle('启用电脑控制');
	expect(enabled).not.toBeChecked();
	expect(toggle('显示虚拟光标')).toBeEnabled();
	act(() =>
		emitTauriEvent('core://devices', {
			kind: 'browser',
			settings: { config: { enabled: true, blockAgent: true } },
		})
	);
	expect(enabled).not.toBeChecked();
	expect(toggle('显示虚拟光标')).toBeDisabled();
	fireEvent.click(enabled);
	await waitFor(() =>
		expect(calls).toHaveBeenLastCalledWith({
			config: { ...next, enabled: true },
		})
	);
});
