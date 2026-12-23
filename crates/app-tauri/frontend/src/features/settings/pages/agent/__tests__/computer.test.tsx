import { fireEvent, screen, waitFor } from '@testing-library/react';
import { test, expect, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { mockCommand } from '@/test/tauri';
import { ComputerPane } from '../computer';

test('disabling the cursor or computer retains individual preferences', async () => {
	const initial = {
		enabled: true,
		showCursor: true,
		smooth: true,
		clickFeedback: true,
	};
	const calls = vi.fn(({ config }) => config ?? initial);
	mockCommand('computer_settings', calls);
	renderWithProviders(<ComputerPane />);
	const toggle = (name: string) => screen.getByRole('switch', { name });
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
