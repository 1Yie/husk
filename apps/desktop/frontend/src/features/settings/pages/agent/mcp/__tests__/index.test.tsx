import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { TooltipProvider } from '@/components/ui/tooltip';
import { McpPane } from '../index';
import type { AgentOverview, PluginItem } from '@/lib/agent-ipc/sessions';
import { mockCommand, modelInfo, tauri } from '@/test/tauri';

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
	name: 'Daily',
	version: '',
	dir: '/work/.husk/plugins/custom',
	entry: { command: 'node', args },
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

test('saving one connector preserves its source and each argument', async () => {
	const user = userEvent.setup();
	mockCommand('agent_session', () => ({ success: true }), 'add_mcp');
	mockCommand('agent_session', () => ({ plugins: [] }), 'reload_mcp');
	render(<McpPane ov={overview([plugin])} onReload={vi.fn()} />, {
		wrapper: TooltipProvider,
	});
	await user.click(screen.getByRole('button', { name: '编辑' }));
	await user.click(await screen.findByRole('button', { name: '保存' }));
	await waitFor(() =>
		expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
			op: 'add_mcp',
			payload: expect.objectContaining({
				id: 'daily',
				source: plugin.dir,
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
		})
	);
	await waitFor(() => expect(reload).toHaveBeenCalled());
});
