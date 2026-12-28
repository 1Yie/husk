import { useCallback, useEffect, useRef, useState } from 'react';
import {
	codeModeState,
	resolveCodeMode,
	setExecutionStrategy,
	type ExecutionStrategy,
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
		let disposed = false;
		const before = useAgentStore.getState().views.get(key)?.codeMode;
		void codeModeState(root, sessionId)
			.then((result) => {
				if (disposed) return;
				const store = useAgentStore.getState();
				// A live event delivered during the read owns the newer snapshot.
				if (store.views.get(key)?.codeMode === before)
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
	}, [root, sessionId, key, running]);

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
				useAgentStore.getState().setCodeMode(root, sessionId, result);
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
		[root, sessionId, key]
	);

	const switchStrategy = useCallback(
		async (strategy: ExecutionStrategy) => {
			if (!root || sessionId === undefined) return;
			await run(() => setExecutionStrategy(root, sessionId, strategy));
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
	return { state, busy, error, switchStrategy, resolve };
}
