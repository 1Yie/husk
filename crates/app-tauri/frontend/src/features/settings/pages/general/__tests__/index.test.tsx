import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test } from 'vitest';
import { GeneralPane } from '../index';
import { renderWithProviders } from '@/test/render';
import { mockCommand, tauri } from '@/test/tauri';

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
