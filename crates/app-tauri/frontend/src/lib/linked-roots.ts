import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import { toast } from '@/lib/toast';
import * as agent from '@/lib/agent-ipc/index';
import type { LinkAccess, LinkedRoot } from '@/lib/agent-ipc/index';

const changed = 'husk:linked-roots-changed';
const empty: LinkedRoot[] = [];

export function useLinkedRoots(root: string) {
	const [entries, setEntries] = useState<LinkedRoot[] | null>(null);
	const [failed, setFailed] = useState(false);
	const [busy, setBusy] = useState(false);
	const pending = useRef(false);
	const revision = useRef(0);
	const ready = !!root;

	const reload = useCallback(async () => {
		if (!ready || pending.current) return;
		const request = ++revision.current;
		try {
			const rows = await agent.listLinkedRoots(root);
			if (request !== revision.current) return;
			setEntries(rows);
			setFailed(false);
		} catch {
			if (request === revision.current) setFailed(true);
		}
	}, [root, ready]);

	useLayoutEffect(() => {
		pending.current = false;
		setBusy(false);
		setEntries(null);
		setFailed(false);
		void reload();
		const changedRoot = (e: Event) => {
			if ((e as CustomEvent).detail === root && !pending.current) void reload();
		};
		window.addEventListener(changed, changedRoot);
		return () => {
			window.removeEventListener(changed, changedRoot);
			revision.current++;
		};
	}, [reload]);

	// Keep the confirmed rows on screen until the host acknowledges a change.
	const run = async (
		call: (root: string, request: number) => Promise<LinkedRoot[] | null>
	) => {
		if (!ready || pending.current) return;
		const request = ++revision.current;
		pending.current = true;
		setBusy(true);
		let refresh = false;
		try {
			const rows = await call(root, request);
			if (request !== revision.current) return;
			if (rows) {
				setEntries(rows);
				setFailed(false);
				window.dispatchEvent(new CustomEvent(changed, { detail: root }));
			} else {
				refresh = true;
			}
		} catch (error) {
			if (request !== revision.current) return;
			toast.error(typeof error === 'string' && error ? error : '关联失败');
			refresh = true;
		} finally {
			if (request === revision.current) {
				pending.current = false;
				setBusy(false);
				if (refresh) void reload();
			}
		}
	};

	return {
		all: entries ?? empty,
		loading: !entries && !failed,
		failed,
		ready,
		busy,
		reload,
		pickAndAdd: (access: LinkAccess) =>
			run(async (root, request) => {
				const picked = await agent.pickLinkDir();
				if (!picked || request !== revision.current) return null;
				return agent.linkRoot(root, picked, access);
			}),
		remove: (path: string) => run((root) => agent.unlinkRoot(root, path)),
		setAccess: (path: string, access: LinkAccess) =>
			run((root) => agent.setLinkAccess(root, path, access)),
	};
}
