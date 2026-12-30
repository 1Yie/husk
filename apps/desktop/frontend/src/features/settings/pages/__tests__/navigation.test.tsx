import { act, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useLayoutEffect } from 'react';
import { expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { openSettings } from '@/lib/settings-bus';
import { SettingsPage } from '..';

await vi.hoisted(async () => {
	const { installDomMocks } = await import('@/test/dom');
	installDomMocks();
});
const { agentPane } = vi.hoisted(() => ({
	agentPane: vi.fn(({ tab }: { tab: string }) =>
		tab === 'control' ? (
			<>
				<section id="control-browser" />
				<section id="control-computer" />
			</>
		) : null
	),
}));
vi.mock('@/features/settings/pages/agent', () => ({
	AgentSettings: agentPane,
}));

test('device links target their section of a single control page', async () => {
	const user = userEvent.setup();
	const { container } = renderWithProviders(
		<SettingsPage initialTab="browser" onClose={() => {}} />
	);
	const nav = screen.getByRole('button', { name: '操控' });
	const scrolled = vi.mocked(Element.prototype.scrollIntoView).mock.contexts;
	expect(nav).toHaveAttribute('aria-current', 'page');
	expect(screen.queryByRole('button', { name: /浏览器|电脑控制/ })).toBeNull();
	expect(screen.getByRole('heading', { level: 1, name: '操控' })).toBeVisible();
	expect(scrolled.at(-1)).toBe(container.querySelector('#control-browser'));
	act(() => openSettings('computer'));
	expect(scrolled.at(-1)).toBe(container.querySelector('#control-computer'));
	expect(nav).toHaveAttribute('aria-current', 'page');
	act(() => openSettings('control'));
	expect(agentPane.mock.calls.at(-1)?.[0]).toMatchObject({ tab: 'control' });
	expect(Element.prototype.scrollTo).toHaveBeenLastCalledWith({ top: 0 });
	await user.click(screen.getByRole('button', { name: '技能' }));
	await user.click(nav);
	expect(nav).toHaveAttribute('aria-current', 'page');
	expect(agentPane.mock.calls.at(-1)?.[0]).toMatchObject({ tab: 'control' });
});

test('the next menu request is handled as soon as the settings pane mounts', () => {
	function NextCommand() {
		useLayoutEffect(() => openSettings('shortcuts'), []);
		return null;
	}
	renderWithProviders(
		<>
			<SettingsPage initialTab="mcp" onClose={() => {}} />
			<NextCommand />
		</>
	);
	expect(
		screen.getByRole('heading', { level: 1, name: '快捷键' })
	).toBeVisible();
});

test('a menu request navigates the current settings overlay after the user switches tabs', async () => {
	const user = userEvent.setup();
	const close = vi.fn();
	renderWithProviders(<SettingsPage initialTab="mcp" onClose={close} />);
	for (let i = 0; i < 2; i++) {
		await user.click(screen.getByRole('button', { name: '技能' }));
		act(() => openSettings('shortcuts'));
		expect(
			screen.getByRole('heading', { level: 1, name: '快捷键' })
		).toBeVisible();
	}
	expect(close).not.toHaveBeenCalled();
});

test('the connectors label keeps the MCP route for direct and sidebar navigation', async () => {
	const user = userEvent.setup();
	renderWithProviders(<SettingsPage initialTab="mcp" onClose={() => {}} />);

	expect(
		screen.getByRole('heading', { level: 1, name: '连接器' })
	).toBeInTheDocument();
	expect(screen.queryByRole('button', { name: '插件' })).toBeNull();
	expect(screen.queryByRole('button', { name: 'MCP' })).not.toBeInTheDocument();
	expect(agentPane.mock.calls.at(-1)?.[0]).toMatchObject({ tab: 'mcp' });

	await user.click(screen.getByRole('button', { name: '技能' }));
	expect(agentPane.mock.calls.at(-1)?.[0]).toMatchObject({ tab: 'skills' });
	await user.click(screen.getByRole('button', { name: '连接器' }));
	expect(
		screen.getByRole('heading', { level: 1, name: '连接器' })
	).toBeInTheDocument();
	expect(agentPane.mock.calls.at(-1)?.[0]).toMatchObject({ tab: 'mcp' });
});
