import { act, renderHook, waitFor } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { useDockStore } from '@/features/chat/components/dock/state';
import { sendPrompt } from '@/lib/agent-ipc/commands';
import { emitTauriEvent, mockCommand } from '@/test/tauri';
import { useCoreDevice } from '../core-device';

test('Auto waits for a device call, ignores other conversations and never opens the dock on receipt', async () => {
	const driver = vi.fn(() => ({}));
	const error = vi.fn();
	mockCommand('managed_device', driver);
	mockCommand('agent_cmd', () => ({ state: 'accepted' }));
	const { result, unmount } = renderHook(() =>
		useCoreDevice(true, 2, { kind: 'window', root: '/a' }, error)
	);
	useDockStore.setState({ tab: 'tools', open: false });
	for (const text of ['打开百度搜索', '继续', '只解释如何在 Chrome 打开网页']) {
		await sendPrompt(text, { root: '/a', id: 2 });
	}
	expect(driver).not.toHaveBeenCalled();
	expect(result.current.turn).toBeUndefined();
	const receive = (key: number, root: string) =>
		act(() =>
			emitTauriEvent('core://native-device', {
				key,
				root,
				id: 2,
				browser: true,
			})
		);
	receive(-4, '/b');
	expect(driver).toHaveBeenCalledWith({ action: { op: 'stop', key: -4 } });
	receive(-5, '/a');
	await waitFor(() =>
		expect(driver).toHaveBeenCalledWith({ action: { op: 'poll', key: -5 } })
	);
	expect(useDockStore.getState()).toMatchObject({ tab: 'tools', open: false });
	expect(result.current.controls).toBeFalsy();
	unmount();
	expect(driver).toHaveBeenCalledWith({ action: { op: 'stop', key: -5 } });
	expect(error).not.toHaveBeenCalled();
});
