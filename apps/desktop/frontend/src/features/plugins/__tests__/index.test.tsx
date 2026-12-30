import { screen, within, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { mockCommand, tauri } from '@/test/tauri';
import { PluginsPage } from '..';
import { parseManifest } from '../catalog';

const plugin = {
	name: 'Review',
	id: 'review',
	dir: '/config/plugins/review',
	version: '1.0',
	tools: [],
	commands: 1,
	package: true,
	revision: 'v1',
	epoch: 7,
	grantTarget: 'target',
	commandList: [
		{
			name: 'check',
			qualified: 'review:check',
			action: 'prompt:Check',
			description: 'Check',
		},
	],
};
const bridge = {
	...plugin,
	id: 'bridge',
	name: 'Bridge',
	package: false,
	kind: 'mcp',
	entry: { url: 'https://example.com' },
	contexts: 1,
	hooks: [{ event: 'before_tool_execute' }],
};
function setup(plugins: unknown[] = [plugin, bridge]) {
	mockCommand(
		'agent_session',
		() => ({ plugins, workspaceAvailable: true, grantTarget: 'target' }),
		'plugin_list'
	);
	renderWithProviders(<PluginsPage onClose={vi.fn()} />);
	return userEvent.setup();
}
test('plugin management excludes MCP even with hooks, commands and providers', async () => {
	const user = setup();
	await user.click(await screen.findByText('Review'));
	expect(screen.getByText('/review:check')).toBeInTheDocument();
	expect(screen.queryByText('Bridge')).toBeNull();
	expect(screen.queryByText('连接器')).toBeNull();
	await user.click(screen.getByRole('button', { name: '发现插件' }));
	expect(screen.queryByText('连接器')).toBeNull();
	expect(() => parseManifest(JSON.stringify(bridge))).toThrow(/MCP/);
});
test('installation requires confirmation and never grants or changes MCP', async () => {
	const user = setup([]);
	const install = vi.fn(() => ({ success: true }));
	mockCommand('agent_session', install, 'plugin_install');
	await screen.findByText('暂无插件');
	await user.click(screen.getByRole('button', { name: '发现插件' }));
	await user.click(screen.getAllByRole('button', { name: '安装' })[0]);
	expect(install).not.toHaveBeenCalled();
	await user.click(
		within(screen.getByRole('dialog')).getByRole('button', { name: '安装' })
	);
	await waitFor(() => expect(install).toHaveBeenCalledTimes(1));
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'plugin_install',
		payload: expect.objectContaining({
			grantTarget: 'target',
			repoLocal: false,
			id: 'change-review',
		}),
	});
	expect(
		tauri.invoke.mock.calls.filter(([, args]) =>
			/mcp|set_plugin_enabled/.test(String(args?.op))
		)
	).toHaveLength(0);
});
test('workspace grants are not offered as session grants without a session', async () => {
	const user = setup();
	await user.click(
		await screen.findByRole('button', { name: '授权范围 review' })
	);
	expect(screen.queryByText('当前会话')).toBeNull();
	expect(screen.queryByText('单次调用')).toBeNull();
	await user.click(screen.getByText('当前窗口'));
	mockCommand(
		'agent_session',
		() => ({ plugins: [{ ...plugin, enabled: true, scope: 'client' }] }),
		'set_plugin_enabled'
	);
	await user.click(screen.getByRole('switch', { name: '启用 review' }));
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'set_plugin_enabled',
		payload: expect.objectContaining({
			scope: 'client',
			revision: 'v1',
			epoch: 7,
			grantTarget: 'target',
		}),
	});
});

test('folder import only reads supported paths and catalog IDs are unique', async () => {
	const { readPackage, parseCatalog } = await import('../catalog');
	const file = (path: string, text: string) =>
		({
			webkitRelativePath: 'root/' + path,
			size: text.length,
			text: vi.fn(async () => text),
		}) as unknown as File;
	const ignored = file('.env', 'private');
	const result = await readPackage([
		file('manifest.json', '{"id":"reader","name":"Reader"}'),
		file('skills/check/SKILL.md', 'Check'),
		file('agents/reader.md', 'Read'),
		ignored,
	]);
	expect(result.files).toEqual({
		'skills/check/SKILL.md': 'Check',
		'agents/reader.md': 'Read',
	});
	expect(ignored.text).not.toHaveBeenCalled();
	expect(() => parseCatalog([result, result])).toThrow(/重复/);
});

test('updates the existing repository copy and previews its retained settings', async () => {
	const user = setup([
		{
			...plugin,
			id: 'change-review',
			dir: '/repo/.husk/plugins/change-review',
			repoLocal: true,
			pluginSettings: { language: 'English', obsolete: 'unused' },
		},
	]);
	const install = vi.fn(() => ({ success: true }));
	mockCommand('agent_session', install, 'plugin_install');
	await screen.findByText('Review');
	await user.click(screen.getByRole('button', { name: '发现插件' }));
	await user.click(screen.getByText('检查更新'));
	expect(screen.getByRole('dialog')).toHaveTextContent('English');
	expect(screen.getByRole('dialog')).not.toHaveTextContent('unused');
	await user.click(screen.getByText('确认更新'));
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'plugin_install',
		payload: expect.objectContaining({
			repoLocal: true,
			source: '/repo/.husk/plugins/change-review',
			revision: 'v1',
			epoch: 7,
			manifest: expect.objectContaining({ settings: { language: 'English' } }),
		}),
	});
});

test('loads an explicit remote catalog without installing', async () => {
	const user = setup([]);
	mockCommand(
		'agent_session',
		() => [{ id: 'remote', name: 'Remote' }],
		'plugin_catalog'
	);
	await user.click(await screen.findByRole('button', { name: '发现插件' }));
	await user.click(await screen.findByText('导入插件'));
	await user.click(await screen.findByText('打开远程目录'));
	await user.type(
		await screen.findByLabelText('目录地址'),
		'https://example.org/list.json'
	);
	await user.click(screen.getByText('读取目录'));
	await screen.findByText('Remote');
	await user.click(screen.getByRole('button', { name: '安装' }));
	expect(screen.getByRole('dialog')).toHaveTextContent(
		'https://example.org/list.json'
	);
	expect(
		tauri.invoke.mock.calls.some(([, args]) => args?.op === 'plugin_install')
	).toBe(false);
});

test('settings edits are bound to the reviewed revision', async () => {
	const user = setup([{ ...plugin, pluginSettings: { language: 'English' } }]);
	mockCommand('agent_session', () => ({ success: true }), 'plugin_settings');
	await user.click(await screen.findByText('配置'));
	const input = screen.getByLabelText('language');
	await user.clear(input);
	await user.type(input, 'Chinese');
	await user.click(screen.getByText('保存'));
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'plugin_settings',
		payload: expect.objectContaining({
			settings: { language: 'Chinese' },
			source: plugin.dir,
			revision: 'v1',
			epoch: 7,
			grantTarget: 'target',
		}),
	});
});

test('discover cards open the marketplace detail view with capabilities and no raw JSON', async () => {
	const user = setup([]);
	await user.click(await screen.findByRole('button', { name: '发现插件' }));
	await user.click(screen.getByRole('button', { name: '查看 变更审查 详情' }));

	expect(
		screen.getByRole('heading', { level: 1, name: '插件详情' })
	).toBeInTheDocument();
	expect(screen.getByText('快捷命令')).toBeInTheDocument();
	expect(screen.getByText('内嵌技能')).toBeInTheDocument();
	expect(screen.getByText('内嵌子代理')).toBeInTheDocument();
	expect(screen.getByText('$regression')).toBeInTheDocument();
	expect(screen.getByText('reader')).toBeInTheDocument();
	expect(screen.queryByRole('button', { name: '查看清单 JSON' })).toBeNull();
	expect(screen.queryByText(/"schemaVersion": 2/)).toBeNull();

	await user.click(screen.getByRole('button', { name: '返回发现插件' }));
	expect(
		screen.getByRole('heading', { level: 1, name: '发现插件' })
	).toBeInTheDocument();
});

test('detail view shows optional HTTPS preview image, overview and author', async () => {
	const user = setup([]);
	mockCommand(
		'agent_session',
		() => [
			{
				id: 'visual-plugin',
				name: 'Visual Plugin',
				description: 'Short description',
				overview: 'Detailed overview paragraph',
				author: 'Husk Team',
				image: 'https://example.org/preview.png',
			},
		],
		'plugin_catalog'
	);
	await user.click(await screen.findByRole('button', { name: '发现插件' }));
	await user.click(screen.getByText('导入插件'));
	await user.click(await screen.findByText('打开远程目录'));
	await user.type(
		await screen.findByLabelText('目录地址'),
		'https://example.org/catalog.json'
	);
	await user.click(screen.getByText('读取目录'));
	await user.click(
		await screen.findByRole('button', { name: '查看 Visual Plugin 详情' })
	);

	expect(screen.getByAltText('Visual Plugin 预览图')).toHaveAttribute(
		'src',
		'https://example.org/preview.png'
	);
	expect(screen.getByText('Detailed overview paragraph')).toBeInTheDocument();
	expect(screen.getByText('Husk Team')).toBeInTheDocument();
});

test('pressing Escape from scrolled detail view remounts discover pane at top without closing page', async () => {
	const onClose = vi.fn();
	mockCommand(
		'agent_session',
		() => ({ plugins: [], workspaceAvailable: true, grantTarget: 'target' }),
		'plugin_list'
	);
	renderWithProviders(<PluginsPage onClose={onClose} />);
	const user = userEvent.setup();

	await user.click(await screen.findByRole('button', { name: '发现插件' }));
	await user.click(screen.getByRole('button', { name: '查看 变更审查 详情' }));
	const detailScroller = document.querySelector(
		'[data-management-content]'
	) as HTMLDivElement;
	detailScroller.scrollTop = 480;

	await user.keyboard('{Escape}');
	const discoverScroller = document.querySelector(
		'[data-management-content]'
	) as HTMLDivElement;

	expect(onClose).not.toHaveBeenCalled();
	expect(discoverScroller).not.toBe(detailScroller);
	expect(discoverScroller.scrollTop).toBe(0);
	expect(
		screen.getByRole('heading', { level: 1, name: '发现插件' })
	).toBeInTheDocument();
	expect(screen.getByText('变更审查')).toBeInTheDocument();
});
