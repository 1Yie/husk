import { fireEvent, screen, waitFor } from '@testing-library/react';
import { test, expect, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { mockCommand } from '@/test/tauri';
import { BrowserPane } from '../browser';

test('agent access can be disabled without closing native tabs', async () => {
	const config = { enabled: true };
	const calls = vi.fn(() => ({ config }));
	mockCommand('browser_settings', calls);
	renderWithProviders(<BrowserPane />);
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
});

test('disabling the browser requires confirmation before closing live tabs', async () => {
	const config = {
		enabled: true,
	};
	const calls = vi.fn(() => ({ config }));
	mockCommand('browser_settings', calls);
	renderWithProviders(<BrowserPane />);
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
});

test('browser access does not request per-site grants', async () => {
	mockCommand('browser_settings', () => ({ config: { enabled: true } }));
	renderWithProviders(<BrowserPane />);
	expect(await screen.findByText(/智能体直接操作当前网页/)).toBeVisible();
	expect(screen.queryByText(/首次操作时询问|始终允许/)).toBeNull();
});

test('legacy credentials are cleared only after explicit confirmation', async () => {
	const calls = vi.fn(() => ({ config: { enabled: true }, legacy: true }));
	mockCommand('browser_settings', calls);
	renderWithProviders(<BrowserPane />);
	fireEvent.click(await screen.findByRole('button', { name: '清理令牌' }));
	expect(calls).toHaveBeenCalledTimes(1);
	fireEvent.click(screen.getByRole('button', { name: '删除令牌' }));
	await waitFor(() =>
		expect(calls).toHaveBeenCalledWith(
			expect.objectContaining({ action: 'clearLegacy' })
		)
	);
});
