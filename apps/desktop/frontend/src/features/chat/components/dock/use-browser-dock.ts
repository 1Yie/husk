import { useEffect, useRef, useSyncExternalStore } from 'react';
import {
	control,
	onBrowserEvent,
	sameWorkspaceRoot,
	type Pages,
} from '@/lib/agent-ipc/browser';
import { useDockStore, type DockTab } from './state';

const activeSessions = new Set<string>();
const listeners = new Set<() => void>();
let snapshotVersion = 0;

function notify() {
	snapshotVersion += 1;
	for (const fn of listeners) fn();
}

export const sessions = {
	add(key: string) {
		if (activeSessions.has(key)) return;
		activeSessions.add(key);
		notify();
	},
	delete(key: string) {
		if (!activeSessions.delete(key)) return;
		notify();
	},
	clear() {
		if (!activeSessions.size) return;
		activeSessions.clear();
		notify();
	},
	has(key: string) {
		return activeSessions.has(key);
	},
};

function subscribe(listener: () => void) {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}

export function useBrowserDock(
	root: string,
	id: number,
	open: boolean,
	tab: DockTab,
	workspaceCovered = false
) {
	useSyncExternalStore(
		subscribe,
		() => snapshotVersion,
		() => 0
	);
	const coveredRef = useRef(workspaceCovered);
	coveredRef.current = workspaceCovered;
	const pendingIntentRef = useRef<number | undefined>(undefined);

	useEffect(() => {
		if (!workspaceCovered && pendingIntentRef.current !== undefined && root && id) {
			const request = pendingIntentRef.current;
			pendingIntentRef.current = undefined;
			void control({ root, id }, 'pageAccept', { request }).catch(() => {});
		}
	}, [workspaceCovered, root, id]);

	useEffect(() => {
		pendingIntentRef.current = undefined;
		if (!root || !id || !('__TAURI_INTERNALS__' in window)) return;
		let alive = true;
		let version = 0;
		const key = JSON.stringify([root, id]);

		// Sync non-mutating backend tab state on session mount so returning to a
		// session with live browser tabs restores the dock's「浏览器」tab immediately.
		void control<Pages | null>({ root, id }, 'pagePeek')
			.then((state) => {
				if (!alive || !state?.tabs) return;
				if (state.version < version) return;
				version = state.version;
				if (state.tabs.some((t) => !!t.url)) sessions.add(key);
				else sessions.delete(key);
			})
			.catch(() => {});

		const dispose = onBrowserEvent((e) => {
			if (e.settings && !e.enabled) sessions.clear();
			if (!sameWorkspaceRoot(e.root, root) || e.id !== id) return;
			if (e.status === 'closed') version = 0;
			if (e.pages) {
				if (e.pages.version < version) return;
				version = e.pages.version;
			}
			if (
				e.status === 'closed' ||
				(e.pages && !e.pages.tabs.some((t) => !!t.url))
			) {
				sessions.delete(key);
			} else if (e.pages?.tabs.some((t) => !!t.url)) {
				sessions.add(key);
			}
			if (e.status === 'pageIntent') {
				if (coveredRef.current) {
					pendingIntentRef.current = e.request;
					return;
				}
				void control({ root, id }, 'pageAccept', { request: e.request }).catch(
					() => {}
				);
				return;
			}
			if (!e.open) return;
			const dock = useDockStore.getState();
			dock.setTab('browser');
			dock.setOpen(true);
		});
		return () => {
			alive = false;
			pendingIntentRef.current = undefined;
			dispose();
		};
	}, [root, id]);

	useEffect(() => {
		if (!root || !id) return;
		const key = 'husk.browser.' + JSON.stringify([root, id]);
		if (open && tab === 'browser') sessionStorage.setItem(key, 'open');
		else sessionStorage.removeItem(key);
	}, [root, id, open, tab]);

	return tab === 'browser' || sessions.has(JSON.stringify([root, id]));
}
