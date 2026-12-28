import { fireEvent, screen, waitFor } from '@testing-library/react';
import { test, expect, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { mockCommand } from '@/test/tauri';
import { ControlPane } from '../control';

const config = { enabled: true, blockAgent: false, revision: 'browser-1' };
const computer = {
	enabled: true,
	showCursor: true,
	smooth: true,
	clickFeedback: true,
	revision: 'computer-1',
};

function mount(legacy = false) {
	const calls = vi.fn(({ config: next }) => ({
		config: next ?? config,
		legacy,
	}));
	const computerCalls = vi.fn(({ config: next }) => next ?? computer);
	mockCommand('browser_settings', calls);
	mockCommand('computer_settings', computerCalls);
	renderWithProviders(<ControlPane />);
	return { calls, computerCalls };
}

test('agent access can be disabled without closing native tabs', async () => {
	const { calls, computerCalls } = mount();
	const toggle = await screen.findByRole('switch', {
		name: '允许智能体操作网页',
	});
	expect(screen.queryByLabelText('服务地址')).toBeNull();
	fireEvent.click(toggle);
	await waitFor(() =>
		expect(calls).toHaveBeenCalledWith({
			action: 'save',
			config: { ...config, blockAgent: true },
		})
	);
	expect(screen.getByRole('switch', { name: '启用浏览器' })).toBeChecked();
	expect(screen.getByRole('switch', { name: '启用电脑控制' })).toBeChecked();
	expect(computerCalls).toHaveBeenCalledTimes(1);
});

test('disabling the browser requires confirmation before closing live tabs', async () => {
	const { calls, computerCalls } = mount();
	const enabled = await screen.findByRole('switch', { name: '启用浏览器' });
	fireEvent.click(enabled);
	expect(calls).toHaveBeenCalledTimes(1);
	fireEvent.click(screen.getByText('取消'));
	expect(enabled).toBeChecked();
	fireEvent.click(enabled);
	fireEvent.click(screen.getByRole('button', { name: '关闭浏览器' }));
	await waitFor(() =>
		expect(calls).toHaveBeenCalledWith({
			action: 'save',
			config: { ...config, enabled: false },
		})
	);
	expect(computerCalls).toHaveBeenCalledTimes(1);
});

test('browser access does not request per-site grants', async () => {
	mount();
	expect(await screen.findByText(/智能体直接操作当前网页/)).toBeVisible();
	expect(screen.queryByText(/首次操作时询问|始终允许/)).toBeNull();
});

test('legacy credentials are cleared only after explicit confirmation', async () => {
	const { calls, computerCalls } = mount(true);
	fireEvent.click(await screen.findByRole('button', { name: '清理令牌' }));
	expect(calls).toHaveBeenCalledTimes(1);
	fireEvent.click(screen.getByRole('button', { name: '删除令牌' }));
	await waitFor(() =>
		expect(calls).toHaveBeenCalledWith({ action: 'clearLegacy', config })
	);
	expect(computerCalls).toHaveBeenCalledTimes(1);
});

test('one cursor group updates both devices and retains preferences when hidden', async () => {
	const { calls, computerCalls } = mount();
	const smooth = await screen.findByRole('switch', { name: '平滑移动' });
	expect(smooth).toBeChecked();
	expect(screen.getByRole('switch', { name: '显示虚拟光标' })).toBeChecked();
	expect(screen.getByRole('switch', { name: '点击反馈' })).toBeChecked();
	fireEvent.click(smooth);
	await waitFor(() => expect(smooth).not.toBeChecked());
	expect(calls).toHaveBeenLastCalledWith({
		action: 'save',
		config: { ...config, disableSmooth: true },
	});
	expect(computerCalls).toHaveBeenLastCalledWith({
		config: { ...computer, smooth: false },
	});
	const toggle = screen.getByRole('switch', { name: '显示虚拟光标' });
	await waitFor(() => expect(toggle).toBeEnabled());
	fireEvent.click(toggle);
	await waitFor(() => expect(toggle).not.toBeChecked());
	expect(smooth).toBeDisabled();
	expect(screen.getByRole('switch', { name: '点击反馈' })).toBeDisabled();
	expect(calls).toHaveBeenLastCalledWith({
		action: 'save',
		config: { ...config, disableSmooth: true, disableCursor: true },
	});
	expect(computerCalls).toHaveBeenLastCalledWith({
		config: { ...computer, smooth: false, showCursor: false },
	});
});
