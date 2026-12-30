import { useCallback, useEffect, useRef, useState } from 'react';
import {
	codeModeState,
	resolveCodeMode,
	setScriptToolEnabled,
	type PublicationDecision,
	type PublicationIdentity,
} from '@/lib/agent-ipc/code-mode';
import { useAgentStore } from '@/stores/agent-store';

export function useCodeMode(
	root: string | undefined,
	sessionId?: number,
	running = false
) {
	const key =
		root && sessionId !== undefined ? `${root}:${sessionId}` : undefined;
	const state = useAgentStore((s) =>
		key ? s.views.get(key)?.codeMode : undefined
	);
	// Reconnecting can replace the owning actor without changing root or session ID.
	const instance = useAgentStore((s) =>
		key ? s.views.get(key)?.instance : undefined
	);
	const [error, setError] = useState<string>();
	const [busy, setBusy] = useState(false);
	const active = useRef(key);
	active.current = key;
	const pending = useRef<symbol>(undefined);
	const generation = useRef(0);

	useEffect(() => {
		generation.current += 1;
		setError(undefined);
		setBusy(false);
		pending.current = undefined;
		// The host only accepts status reads when idle. Refresh after a running session settles.
		if (running || !root || sessionId === undefined || !key) return;
		const view = useAgentStore.getState().views.get(key);
		// A disconnected window retains its transcript without a live actor.
		if (view?.provisional && instance == null && !view.codeMode) return;
		let disposed = false;
		const before = view?.codeMode;
		void codeModeState(root, sessionId)
			.then((result) => {
				if (disposed) return;
				const store = useAgentStore.getState();
				// A live event delivered during the read owns the newer snapshot.
				const current = store.views.get(key);
				if (current?.instance === instance && current?.codeMode === before)
					store.setCodeMode(root, sessionId, result);
			})
			.catch((e) => {
				if (!disposed) setError(String(e));
			});
		return () => {
			disposed = true;
			generation.current += 1;
			pending.current = undefined;
		};
	}, [root, sessionId, key, running, instance]);

	const run = useCallback(
		async (operation: () => ReturnType<typeof codeModeState>) => {
			if (!root || sessionId === undefined || !key || pending.current) return;
			const forKey = key;
			const forGeneration = generation.current;
			const token = Symbol();
			pending.current = token;
			setBusy(true);
			setError(undefined);
			try {
				const result = await operation();
				const store = useAgentStore.getState();
				if (
					generation.current === forGeneration &&
					store.views.get(key)?.instance === instance
				)
					store.setCodeMode(root, sessionId, result);
			} catch (e) {
				if (active.current === forKey && generation.current === forGeneration)
					setError(String(e));
			} finally {
				if (pending.current === token) {
					pending.current = undefined;
					if (active.current === forKey) setBusy(false);
				}
			}
		},
		[root, sessionId, key, instance]
	);

	const toggleScriptTool = useCallback(
		async (enabled: boolean) => {
			if (!root || sessionId === undefined) return;
			await run(() => setScriptToolEnabled(root, sessionId, enabled));
		},
		[run, root, sessionId]
	);
	const resolve = useCallback(
		async (identity: PublicationIdentity, decision: PublicationDecision) => {
			if (!root || sessionId === undefined || !key) return;
			await run(() => {
				const current = useAgentStore.getState().views.get(key)?.codeMode;
				if (
					identity.root !== root ||
					identity.sessionId !== sessionId ||
					current?.view_id !== identity.viewId ||
					current.revision !== identity.revision
				)
					return Promise.reject(
						new Error('当前私有改动已变化，请根据最新状态重新操作。')
					);
				return resolveCodeMode(identity, decision);
			});
		},
		[run, root, sessionId, key]
	);
	return { state, busy, error, toggleScriptTool, resolve };
}
