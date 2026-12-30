import { beforeEach, expect, test, vi } from 'vitest';
import { mockCommand, tauri } from '@/test/tauri';
import type { CoreConnection } from '@/lib/agent-ipc/events';

beforeEach(() => {
	vi.resetModules();
	vi.doMock('@tauri-apps/api/core', () => ({ invoke: tauri.invoke }));
	vi.stubGlobal('__TAURI_INTERNALS__', {});
	const watch = vi.spyOn(window, 'addEventListener');
	return () => {
		for (const [event, handler] of watch.mock.calls) {
			if (event === 'husk:core-connection')
				window.removeEventListener(event, handler);
		}
		watch.mockRestore();
		vi.doUnmock('@tauri-apps/api/core');
	};
});

function connection(detail: CoreConnection) {
	window.dispatchEvent(new CustomEvent('husk:core-connection', { detail }));
}

type Payload =
	| { action: 'load' }
	| {
			action: 'set';
			key: string;
			value: string | null;
			base?: { value: string | null };
	  };

function core(handler: (payload: Payload) => unknown) {
	mockCommand(
		'agent_session',
		(args) => handler(args?.payload as Payload),
		'desktop_preferences'
	);
}

test('only known preferences migrate, and a restored SSH list cannot start a connection', async () => {
	const { loadDesktopPreferences, preferences } =
		await import('@/lib/desktop-preferences');
	const key = 'husk.layout.v1';
	const ssh = 'husk.ssh-projects.v1';
	const project = { name: 'work', address: 'dev@example.test' };
	const projects = JSON.stringify({
		state: { projects: [project], pending: project },
		version: 0,
	});
	localStorage.setItem(ssh, projects);
	localStorage.setItem(key, 'old');
	localStorage.setItem('other', 'ignored');
	const edits: unknown[] = [];
	mockCommand(
		'agent_session',
		(args) => {
			edits.push(args?.payload);
			return { [key]: 'new', [ssh]: projects };
		},
		'desktop_preferences'
	);
	await loadDesktopPreferences();
	expect(edits).toEqual([
		{ action: 'load', legacy: { [key]: 'old', [ssh]: projects } },
	]);
	expect(preferences.getItem(key)).toBe('new');
	const { useSshProjects } =
		await import('@/features/terminal/stores/ssh-projects');
	expect(useSshProjects.getState().projects).toEqual([project]);
	expect(useSshProjects.getState().pending).toBeUndefined();
	preferences.setItem(key, 'edited');
	preferences.removeItem(key);
	await vi.waitFor(() => expect(edits).toHaveLength(3));
	expect(edits.slice(1)).toEqual([
		{ action: 'set', key, value: 'edited' },
		{ action: 'set', key, value: null },
	]);
	expect(preferences.getItem(key)).toBeNull();
	expect(localStorage.getItem(key)).toBe('old');
});

test('a missed cold load replays just offline edits and removals over the latest desktop settings', async () => {
	vi.useFakeTimers();
	const { loadDesktopPreferences, preferences } =
		await import('@/lib/desktop-preferences');
	const layout = 'husk.layout.v1';
	const terminal = 'husk.terminal.v1';
	const shortcuts = 'husk.shortcuts.v1';
	const dock = 'husk.dock.v1';
	const removed = 'husk.update.ignored';
	const seen = 'husk.whats_new.last_seen_version';
	const ssh = 'husk.ssh-projects.v1';
	const host = { address: 'dev@example.test', name: 'work' };
	const saved: Record<string, string> = {
		[layout]: JSON.stringify({
			activityJobs: false,
			activityPlacement: 'composer',
		}),
		[terminal]: JSON.stringify({
			scheme: 'dracula',
			fontSize: 19,
			panelHeight: 400,
		}),
		[shortcuts]: JSON.stringify({ terminal: 'mod+f', settings: 'mod+p' }),
		[dock]: JSON.stringify({ tab: 'artifacts', width: 505 }),
		[ssh]: JSON.stringify({
			state: { projects: [host], pending: host },
			version: 0,
		}),
		[removed]: '0.5.0',
		[seen]: '0.5.3',
	};
	const changed: string[] = [];
	let online = false;
	core((p) => {
		if (!online) throw new Error('Core unavailable');
		if (p.action === 'load') return { ...saved };
		changed.push(p.key);
		if (p.value === null) delete saved[p.key];
		else saved[p.key] = p.value;
	});
	await loadDesktopPreferences();
	const { useLayoutStore } = await import('@/app/layout/layout-store');
	const { useTerminalPrefs } =
		await import('@/features/terminal/stores/preferences');
	const { useShortcutStore } = await import('@/lib/shortcuts-store');
	const { useDockStore } =
		await import('@/features/chat/components/dock/state');
	const { useSshProjects } =
		await import('@/features/terminal/stores/ssh-projects');
	useLayoutStore.getState().setSidebarOpen(false);
	useTerminalPrefs.getState().update({ fontSize: 15 });
	useTerminalPrefs.getState().update({ fontSize: 16 });
	useShortcutStore.getState().clearBinding('terminal');
	useDockStore.getState().openWeb('/project', 12, 'https://example.org');
	preferences.setItem(removed, 'intermediate');
	preferences.removeItem(removed);
	expect(preferences.getItem(removed)).toBeNull();
	online = true;
	connection('reconnected');
	await vi.advanceTimersByTimeAsync(0);
	expect(changed.sort()).toEqual([layout, terminal, shortcuts, removed].sort());
	expect(saved[removed]).toBeUndefined();
	expect(preferences.getItem(seen)).toBe('0.5.3');
	expect(JSON.parse(saved[layout])).toEqual({
		sidebarOpen: false,
		activityJobs: false,
		activityPlacement: 'composer',
	});
	expect(useLayoutStore.getState()).toMatchObject({
		sidebarOpen: false,
		activityJobs: false,
		activityPlacement: 'composer',
		terminalOpen: false,
	});
	expect(JSON.parse(saved[terminal])).toEqual({
		scheme: 'dracula',
		fontSize: 16,
		panelHeight: 400,
	});
	expect(useTerminalPrefs.getState()).toMatchObject({
		scheme: 'dracula',
		fontSize: 16,
		panelHeight: 400,
	});
	expect(useShortcutStore.getState().bindings).toMatchObject({
		terminal: '',
		settings: 'mod+p',
	});
	expect(useDockStore.getState()).toMatchObject({
		tab: 'browser',
		width: 505,
		open: true,
		webRequest: { root: '/project', id: 12 },
	});
	expect(useSshProjects.getState().projects).toEqual([host]);
	expect(useSshProjects.getState().pending).toBeUndefined();
	useDockStore.getState().setWidth(510);
	await vi.advanceTimersByTimeAsync(0);
	expect(JSON.parse(saved[dock])).toEqual({ tab: 'artifacts', width: 510 });
	expect(vi.getTimerCount()).toBe(0);
});

test('an SSH address removed while offline stays removed without discarding another window’s list', async () => {
	vi.useFakeTimers();
	const { loadDesktopPreferences } = await import('@/lib/desktop-preferences');
	const ssh = 'husk.ssh-projects.v1';
	const a = { name: 'old', address: 'a.test' };
	const b = { name: 'other', address: 'b.test' };
	const c = { name: 'new', address: 'c.test' };
	let row = JSON.stringify({ state: { projects: [a] }, version: 0 });
	core((p) => {
		if (p.action === 'load') return { [ssh]: row };
		row = p.value!;
	});
	await loadDesktopPreferences();
	const { useSshProjects } =
		await import('@/features/terminal/stores/ssh-projects');
	connection('disconnected');
	useSshProjects.getState().remove(a.address);
	useSshProjects.getState().open(c);
	const active = useSshProjects.getState().pending;
	row = JSON.stringify({ state: { projects: [a, b], pending: b }, version: 0 });
	connection('resumed');
	await vi.advanceTimersByTimeAsync(0);
	expect(useSshProjects.getState().projects).toEqual([c, b]);
	expect(useSshProjects.getState().pending).toBe(active);
	expect(JSON.parse(row)).toEqual({ state: { projects: [c, b] }, version: 0 });
});

test('a failed write is retried after reloading and a late previous binding cannot replace local edits', async () => {
	vi.useFakeTimers();
	const { loadDesktopPreferences, preferences } =
		await import('@/lib/desktop-preferences');
	const key = 'husk.update.ignored';
	let loads = 0;
	let attempts = 0;
	let settle!: () => void;
	const delayed = new Promise<void>((resolve) => {
		settle = resolve;
	});
	const edits: (string | null)[] = [];
	core((p) => {
		if (p.action === 'load') {
			loads++;
			if (loads === 2) return delayed.then(() => ({ [key]: 'stale' }));
			return { [key]: 'saved' };
		}
		if (++attempts === 1) throw new Error('Window disconnected');
		edits.push(p.value);
	});
	await loadDesktopPreferences();
	await preferences.setItem(key, 'pending');
	await vi.advanceTimersByTimeAsync(250);
	expect(loads).toBe(2);
	preferences.setItem(key, 'newer');
	connection('disconnected');
	connection('resync');
	await vi.advanceTimersByTimeAsync(0);
	settle();
	await vi.advanceTimersByTimeAsync(0);
	expect(edits).toEqual(['newer']);
	expect(preferences.getItem(key)).toBe('newer');
});

test('cold retries stop after a bounded backoff and can still recover on reconnect', async () => {
	vi.useFakeTimers();
	const { loadDesktopPreferences, preferences } =
		await import('@/lib/desktop-preferences');
	let calls = 0;
	core(() => {
		calls++;
		throw new Error('offline');
	});
	await loadDesktopPreferences();
	await vi.advanceTimersByTimeAsync(60_000);
	expect(calls).toBeGreaterThan(1);
	expect(calls).toBeLessThan(10);
	expect(vi.getTimerCount()).toBe(0);
	const key = 'husk.update.ignored';
	core(() => ({ [key]: 'recovered' }));
	connection('reconnected');
	await vi.advanceTimersByTimeAsync(0);
	expect(preferences.getItem(key)).toBe('recovered');
});

test('cold recovery picks up edits made while loading and while saving the recovered row', async () => {
	vi.useFakeTimers();
	const { loadDesktopPreferences, preferences } =
		await import('@/lib/desktop-preferences');
	const key = 'husk.layout.v1';
	let loads = 0;
	let finishLoad!: (saved: Record<string, string>) => void;
	let finishWrite!: () => void;
	const edits: (string | null)[] = [];
	core((p) => {
		if (p.action === 'load') {
			if (++loads === 1) return null;
			return new Promise<Record<string, string>>((resolve) => {
				finishLoad = resolve;
			});
		}
		edits.push(p.value);
		if (edits.length === 1)
			return new Promise<void>((resolve) => {
				finishWrite = resolve;
			});
	});
	await loadDesktopPreferences();
	const { useLayoutStore } = await import('@/app/layout/layout-store');
	await vi.advanceTimersByTimeAsync(250);
	useLayoutStore.getState().setSidebarOpen(false);
	finishLoad({ [key]: JSON.stringify({ activityJobs: false }) });
	await vi.advanceTimersByTimeAsync(0);
	useLayoutStore.getState().setSidebarOpen(true);
	finishWrite();
	await vi.advanceTimersByTimeAsync(0);
	expect(edits.map((value) => JSON.parse(value!))).toEqual([
		{ sidebarOpen: false, activityJobs: false },
		{ sidebarOpen: true, activityJobs: false },
	]);
	expect(preferences.getItem(key)).toBe(edits[1]);
	expect(useLayoutStore.getState()).toMatchObject({
		sidebarOpen: true,
		activityJobs: false,
	});
	expect(vi.getTimerCount()).toBe(0);
});

test('online edits rebase on other windows and resume after selection removal', async () => {
	vi.useFakeTimers();
	const { loadDesktopPreferences, preferences } =
		await import('@/lib/desktop-preferences');
	const key = 'husk.shortcuts.v1';
	let saved: string | null = null;
	core((p) => {
		if (p.action === 'load') return saved ? { [key]: saved } : {};
		if (p.base && p.base.value !== saved) return { conflict: saved };
		saved = p.value;
	});
	await loadDesktopPreferences();
	saved = JSON.stringify({ terminal: 'mod+k' });
	await preferences.setFields(key, { settings: 'mod+i' }, ['settings']);
	expect(JSON.parse(saved)).toEqual({ terminal: 'mod+k', settings: 'mod+i' });
	expect(preferences.getItem(key)).toBe(saved);
	connection('disconnected');
	preferences.setFields(key, { settings: 'mod+b' }, ['settings']);
	connection('selection_removed');
	await vi.advanceTimersByTimeAsync(0);
	expect(JSON.parse(saved)).toEqual({ terminal: 'mod+k', settings: 'mod+b' });
});

test('an online SSH edit preserves a concurrent removal and another new address', async () => {
	vi.useFakeTimers();
	const { loadDesktopPreferences } = await import('@/lib/desktop-preferences');
	const key = 'husk.ssh-projects.v1';
	const removed = { name: 'removed', address: 'removed.test' };
	const remote = { name: 'remote', address: 'remote.test' };
	const local = { name: 'local', address: 'local.test' };
	const serialize = (projects: (typeof local)[]) =>
		JSON.stringify({ state: { projects }, version: 0 });
	let saved = serialize([removed]);
	core((p) => {
		if (p.action === 'load') return { [key]: saved };
		if (p.key !== key) return;
		if (p.base && p.base.value !== saved) return { conflict: saved };
		saved = p.value!;
	});
	await loadDesktopPreferences();
	const { useSshProjects } =
		await import('@/features/terminal/stores/ssh-projects');
	saved = serialize([remote]);
	useSshProjects.getState().open(local);
	await vi.advanceTimersByTimeAsync(0);
	expect(saved).toBe(serialize([local, remote]));
	expect(useSshProjects.getState().projects).toEqual([local, remote]);
	expect(useSshProjects.getState().pending).toEqual(local);
});

test('recent files survive a desktop reload, deduplicate and stay scoped to the workspace', async () => {
	const saved: Record<string, string | null> = {};
	core((payload) => {
		if (payload.action === 'load') return saved;
		saved[payload.key] = payload.value;
		return null;
	});
	await (await import('@/lib/desktop-preferences')).loadDesktopPreferences();
	const { rememberFile } =
		await import('@/features/workspace-files/lib/recent-files');
	rememberFile('/alpha', 'a.ts');
	rememberFile('/beta', 'b.ts');
	rememberFile('/alpha', 'c.ts');
	rememberFile('/alpha', 'a.ts');
	await vi.waitFor(() =>
		expect(JSON.parse(saved['husk.recent-files.v1'] ?? '[]')).toEqual([
			{ root: '/alpha', path: 'a.ts' },
			{ root: '/alpha', path: 'c.ts' },
			{ root: '/beta', path: 'b.ts' },
		])
	);
	vi.resetModules();
	await (await import('@/lib/desktop-preferences')).loadDesktopPreferences();
	const { recentFiles } =
		await import('@/features/workspace-files/lib/recent-files');
	expect(recentFiles('/alpha')).toEqual(['a.ts', 'c.ts']);
	expect(recentFiles('/beta')).toEqual(['b.ts']);
});
