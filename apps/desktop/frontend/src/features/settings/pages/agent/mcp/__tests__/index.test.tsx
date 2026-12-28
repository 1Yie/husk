import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { TooltipProvider } from '@/components/ui/tooltip';
import { McpPane } from '../index';
import { PluginsPane } from '../../plugins';
import { pluginError } from '../../shared/plugin-grant';
import type { AgentOverview, PluginItem } from '@/lib/agent-ipc/sessions';
import { deferred, mockCommand, modelInfo, tauri } from '@/test/tauri';

const args = [
	'--file',
	'project data/a b',
	'',
	'"quoted"',
	'C:\\folder',
	'line\nbreak',
];
const plugin: PluginItem = {
	id: 'daily',
	revision: 'rev1',
	epoch: 7,
	grantTarget: 'selection',
	name: 'Daily',
	version: '',
	dir: '/work/.husk/plugins/custom',
	entry: { command: '/usr/local/bin/node', args: ['--file', '/work/data'] },
	editEntry: { command: 'node', args },
	tools: [],
	commands: 0,
	sandboxed: true,
	repoLocal: true,
	enabled: true,
	trusted: true,
	connected: false,
};
const overview = (plugins: PluginItem[]): AgentOverview => ({
	model: modelInfo(),
	instructions: '',
	skills: [],
	plugins,
	subagents: [],
});

const daily = {
	...plugin,
	repoLocal: false,
	hooks: [{ event: 'before_tool_execute', command: 'node' }],
};
const weekly = { ...daily, id: 'weekly', name: 'Weekly', dir: '/other' };

for (const Pane of [PluginsPane, McpPane]) {
	test(`${Pane.name} exposes a keyboard disclosure separate from its controls`, async () => {
		const user = userEvent.setup();
		render(<Pane ov={overview([daily])} onReload={vi.fn()} />, {
			wrapper: TooltipProvider,
		});
		const trigger = screen.getByRole('button', {
			name: /^Daily/,
			expanded: false,
		});
		const toggle = screen.getByRole('switch');
		const remove = screen.getByRole('button', { name: '删除' });
		expect(trigger.tabIndex).toBe(0);
		expect(trigger).not.toContainElement(toggle);
		expect(trigger).not.toContainElement(remove);
		act(() => trigger.focus());
		await user.keyboard('{Enter}');
		expect(trigger).toHaveFocus();
		expect(trigger).toHaveAttribute('aria-expanded', 'true');
		expect(
			document.getElementById(trigger.getAttribute('aria-controls')!)
		).toBeVisible();
		await user.keyboard(' ');
		expect(trigger).toHaveAttribute('aria-expanded', 'false');
		await user.click(screen.getByText('Daily'));
		expect(trigger).toHaveAttribute('aria-expanded', 'true');
		await user.click(remove);
		expect(screen.getByRole('dialog')).toBeVisible();
		expect(trigger).toHaveAttribute('aria-expanded', 'true');
		expect(tauri.invoke).not.toHaveBeenCalled();
	});

	test(`${Pane.name} keeps sibling controls and focus through a grant and a registry refresh`, async () => {
		const user = userEvent.setup();
		const reply = deferred<{ plugins: PluginItem[] }>();
		mockCommand('agent_session', () => reply.promise, 'set_plugin_enabled');
		const onReload = vi.fn();
		const page = (rows: PluginItem[]) => (
			<Pane ov={overview(rows)} onReload={onReload} />
		);
		const view = render(page([daily, weekly]), { wrapper: TooltipProvider });
		const [toggle, sibling] = screen.getAllByRole('switch');
		const otherDelete = screen.getAllByRole('button', { name: '删除' })[1];
		await user.click(toggle);
		expect(screen.getByRole('button', { name: /^Daily/ })).toHaveAttribute(
			'aria-expanded',
			'false'
		);
		expect(toggle).toBeEnabled();
		expect(toggle).not.toBeChecked();
		expect(sibling).toBeEnabled();
		expect(sibling).toBeChecked();
		act(() => sibling.focus());
		const updated = [
			{ ...daily, enabled: false, trusted: false, epoch: 8 },
			{ ...weekly, epoch: 8 },
		];
		await act(async () => reply.resolve({ plugins: updated }));
		expect(onReload).toHaveBeenCalledOnce();
		expect(toggle).not.toBeChecked();
		expect(sibling).toHaveFocus();
		view.rerender(page(updated));
		expect(sibling).toHaveFocus();
		expect(otherDelete).toBeInTheDocument();
		expect(toggle).not.toBeChecked();
		await user.click(sibling);
		expect(tauri.invoke).toHaveBeenLastCalledWith('agent_session', {
			op: 'set_plugin_enabled',
			payload: expect.objectContaining({
				epoch: 8,
				source: weekly.dir,
				grantTarget: weekly.grantTarget,
			}),
		});
	});

	test(`${Pane.name} invalidates an old delete confirmation without replacing its trigger`, async () => {
		const user = userEvent.setup();
		const page = (row: PluginItem) => (
			<Pane ov={overview([row])} onReload={vi.fn()} />
		);
		const view = render(page(daily), { wrapper: TooltipProvider });
		const button = screen.getByRole('button', { name: '删除' });
		await user.click(button);
		expect(screen.getByRole('dialog')).toBeVisible();
		view.rerender(page({ ...daily, epoch: 8 }));
		expect(screen.queryByRole('dialog')).toBeNull();
		expect(button).toBeInTheDocument();
		expect(tauri.invoke).not.toHaveBeenCalled();
	});
}

test('failed grants roll back only the affected switch', async () => {
	const user = userEvent.setup();
	const reply = deferred<never>();
	mockCommand('agent_session', () => reply.promise, 'set_plugin_enabled');
	const onReload = vi.fn();
	render(<McpPane ov={overview([daily, weekly])} onReload={onReload} />, {
		wrapper: TooltipProvider,
	});
	const [toggle, sibling] = screen.getAllByRole('switch');
	await user.click(toggle);
	expect(toggle).not.toBeChecked();
	expect(sibling).toBeEnabled();
	await act(async () => reply.reject(new Error('failed')));
	expect(onReload).toHaveBeenCalledOnce();
	expect(toggle).toBeChecked();
	expect(sibling).toBeChecked();
});

test('a late grant from the previous selection cannot replace a newer receipt', async () => {
	const user = userEvent.setup();
	const previous = deferred<{ plugins: PluginItem[] }>();
	const current = { ...daily, grantTarget: 'new-selection' };
	const disabled = { ...current, enabled: false, trusted: false, epoch: 8 };
	mockCommand(
		'agent_session',
		(args) =>
			(args?.payload as PluginItem).grantTarget === current.grantTarget
				? { plugins: [disabled] }
				: previous.promise,
		'set_plugin_enabled'
	);
	const page = (row: PluginItem) => (
		<McpPane ov={overview([row])} onReload={vi.fn()} />
	);
	const view = render(page(daily), { wrapper: TooltipProvider });
	await user.click(screen.getByRole('switch'));
	view.rerender(page(current));
	const toggle = screen.getByRole('switch');
	expect(toggle).toBeChecked();
	await user.click(toggle);
	expect(toggle).not.toBeChecked();
	await act(async () =>
		previous.resolve({
			plugins: [{ ...disabled, grantTarget: daily.grantTarget }],
		})
	);
	expect(toggle).not.toBeChecked();
});

test('overlapping connector probes each retain their own progress', async () => {
	const user = userEvent.setup();
	const first = deferred<{ ok: boolean }>();
	const second = deferred<{ ok: boolean }>();
	mockCommand('mcp_probe', (args) =>
		args?.id === daily.id ? first.promise : second.promise
	);
	render(<McpPane ov={overview([daily, weekly])} onReload={vi.fn()} />, {
		wrapper: TooltipProvider,
	});
	const [a, b] = screen.getAllByRole('button', { name: '重连' });
	await user.click(a);
	await user.click(b);
	expect(a).toBeDisabled();
	expect(b).toBeDisabled();
	await act(async () => first.resolve({ ok: true }));
	expect(a).toBeEnabled();
	expect(b).toBeDisabled();
	await act(async () => second.resolve({ ok: false }));
	expect(b).toBeEnabled();
});

test('saving one connector preserves its source and each argument', async () => {
	const user = userEvent.setup();
	mockCommand('agent_session', () => ({ success: true }), 'add_mcp');
	mockCommand('agent_session', () => ({ plugins: [] }), 'reload_mcp');
	const view = render(<McpPane ov={overview([plugin])} onReload={vi.fn()} />, {
		wrapper: TooltipProvider,
	});
	await user.click(screen.getByRole('button', { name: '编辑' }));
	view.rerender(
		<McpPane
			ov={overview([
				{ ...plugin, revision: 'rev2', epoch: 8, grantTarget: 'new-selection' },
			])}
			onReload={vi.fn()}
		/>
	);
	await user.click(await screen.findByRole('button', { name: '保存' }));
	await waitFor(() =>
		expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
			op: 'add_mcp',
			payload: expect.objectContaining({
				id: 'daily',
				source: plugin.dir,
				revision: 'rev1',
				epoch: 7,
				grantTarget: 'selection',
				command: 'node',
				args,
			}),
		})
	);
});

test('reconnecting one of two rows refreshes the live overview', async () => {
	const user = userEvent.setup();
	const reload = vi.fn();
	mockCommand('mcp_probe', () => ({ ok: true, tools: ['alpha'] }));
	render(
		<McpPane
			ov={overview([{ ...plugin, dir: '/user/mcp/daily' }, plugin])}
			onReload={reload}
		/>,
		{ wrapper: TooltipProvider }
	);
	const buttons = screen.getAllByRole('button', { name: /重连/ });
	await user.click(buttons[1]);
	await waitFor(() =>
		expect(tauri.invoke).toHaveBeenCalledWith('mcp_probe', {
			id: 'daily',
			source: plugin.dir,
			revision: 'rev1',
			epoch: 7,
			grantTarget: 'selection',
		})
	);
	await waitFor(() => expect(reload).toHaveBeenCalled());
});

test('trust uses the reviewed workspace version and waits for acknowledgement', async () => {
	const user = userEvent.setup();
	let resolve!: (value: unknown) => void;
	const request = new Promise((done) => {
		resolve = done;
	});
	mockCommand('agent_session', () => request, 'set_plugin_enabled');
	const reload = vi.fn();
	render(
		<McpPane
			ov={overview([{ ...plugin, enabled: false, trusted: false }])}
			onReload={reload}
		/>,
		{ wrapper: TooltipProvider }
	);
	expect(screen.getByText('待信任')).toBeVisible();
	expect(screen.getByRole('switch', { checked: false })).toBeDisabled();
	expect(tauri.invoke).not.toHaveBeenCalled();
	await user.click(screen.getByRole('button', { name: '信任' }));
	expect(screen.queryByRole('dialog')).toBeNull();
	expect(screen.getByRole('button', { name: '信任' })).toBeDisabled();
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'set_plugin_enabled',
		payload: {
			id: 'daily',
			source: plugin.dir,
			revision: 'rev1',
			epoch: 7,
			grantTarget: 'selection',
			enabled: true,
			scope: 'workspace',
		},
	});
	expect(reload).not.toHaveBeenCalled();
	expect(screen.queryByRole('switch', { checked: true })).toBeNull();
	resolve({ plugins: [plugin] });
	await waitFor(() => expect(reload).toHaveBeenCalled());
});

test('a global connector switch grants the version currently on screen and revokes it without a dialog', async () => {
	const user = userEvent.setup();
	const inactive = {
		...plugin,
		repoLocal: false,
		enabled: false,
		trusted: false,
	};
	const active = {
		...inactive,
		grantTarget: 'other-session',
		epoch: 8,
		enabled: true,
		trusted: true,
	};
	const reload = vi.fn();
	const pane = (p: PluginItem) => (
		<McpPane ov={overview([p])} onReload={reload} />
	);
	const view = render(pane(inactive), { wrapper: TooltipProvider });
	mockCommand(
		'agent_session',
		(args) => ({
			plugins: [
				(args?.payload as { enabled: boolean }).enabled ? active : inactive,
			],
		}),
		'set_plugin_enabled'
	);
	expect(screen.getByText('已禁用')).toBeVisible();
	expect(screen.queryByRole('button', { name: '信任' })).toBeNull();
	view.rerender(pane({ ...inactive, grantTarget: 'other-session' }));
	expect(tauri.invoke).not.toHaveBeenCalled();
	await user.click(screen.getByRole('switch', { name: '启用 daily' }));
	expect(screen.queryByRole('dialog')).toBeNull();
	expect(tauri.invoke).toHaveBeenLastCalledWith('agent_session', {
		op: 'set_plugin_enabled',
		payload: {
			id: 'daily',
			source: plugin.dir,
			revision: 'rev1',
			epoch: 7,
			grantTarget: 'other-session',
			enabled: true,
			scope: 'workspace',
		},
	});
	view.rerender(pane(active));
	await user.click(screen.getByRole('switch', { name: '撤销 daily' }));
	expect(tauri.invoke).toHaveBeenLastCalledWith('agent_session', {
		op: 'set_plugin_enabled',
		payload: expect.objectContaining({
			epoch: 8,
			enabled: false,
			grantTarget: 'other-session',
		}),
	});
	expect(reload).toHaveBeenCalledTimes(2);
});

test('only approved host errors are displayed, even with localized prefixes', () => {
	for (const raw of [
		'连接失败：Authorization: Bearer secret',
		'握手异常\n/etc/secret',
		'permission denied: /secret',
		'服务地址已变化，请重新填写请求头 secret',
	]) {
		expect(pluginError(new Error(raw))).toBe('请检查配置后重试。');
	}
	expect(pluginError('服务地址已变化，请重新填写请求头')).toBe(
		'服务地址已变化，请重新填写请求头'
	);
});

test('a live connector keeps the simple switch without extra actions or scope labels', () => {
	render(
		<McpPane
			ov={overview([
				{ ...plugin, scope: 'workspace', connected: true, tools: ['daily'] },
			])}
			onReload={vi.fn()}
		/>,
		{ wrapper: TooltipProvider }
	);
	expect(screen.getByRole('switch', { checked: true })).toBeTruthy();
	expect(screen.queryByRole('button', { name: '重连' })).toBeNull();
	expect(screen.queryByText('此工作区')).toBeNull();
});

test('failed connections show a single actionable error instead of a transport trace', () => {
	render(
		<McpPane
			ov={overview([{ ...plugin, error: 'Connection refused (os error 61)' }])}
			onReload={vi.fn()}
		/>,
		{ wrapper: TooltipProvider }
	);
	expect(screen.getByText('无法连接，请检查服务是否已启动。')).toBeTruthy();
	expect(screen.queryByText(/Connection refused|os error/)).toBeNull();
});

test('untrusted repository connectors do not suggest a reconnect before consent', async () => {
	const user = userEvent.setup();
	render(
		<McpPane
			ov={overview([{ ...plugin, enabled: false, trusted: false }])}
			onReload={vi.fn()}
		/>,
		{ wrapper: TooltipProvider }
	);
	await user.click(screen.getByText('Daily'));
	expect(screen.getByText('待信任')).toBeTruthy();
	expect(screen.getByText('尚未连接')).toBeTruthy();
	expect(screen.queryByRole('button', { name: '重连' })).toBeNull();
});

test('a repository hook cannot be loaded by the switch before explicit trust', async () => {
	const user = userEvent.setup();
	render(
		<PluginsPane
			ov={overview([
				{
					...plugin,
					enabled: false,
					trusted: false,
					hooks: [{ event: 'before_tool_execute', command: 'node' }],
					error: 'error loading library: bind failed',
				},
			])}
			onReload={vi.fn()}
		/>,
		{ wrapper: TooltipProvider }
	);
	expect(screen.queryByText(/bind failed/)).toBeNull();
	mockCommand(
		'agent_session',
		() => ({ plugins: [plugin] }),
		'set_plugin_enabled'
	);
	expect(screen.getByText('待信任')).toBeVisible();
	const toggle = screen.getByRole('switch', { checked: false });
	expect(toggle).toBeDisabled();
	await user.click(toggle);
	expect(tauri.invoke).not.toHaveBeenCalled();
	await user.click(screen.getByRole('button', { name: '信任' }));
	expect(screen.queryByRole('dialog')).toBeNull();
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'set_plugin_enabled',
		payload: expect.objectContaining({
			source: plugin.dir,
			enabled: true,
			scope: 'workspace',
			revision: 'rev1',
			epoch: 7,
			grantTarget: 'selection',
		}),
	});
});

test('a saved workspace grant can reconnect after an initial handshake failure', async () => {
	const user = userEvent.setup();
	mockCommand('mcp_probe', () => ({ ok: true, tools: [] }));
	const reload = vi.fn();
	render(
		<McpPane
			ov={overview([
				{
					...plugin,
					enabled: false,
					trusted: false,
					scope: 'workspace',
					supported: true,
				},
			])}
			onReload={reload}
		/>,
		{ wrapper: TooltipProvider }
	);
	await user.click(screen.getByRole('button', { name: '重连' }));
	await waitFor(() => expect(reload).toHaveBeenCalledOnce());
});

test('an authorization held by another window disables edit and removal', () => {
	render(
		<McpPane
			ov={overview([
				{ ...plugin, inUseElsewhere: true, enabled: false, trusted: false },
			])}
			onReload={vi.fn()}
		/>,
		{ wrapper: TooltipProvider }
	);
	expect(screen.getByRole('switch')).toBeDisabled();
	expect(screen.queryByRole('button', { name: '重连' })).toBeNull();
	for (const name of ['编辑', '删除']) {
		expect(screen.getByRole('button', { name }).hasAttribute('disabled')).toBe(
			true
		);
	}
});

test('a claimed single-use grant remains revocable and cannot be reconnected', async () => {
	const user = userEvent.setup();
	const reload = vi.fn();
	mockCommand('agent_session', () => ({ plugins: [] }), 'set_plugin_enabled');
	render(
		<McpPane
			ov={overview([
				{ ...plugin, enabled: false, scope: 'once', oneShotInFlight: true },
			])}
			onReload={reload}
		/>,
		{ wrapper: TooltipProvider }
	);
	expect(screen.getByRole('switch', { checked: true })).toBeEnabled();
	expect(screen.queryByText('已断开')).toBeNull();
	expect(screen.queryByRole('button', { name: '重连' })).toBeNull();
	for (const name of ['编辑', '删除']) {
		expect(screen.getByRole('button', { name }).hasAttribute('disabled')).toBe(
			true
		);
	}
	await user.click(screen.getByRole('switch', { name: '撤销 daily' }));
	await waitFor(() => expect(reload).toHaveBeenCalled());
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'set_plugin_enabled',
		payload: expect.objectContaining({ id: plugin.id, enabled: false }),
	});
});
