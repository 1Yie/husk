import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { GeneralPane } from '../index';
import { renderWithProviders } from '@/test/render';
import { deferred, mockCommand, tauri } from '@/test/tauri';

test('changing 审批超时 stores the bound in seconds', async () => {
	const user = userEvent.setup();
	mockCommand(
		'agent_session',
		() => ({
			desktop_notifications: true,
			approval_timeout_secs: 300,
			question_timeout_secs: 600,
		}),
		'get_default_prefs'
	);
	mockCommand(
		'agent_session',
		() => ({ config: { providers: {} } }),
		'get_app_config'
	);
	mockCommand('agent_session', () => ({ success: true }), 'set_default_prefs');
	renderWithProviders(<GeneralPane />);

	// The stored bound is what the row shows before anything is touched.
	const select = await screen.findByRole('button', { name: '审批超时' });
	expect(select).toHaveTextContent('5 分钟');

	await user.click(select);
	await user.click(
		await screen.findByRole('menuitemradio', { name: '2 分钟' })
	);
	// Minutes are the label; the host takes seconds.
	await waitFor(() =>
		expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
			op: 'set_default_prefs',
			payload: { approval_timeout_secs: 120 },
		})
	);
	expect(select).toHaveTextContent('2 分钟');
});

test('the compaction threshold rolls back to the last saved value on failure', async () => {
	const user = userEvent.setup();
	mockCommand(
		'agent_session',
		() => ({ compact_at: 0.7 }),
		'get_default_prefs'
	);
	mockCommand('agent_session', () => ({ config: {} }), 'get_app_config');
	mockCommand(
		'agent_session',
		async () => {
			throw new Error('write failed');
		},
		'set_default_prefs'
	);
	renderWithProviders(<GeneralPane />);
	const select = await screen.findByRole('button', { name: '自动压缩阈值' });
	await waitFor(() => expect(select).toHaveTextContent('70%'));
	await user.click(select);
	await user.click(await screen.findByRole('menuitemradio', { name: '90%' }));
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'set_default_prefs',
		payload: { compact_at: 0.9 },
	});
	await waitFor(() => expect(select).toHaveTextContent('70%'));
});

test('permission descriptions explain actions without guessing a kernel version', async () => {
	mockCommand('agent_session', () => ({}), 'get_default_prefs');
	mockCommand('agent_session', () => ({ config: {} }), 'get_app_config');
	renderWithProviders(<GeneralPane />);

	expect(await screen.findByText(/自动应用常规编辑/)).toBeInTheDocument();
	expect(screen.getByText(/自动执行常规操作/)).toBeInTheDocument();
	expect(screen.getByText(/自动批准授权范围内的工具调用/)).toBeInTheDocument();
	expect(screen.queryByText(/旧版内核/)).toBeNull();
});

test('permission defaults follow kernel support and roll back failed changes', async () => {
	const user = userEvent.setup();
	mockCommand(
		'agent_session',
		() => ({ permission_modes: ['default', 'readOnly'] }),
		'get_default_prefs'
	);
	mockCommand('agent_session', () => ({ config: {} }), 'get_app_config');
	mockCommand(
		'agent_session',
		async () => {
			throw new Error('write failed');
		},
		'set_default_prefs'
	);
	renderWithProviders(<GeneralPane />);
	const readOnly = await screen.findByRole('button', { name: /^只读/ });
	const current = screen.getByRole('button', { name: /^默认/, pressed: true });
	expect(screen.queryByRole('button', { name: /^自动 / })).toBeNull();
	await user.click(readOnly);
	await waitFor(() =>
		expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
			op: 'set_default_prefs',
			payload: { permission_mode: 'readOnly' },
		})
	);
	await waitFor(() => expect(current).toHaveAttribute('aria-pressed', 'true'));
	expect(readOnly).toHaveAttribute('aria-pressed', 'false');
});

test('sandbox reports unavailable isolation and prevents enabling a fallback', async () => {
	mockCommand(
		'agent_session',
		() => ({ sandbox_enabled: false }),
		'get_default_prefs'
	);
	mockCommand('agent_session', () => ({ config: {} }), 'get_app_config');
	mockCommand(
		'agent_session',
		() => ({
			backend: 'landlock',
			filesystem: true,
			network: false,
			command_limits: false,
		}),
		'get_sandbox_info'
	);
	renderWithProviders(<GeneralPane />);
	await screen.findByText(/landlock 无法同时隔离文件和网络/);
	expect(screen.getByRole('switch', { name: '启用沙盒' })).toBeDisabled();
	expect(screen.getByRole('button', { name: '沙盒网络访问' })).toBeDisabled();
});

test('sandbox preserves the last saved state and lets users clear stale limits', async () => {
	const user = userEvent.setup();
	mockCommand(
		'agent_session',
		() => ({ sandbox_enabled: true, sandbox_max_memory_mb: 512 }),
		'get_default_prefs'
	);
	mockCommand('agent_session', () => ({ config: {} }), 'get_app_config');
	mockCommand(
		'agent_session',
		() => ({
			backend: 'sandbox-exec',
			filesystem: true,
			network: true,
			command_limits: false,
		}),
		'get_sandbox_info'
	);
	mockCommand(
		'agent_session',
		async (args) => {
			if (
				(args?.payload as { sandbox_enabled?: boolean })?.sandbox_enabled ===
				false
			)
				throw new Error('write failed');
			return { success: true };
		},
		'set_default_prefs'
	);
	renderWithProviders(<GeneralPane />);
	await screen.findByText(/不支持已设上限/);
	const toggle = screen.getByRole('switch', { name: '启用沙盒' });
	await user.click(toggle);
	await waitFor(() => expect(toggle).toBeEnabled());
	expect(toggle).toBeChecked();
	expect(screen.getByRole('button', { name: '沙盒进程数上限' })).toBeDisabled();
	const memory = screen.getByRole('button', { name: '沙盒内存上限' });
	await user.click(memory);
	await user.click(
		await screen.findByRole('menuitemradio', { name: '默认（不限制）' })
	);
	await waitFor(() => expect(memory).toBeDisabled());
	expect(memory).toHaveTextContent('默认（不限制）');
});

const isolation = {
	backend: 'test-sandbox',
	filesystem: true,
	network: true,
	command_limits: true,
};

async function openGeneral() {
	mockCommand(
		'agent_session',
		() => ({ sandbox_enabled: true, compact_at: 0.8 }),
		'get_default_prefs'
	);
	mockCommand('agent_session', () => ({ config: {} }), 'get_app_config');
	mockCommand('agent_session', () => isolation, 'get_sandbox_info');
	const pane = renderWithProviders(<GeneralPane />);
	await screen.findByText(/test-sandbox · 文件与网络隔离已启用/);
	return pane;
}

test('sandbox edits leave siblings usable and a failed edit preserves the next change', async () => {
	const user = userEvent.setup();
	const first = deferred<void>();
	const save = vi
		.fn()
		.mockReturnValueOnce(first.promise)
		.mockResolvedValue({ success: true });
	mockCommand('agent_session', save, 'set_default_prefs');
	await openGeneral();
	const enabled = screen.getByRole('switch', { name: '启用沙盒' });
	const network = screen.getByRole('button', { name: '沙盒网络访问' });
	const memory = screen.getByRole('button', { name: '沙盒内存上限' });
	const processes = screen.getByRole('button', { name: '沙盒进程数上限' });
	await user.click(network);
	await user.click(
		await screen.findByRole('menuitemradio', { name: '始终禁止' })
	);
	for (const control of [enabled, network, memory, processes])
		expect(control).toBeEnabled();
	expect(network).toHaveTextContent('始终禁止');
	await user.click(memory);
	await user.click(
		await screen.findByRole('menuitemradio', { name: '512 MB' })
	);
	expect(memory).toHaveTextContent('512 MB');
	expect(save).toHaveBeenCalledTimes(1);
	await act(async () => first.reject(new Error('write failed')));
	expect(network).toHaveTextContent('自动');
	expect(memory).toHaveTextContent('512 MB');
	expect(save).toHaveBeenLastCalledWith({
		op: 'set_default_prefs',
		payload: { sandbox_max_memory_mb: 512 },
	});
});

test('a delayed reload retains sandbox capability and cannot overwrite a saved notification edit', async () => {
	const user = userEvent.setup();
	const pane = await openGeneral();
	pane.unmount();
	const info = deferred<typeof isolation>();
	mockCommand('agent_session', () => info.promise, 'get_sandbox_info');
	mockCommand(
		'agent_session',
		() => ({
			sandbox_enabled: true,
			notification_sound: true,
			compact_at: 0.7,
		}),
		'get_default_prefs'
	);
	renderWithProviders(<GeneralPane />);
	expect(screen.getByRole('switch', { name: '启用沙盒' })).toBeEnabled();
	expect(screen.getByRole('button', { name: '沙盒网络访问' })).toBeEnabled();
	const sound = screen.getByRole('switch', { name: '提示音' });
	expect(sound).toBeChecked();
	await user.click(sound);
	expect(sound).not.toBeChecked();
	await act(async () => info.resolve(isolation));
	expect(sound).not.toBeChecked();
	expect(
		screen.getByRole('button', { name: '自动压缩阈值' })
	).toHaveTextContent('70%');
});

test('rechecking sandbox support supersedes the cached capability when the backend changes', async () => {
	const pane = await openGeneral();
	pane.unmount();
	const info = deferred<typeof isolation>();
	mockCommand('agent_session', () => info.promise, 'get_sandbox_info');
	renderWithProviders(<GeneralPane />);
	const network = screen.getByRole('button', { name: '沙盒网络访问' });
	expect(network).toBeEnabled();
	await act(async () => info.resolve({ ...isolation, network: false }));
	expect(network).toBeDisabled();
	expect(screen.getByRole('button', { name: '沙盒内存上限' })).toBeDisabled();
	// An existing opt-in may still be switched off.
	expect(screen.getByRole('switch', { name: '启用沙盒' })).toBeEnabled();
});

test('rapid threshold changes remain editable and roll back to the last confirmed value across pane mounts', async () => {
	const user = userEvent.setup();
	const first = deferred<void>();
	const second = deferred<void>();
	const save = vi
		.fn()
		.mockReturnValueOnce(first.promise)
		.mockReturnValueOnce(second.promise);
	mockCommand('agent_session', save, 'set_default_prefs');
	const pane = await openGeneral();
	const threshold = screen.getByRole('button', { name: '自动压缩阈值' });
	await user.click(threshold);
	await user.click(await screen.findByRole('menuitemradio', { name: '70%' }));
	expect(threshold).toBeEnabled();
	expect(threshold).toHaveTextContent('70%');
	await user.click(threshold);
	await user.click(await screen.findByRole('menuitemradio', { name: '90%' }));
	expect(threshold).toHaveTextContent('90%');
	expect(save).toHaveBeenCalledTimes(1);
	pane.unmount();
	renderWithProviders(<GeneralPane />);
	const reopened = screen.getByRole('button', { name: '自动压缩阈值' });
	expect(reopened).toHaveTextContent('90%');
	await act(async () => first.resolve());
	expect(reopened).toHaveTextContent('90%');
	expect(save).toHaveBeenCalledTimes(2);
	await act(async () => second.reject(new Error('write failed')));
	expect(reopened).toHaveTextContent('70%');
});
