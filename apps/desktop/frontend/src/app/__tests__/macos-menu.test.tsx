import { act, fireEvent, render, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { useLayoutStore } from '@/app/layout/layout-store';
import { useDockStore } from '@/features/chat/components/dock/state';
import { useUpdateStore } from '@/features/update/stores/update-store';
import { registerCommand } from '@/lib/command-registry';
import { onOpenSettings } from '@/lib/settings-bus';
import { defaultBindings } from '@/lib/shortcuts';
import { useShortcutStore } from '@/lib/shortcuts-store';
import { registerShellCommands } from '@/lib/use-app-shortcuts';
import {
	deferred,
	emitTauriEvent,
	listenerCount,
	mockCommand,
	tauri,
} from '@/test/tauri';
import { MacMenuBridge } from '../macos-menu';

const props = {
	ready: true,
	settings: false,
	workspace: true,
	session: true,
	office: false,
	hasOffice: true,
	createProject: vi.fn(),
	showTrace: vi.fn(),
};
const event = 'husk://menu';
const send = (...actions: string[]) =>
	act(() => {
		for (const action of actions) emitTauriEvent(event, action);
	});
const snapshots: Record<string, unknown>[] = [];
const latest = () => snapshots.at(-1);
const settings = vi.fn();
const commands = vi.fn();
const cleanup: Array<() => void> = [];

beforeEach(() => {
	snapshots.length = 0;
	useShortcutStore.setState({ bindings: defaultBindings() });
	useLayoutStore.setState({ sidebarOpen: true, terminalOpen: false });
	useDockStore.setState({ open: false });
	useUpdateStore.setState(useUpdateStore.getInitialState());
	mockCommand('sync_macos_menu', (args) => {
		snapshots.push(args?.snapshot as Record<string, unknown>);
	});
	cleanup.push(onOpenSettings(settings), registerShellCommands());
	for (const action of [
		'new-session',
		'workspace-file',
		'mode-build',
		'mode-office',
	] as const)
		cleanup.push(registerCommand(action, () => commands(action)));
});
afterEach(() => {
	for (const dispose of cleanup.splice(0)) dispose();
});

async function mount() {
	const view = render(<MacMenuBridge {...props} />);
	await waitFor(() => expect(latest()).toMatchObject({ ready: true }));
	return view;
}

test('native menu runs the registered commands and publishes the updated panel state', async () => {
	await mount();
	send(
		'create-project',
		'trace',
		'new-session',
		'workspace-file',
		'mode-build',
		'mode-office',
		'unknown'
	);
	expect(props.createProject).toHaveBeenCalledTimes(1);
	expect(props.showTrace).toHaveBeenCalledTimes(1);
	expect(commands.mock.calls).toEqual([
		['new-session'],
		['workspace-file'],
		['mode-office'],
	]);
	send('session-sidebar', 'tools-sidebar', 'terminal');
	expect(latest()).toMatchObject({
		sidebarOpen: false,
		terminalOpen: true,
		toolsOpen: true,
	});
	send('terminal');
	expect(latest()).toMatchObject({ terminalOpen: false });
});

test('a command delivered after navigation uses the current project and mode guards', async () => {
	const view = await mount();
	view.rerender(
		<MacMenuBridge
			{...props}
			workspace={false}
			session={false}
			hasOffice={false}
		/>
	);
	send(
		'new-session',
		'trace',
		'workspace-file',
		'tools-sidebar',
		'mode-office',
		'mode-build'
	);
	expect(commands).not.toHaveBeenCalled();
	expect(props.showTrace).not.toHaveBeenCalled();
	expect(useDockStore.getState().open).toBe(false);
	view.rerender(<MacMenuBridge {...props} session={false} office />);
	send('trace', 'mode-office', 'mode-build');
	expect(props.showTrace).not.toHaveBeenCalled();
	expect(commands.mock.calls).toEqual([['mode-build']]);
	view.rerender(<MacMenuBridge {...props} ready={false} />);
	send('create-project', 'new-session', 'settings');
	expect(props.createProject).not.toHaveBeenCalled();
	expect(settings).not.toHaveBeenCalled();
	expect(commands).toHaveBeenCalledTimes(1);
	expect(latest()).toMatchObject({ ready: false, shortcuts: {} });
	expect(listenerCount(event)).toBe(1);
});

test('modal dialogs block pending menu events and settings can navigate without changing the project', async () => {
	const view = await mount();
	const modal = document.createElement('div');
	modal.setAttribute('role', 'alertdialog');
	modal.dataset.state = 'open';
	document.body.append(modal);
	try {
		send('create-project', 'terminal', 'settings');
		expect(props.createProject).not.toHaveBeenCalled();
		expect(settings).not.toHaveBeenCalled();
		expect(useLayoutStore.getState().terminalOpen).toBe(false);
		await waitFor(() => expect(latest()?.ready).toBe(false));
	} finally {
		modal.remove();
	}
	await waitFor(() => expect(latest()?.ready).toBe(true));
	view.rerender(<MacMenuBridge {...props} settings />);
	expect(latest()?.shortcuts).toEqual({});
	send(
		'shortcuts',
		'settings',
		'trace',
		'new-session',
		'terminal',
		'create-project'
	);
	expect(settings.mock.calls).toEqual([['shortcuts'], ['general']]);
	expect(commands).not.toHaveBeenCalled();
	expect(props.showTrace).not.toHaveBeenCalled();
	expect(props.createProject).not.toHaveBeenCalled();
	expect(useLayoutStore.getState().terminalOpen).toBe(false);
});

test('rebinding, clearing, text entry, composition and xterm update the native equivalents', async () => {
	await mount();
	expect(latest()?.shortcuts).toMatchObject({
		'new-session': 'Cmd+n',
		settings: 'Cmd+Comma',
	});
	act(() => {
		const keys = useShortcutStore.getState();
		keys.setBinding('terminal', 'mod+alt+shift+k');
		keys.clearBinding('settings');
		keys.setBinding('tools-sidebar', 'ctrl+j');
	});
	expect(latest()?.shortcuts).toMatchObject({ terminal: 'Cmd+alt+shift+k' });
	expect(latest()?.shortcuts).not.toHaveProperty('settings');
	expect(latest()?.shortcuts).not.toHaveProperty('tools-sidebar');
	const inputs = render(
		<>
			<input />
			<div className="xterm">
				<textarea />
			</div>
		</>
	);
	const text = inputs.container.querySelector('input')!;
	const term = inputs.container.querySelector('textarea')!;
	text.focus();
	expect(latest()?.shortcuts).not.toHaveProperty('new-session');
	expect(latest()?.shortcuts).toHaveProperty('session-sidebar');
	fireEvent.compositionStart(text);
	expect(latest()?.shortcuts).toEqual({});
	fireEvent.compositionEnd(text);
	expect(latest()?.shortcuts).toHaveProperty('session-sidebar');
	term.focus();
	expect(latest()?.shortcuts).toEqual({ terminal: 'Cmd+alt+shift+k' });
	term.blur();
	expect(latest()?.shortcuts).toHaveProperty('new-session');
});

test('manual update uses the shared dialog once and help opens only the known links', async () => {
	const pending = deferred<unknown>();
	const check = vi.fn(() => pending.promise);
	mockCommand('check_update', check);
	mockCommand('agent_session', () => ({ success: true }), 'open_url');
	await mount();
	send('update', 'update', 'docs', 'feedback', 'https://invalid.example');
	expect(check).toHaveBeenCalledTimes(1);
	expect(latest()?.checking).toBe(true);
	await act(async () =>
		pending.resolve({ current: '1', latest: '2', is_newer: true })
	);
	expect(useUpdateStore.getState()).toMatchObject({
		open: true,
		state: { status: 'available' },
	});
	expect(latest()?.checking).toBe(false);
	expect(
		tauri.invoke.mock.calls
			.filter(([cmd]) => cmd !== 'sync_macos_menu')
			.map(([cmd, args]) => [cmd, args?.payload])
	).toEqual([
		['check_update', undefined],
		['agent_session', { url: 'https://husk.ingstar.im/docs' }],
		['agent_session', { url: 'https://github.com/1Yie/husk/issues' }],
	]);
});

test('a late subscription cannot deliver actions or sync an unmounted window', async () => {
	const stop = vi.fn(() => true);
	const pending = deferred<() => boolean>();
	tauri.listen.mockImplementationOnce(() => pending.promise);
	const view = render(<MacMenuBridge {...props} />);
	const handler = tauri.listen.mock.calls[0][1];
	view.unmount();
	handler({ event, id: 1, payload: 'create-project' });
	await act(async () => pending.resolve(stop));
	expect(stop).toHaveBeenCalledTimes(1);
	expect(props.createProject).not.toHaveBeenCalled();
	expect(snapshots).toHaveLength(0);
});

test('plugins opens the independent plugin center without navigating settings', async () => {
	const openPlugins = vi.fn();
	cleanup.push(registerCommand('plugins', openPlugins));
	await mount();
	send('plugins');
	expect(openPlugins).toHaveBeenCalledOnce();
	expect(settings).not.toHaveBeenCalled();
});
