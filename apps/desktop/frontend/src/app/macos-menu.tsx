import { memo, useEffect, useEffectEvent, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useLayoutStore } from '@/app/layout/layout-store';
import { useDockStore } from '@/features/chat/components/dock/state';
import {
	checkForUpdates,
	HELP_LINKS,
	visit,
} from '@/features/settings/pages/about/actions';
import { useUpdateStore } from '@/features/update/stores/update-store';
import { runCommand } from '@/lib/command-registry';
import { openSettings } from '@/lib/settings-bus';
import { SHORTCUT_ACTIONS } from '@/lib/shortcuts';
import { useShortcutStore, type ShortcutBindings } from '@/lib/shortcuts-store';
import { shortcutAllowed } from '@/lib/use-app-shortcuts';

interface Props {
	ready: boolean;
	settings: boolean;
	workspace: boolean;
	session: boolean;
	office: boolean;
	hasOffice: boolean;
	createProject: () => void;
	showTrace: () => void;
}

// Only install key equivalents that match both the webview's binding
// grammar and AppKit's. Editing, IME and terminal keys stay with the responder.
function keyEquivalents(bindings: ShortcutBindings) {
	const keys: Record<string, string> = {};
	for (const action of SHORTCUT_ACTIONS) {
		const binding = bindings[action];
		if (!/^mod(\+alt)?(\+shift)?\+[a-z0-9,]$/.test(binding)) continue;
		if (!shortcutAllowed(action)) continue;
		keys[action] = binding.replace(/^mod/, 'Cmd').replace(/,$/, 'Comma');
	}
	return keys;
}

function dialogOpen() {
	return !!document.querySelector(
		'[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"]'
	);
}

// This is a subscription only. The OS owns both menus, and state updates
// never carry conversation text, paths or attachment data across the bridge.
export const MacMenuBridge = memo(function MacMenuBridge(props: Props) {
	const sidebarOpen = useLayoutStore((s) => s.sidebarOpen);
	const terminalOpen = useLayoutStore((s) => s.terminalOpen);
	const toolsOpen = useDockStore((s) => s.open);
	const checking = useUpdateStore((s) => s.checking);
	const bindings = useShortcutStore((s) => s.bindings);
	const listening = useRef(false);
	const composing = useRef(false);
	const last = useRef('');

	const publish = useEffectEvent(() => {
		if (!listening.current) return;
		const { settings, workspace, session, office, hasOffice } = props;
		const ready = props.ready && !dialogOpen();
		const snapshot = {
			ready,
			settings,
			workspace,
			session,
			office,
			hasOffice,
			sidebarOpen,
			terminalOpen,
			toolsOpen,
			checking,
			shortcuts:
				ready && !settings && !composing.current
					? keyEquivalents(bindings)
					: {},
		};
		const key = JSON.stringify(snapshot);
		if (last.current === key) return;
		last.current = key;
		void invoke('sync_macos_menu', { snapshot }).catch((error) => {
			if (last.current === key) last.current = '';
			console.warn('macOS menu synchronization failed', error);
		});
	});

	const dispatch = useEffectEvent((action: string) => {
		// AppKit can finish tracking after a dialog or a selection change.
		if (!props.ready || dialogOpen()) return;
		switch (action) {
			case 'settings':
				return openSettings();
			case 'plugins':
			case 'automations':
				return void runCommand(action);
			case 'shortcuts':
				return openSettings('shortcuts');
			case 'update':
				return void checkForUpdates();
			case 'docs':
			case 'feedback':
				return visit(HELP_LINKS[action]);
		}
		if (props.settings) return;
		switch (action) {
			case 'create-project':
				return props.createProject();
			case 'trace':
				if (props.workspace && props.session) props.showTrace();
				return;
			case 'new-session':
			case 'workspace-file':
			case 'tools-sidebar':
				if (props.workspace) runCommand(action);
				return;
			case 'mode-build':
				if (props.office) runCommand(action);
				return;
			case 'mode-office':
				if (props.hasOffice && !props.office) runCommand(action);
				return;
			case 'session-sidebar':
			case 'terminal':
				runCommand(action);
		}
	});

	useEffect(() => {
		let disposed = false;
		const unlisten = listen<string>('husk://menu', ({ payload }) => {
			if (!disposed) dispatch(payload);
		});
		void unlisten
			.then(() => {
				if (disposed) return;
				listening.current = true;
				publish();
			})
			.catch((error) => console.warn('macOS menu listener failed', error));
		const refresh = () => publish();
		const composition = (event: Event) => {
			composing.current = event.type === 'compositionstart';
			publish();
		};
		// Radix portals attach directly to body. Never observe the streaming
		// transcript subtree or send an IPC on every text change.
		const observer = new MutationObserver(refresh);
		observer.observe(document.body, { childList: true });
		document.addEventListener('focusin', refresh);
		document.addEventListener('focusout', refresh);
		document.addEventListener('compositionstart', composition);
		document.addEventListener('compositionend', composition);
		return () => {
			disposed = true;
			listening.current = false;
			observer.disconnect();
			document.removeEventListener('focusin', refresh);
			document.removeEventListener('focusout', refresh);
			document.removeEventListener('compositionstart', composition);
			document.removeEventListener('compositionend', composition);
			void unlisten.then(
				(stop) => stop(),
				() => {}
			);
		};
	}, []);
	useEffect(() => {
		publish();
	});
	return null;
});
