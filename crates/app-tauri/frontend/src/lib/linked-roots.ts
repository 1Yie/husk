import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import * as agent from '@/lib/agent-ipc/index';
import type { LinkAccess, LinkedRootLayers } from '@/lib/agent-ipc/index';

export function linkedName(path: string): string {
	const parts = path.split('/').filter(Boolean);
	return parts[parts.length - 1] || path;
}

export function useLinkedRoots(root?: string, id?: number | null) {
	const [layers, setLayers] = useState<LinkedRootLayers | null>(null);
	const [failed, setFailed] = useState(false);
	const [busy, setBusy] = useState(false);
	const pending = useRef(false);
	const revision = useRef(0);
	const ready = !!root && typeof id === 'number' && id > 0;

	const reload = useCallback(async () => {
		if (!ready || pending.current) return;
		const request = ++revision.current;
		try {
			const rows = await agent.listLinkedRoots(root, id);
			if (request !== revision.current) return;
			setLayers(rows);
			setFailed(false);
		} catch {
			if (request === revision.current) setFailed(true);
		}
	}, [root, id, ready]);

	useLayoutEffect(() => {
		pending.current = false;
		setBusy(false);
		setLayers(null);
		setFailed(false);
		void reload();
		return () => {
			revision.current++;
		};
	}, [reload]);

	// Keep the confirmed rows on screen until the host acknowledges a change.
	const run = async (
		call: (
			root: string,
			id: number,
			request: number
		) => Promise<LinkedRootLayers | null>
	) => {
		if (!ready || pending.current) return;
		const request = ++revision.current;
		pending.current = true;
		setBusy(true);
		let refresh = false;
		try {
			const rows = await call(root, id, request);
			if (request !== revision.current) return;
			if (rows) {
				setLayers(rows);
				setFailed(false);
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
		all: layers ? [...layers.workspace, ...layers.session] : [],
		loading: !layers && !failed,
		failed,
		ready,
		busy,
		reload,
		pickAndAdd: (access: LinkAccess, persist: boolean) =>
			run(async (root, id, request) => {
				const picked = await agent.pickLinkDir();
				if (!picked || request !== revision.current) return null;
				return agent.linkRoot(root, id, picked, access, persist);
			}),
		remove: (path: string) =>
			run((root, id) => agent.unlinkRoot(root, id, path)),
		setAccess: (path: string, access: LinkAccess) =>
			run((root, id) => agent.setLinkAccess(root, id, path, access)),
	};
}
