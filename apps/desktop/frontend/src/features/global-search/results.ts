import { useEffect, useMemo, useState } from 'react';
import {
	cancelSearch,
	globalSearch,
	listProjects,
	nextSearchTicket,
	type SearchChat,
	type SearchPage,
	type SearchScope,
} from '@/lib/agent-ipc/sessions';
import { recentFiles } from '@/features/workspace-files/lib/recent-files';

export const filters = ['全部', '聊天', '操作', '文件', '文本'] as const;
export type Filter = (typeof filters)[number];

interface Results {
	key: string;
	page?: SearchPage;
	error?: boolean;
	pending: boolean;
}

// Separate chat and workspace lanes let chat results render while a cold
// workspace is indexing. Files and text share a single workspace traversal.
function useSearch(
	root: string,
	scope: SearchScope | undefined,
	query: string,
	cycle: number,
	open: boolean,
	fast = false
) {
	const key = JSON.stringify([root, scope, query, cycle]);
	const [results, setResults] = useState<Results>();
	const [cursor, setCursor] = useState({ key: '', offset: 0 });
	const offset = cursor.key === key ? cursor.offset : 0;
	const enabled = !!scope && !!query;
	useEffect(() => {
		if (!open) return;
		if (!scope || !query) {
			setResults(undefined);
			setCursor((prev) => (prev.offset ? { key: '', offset: 0 } : prev));
			return;
		}
		if (!offset) setCursor({ key, offset: 0 });
		let current = true;
		let pending = false;
		const ticket = nextSearchTicket();
		const timer = setTimeout(
			() => {
				pending = true;
				void globalSearch({ root, query, scope, cycle, ticket, offset })
					.then(
						(page) => {
							if (!current) return;
							setResults((prev) => {
								const old = offset && prev?.key === key ? prev.page : undefined;
								return {
									key,
									pending: false,
									page: old
										? {
												...page,
												sessions: old.sessions.concat(page.sessions),
												files: old.files.concat(page.files),
												hits: old.hits.concat(page.hits),
											}
										: page,
								};
							});
						},
						() => {
							if (current)
								setResults((prev) => ({
									key,
									error: true,
									pending: false,
									page: prev?.key === key ? prev.page : undefined,
								}));
						}
					)
					.finally(() => {
						pending = false;
					});
			},
			offset || (scope === 'text' && fast) ? 0 : scope === 'chats' ? 90 : 170
		);
		return () => {
			current = false;
			clearTimeout(timer);
			if (pending) void cancelSearch(scope, ticket).catch(() => {});
		};
	}, [root, scope, query, cycle, key, offset, open, fast]);
	const live = enabled && results?.key === key ? results : undefined;
	const page = live?.page;
	const loadMore = () => {
		if (!page?.more || live?.pending || live?.error) return;
		setResults({ key, page, pending: true });
		setCursor({
			key,
			offset: Math.max(
				page.sessions.length,
				page.files.length,
				page.hits.length
			),
		});
	};
	return {
		page,
		error: live?.error,
		pending: enabled && (!live || live.pending),
		loadMore: page?.more ? loadMore : undefined,
	};
}

export function useResultsFor(
	root: string,
	filter: Filter,
	query: string,
	open: boolean
) {
	const [cycle] = useState(nextSearchTicket);
	const all = filter === '全部';
	const q = query.trim().toLowerCase();
	const showChats = all || filter === '聊天';
	const history = useSearch(
		root,
		showChats ? 'chats' : undefined,
		q,
		cycle,
		open
	);
	// In “全部”, render filenames before the first full-text build finishes.
	const names = useSearch(
		root,
		root && (all || filter === '文件') ? 'files' : undefined,
		q,
		cycle,
		open
	);
	const text = useSearch(
		root,
		root && (filter === '文本' || (all && !names.pending)) ? 'text' : undefined,
		q,
		cycle,
		open,
		all
	);
	const [recentChats, setRecentChats] = useState<SearchChat[]>();
	const [failed, setFailed] = useState(false);
	useEffect(() => {
		let current = true;
		void listProjects()
			.then((projects) => {
				if (!current) return;
				setRecentChats(
					projects
						.flatMap(({ root, name, sessions }) =>
							sessions
								.filter((s) => !s.archived)
								.map((row) => ({
									root,
									project: name,
									id: row.id,
									title: row.title || row.preview,
									updated: row.updated_at,
								}))
						)
						.sort((a, b) => b.updated - a.updated)
				);
			})
			.catch(() => {
				if (current) setFailed(true);
			});
		return () => {
			current = false;
		};
	}, []);
	const recent = useMemo(() => recentFiles(root), [root]);
	const sessions = q ? history.page?.sessions : recentChats;
	const paths = q ? names.page?.files : recent;
	const hits = text.page?.hits ?? [];
	return {
		sessions: showChats
			? (sessions?.slice(0, all ? (q ? 8 : 5) : undefined) ?? [])
			: [],
		files:
			root && (all || filter === '文件')
				? (paths?.slice(0, all ? (q ? 8 : 6) : undefined) ?? [])
				: [],
		text: all ? hits.slice(0, 8) : hits,
		pending:
			history.pending ||
			names.pending ||
			text.pending ||
			(!q && showChats && !recentChats && !failed),
		error:
			(!q && showChats && failed) || history.error || names.error || text.error,
		skipped: text.page?.skipped || names.page?.skipped || history.page?.skipped,
		loadMore: all
			? undefined
			: showChats
				? history.loadMore
				: filter === '文件'
					? names.loadMore
					: text.loadMore,
	};
}
