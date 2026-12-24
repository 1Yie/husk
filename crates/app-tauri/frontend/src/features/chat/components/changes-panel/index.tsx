// ChangesList — the 改动 tab body of the unified session dock: every file the
// agent touched, grouped by path, with each patch's diff stacked under it.
// Fed by the workspace's git change list, or — where the root is no repository
// — by `SessionView.changes` (applyEvent live, viewFromHistory on open); a
// workspace row carries one patch, a session row one per write.
// The dock owns the frame (title, tabs, close, width); this renders rows.

import { memo, useCallback, useMemo, useRef, useState } from 'react';
import {
	ChevronDown,
	ChevronRight,
	FilePlus as FilePlus2,
	FileDiff,
	FileX as FileX2,
} from '@keyline-icons/react';
import { DiffView } from '@/features/chat/components/diff-view';
import {
	DOCK_CHEVRON_LANE,
	DOCK_GLYPH_LANE,
	DOCK_INSET,
	DOCK_ROW,
	DockChip,
	DockEmpty,
	DockSummary,
	DockToolbar,
	splitPath,
} from '@/features/chat/components/dock/panel-ui';
import { useWorkspaceNavigation } from '@/lib/workspace-navigation';
import { cn } from '@/lib/utils';
import type { FileChange } from '@/features/chat/hooks/stream-view';

function KindIcon({ kind }: { kind: FileChange['kind'] }) {
	const cls = 'h-3.5 w-3.5 flex-none';
	switch (kind) {
		case 'add':
			return (
				<FilePlus2
					aria-hidden="true"
					className={cn(cls, 'text-emerald-700 dark:text-emerald-400')}
				/>
			);
		case 'delete':
			return (
				<FileX2
					aria-hidden="true"
					className={cn(cls, 'text-rose-700 dark:text-rose-400')}
				/>
			);
		default:
			return (
				<FileDiff
					aria-hidden="true"
					className={cn(cls, 'text-amber-700 dark:text-amber-400')}
				/>
			);
	}
}

/** Memoized on the entry itself: `recordFileChanges` replaces only the entry
 *  it touched, so a new write re-renders that file's row and nothing else. */
const FileRow = memo(function FileRow({
	change,
	open,
	onToggle,
}: {
	change: FileChange;
	open: boolean;
	onToggle: (path: string) => void;
}) {
	const navigation = useWorkspaceNavigation();
	const { dir, base } = splitPath(change.path);
	const cleanDir = dir ? dir.replace(/\/$/, '') : '';
	return (
		<div className="w-full">
			<div className={cn(DOCK_ROW, 'gap-1 pr-2 pl-1.5')}>
				<button
					type="button"
					aria-expanded={open}
					onClick={() => onToggle(change.path)}
					aria-label={open ? '收起差异' : '展开差异'}
					className="text-text-muted hover:text-text-primary
						focus-visible:ring-focus flex h-6 w-5 flex-none cursor-pointer
						items-center justify-center rounded-sm transition-colors
						hover:bg-[color-mix(in_srgb,var(--husk-n300)_45%,transparent)]
						focus-visible:ring-1 focus-visible:outline-none
						motion-reduce:transition-none"
				>
					<span className={DOCK_CHEVRON_LANE}>
						{open ? (
							<ChevronDown className="h-3 w-3" aria-hidden="true" />
						) : (
							<ChevronRight className="h-3 w-3" aria-hidden="true" />
						)}
					</span>
				</button>
				<button
					type="button"
					className="focus-visible:ring-focus flex min-w-0 flex-1 cursor-pointer
						items-center gap-1.5 rounded-sm py-1 text-left focus-visible:ring-1
						focus-visible:outline-none"
					title={change.path}
					onClick={() =>
						navigation
							? navigation.openFile({ path: change.path })
							: onToggle(change.path)
					}
				>
					<span className={DOCK_GLYPH_LANE}>
						<KindIcon kind={change.kind} />
					</span>
					<span className="min-w-0 flex-1 truncate text-[12px]">
						<span className="text-text-primary font-medium">{base}</span>
						{cleanDir && (
							<span className="text-text-muted ml-1.5 text-[11px]">
								{cleanDir}
							</span>
						)}
					</span>
					{change.pending && <DockChip tone="amber">待批准</DockChip>}
					<span
						className="flex flex-none items-center gap-1.5 font-mono text-[11px]
							tabular-nums"
					>
						{change.adds > 0 && (
							<span className="text-emerald-700 dark:text-emerald-400">
								+{change.adds}
							</span>
						)}
						{change.dels > 0 && (
							<span className="text-rose-700 dark:text-rose-400">
								−{change.dels}
							</span>
						)}
					</span>
				</button>
			</div>
			{/* Patch cards span the full row width — the panel is too narrow
          for a filename-alignment gutter. */}
			{open && (
				<div className="mt-1 mb-2.5 flex flex-col gap-1.5">
					{change.patches.map((p) => (
						<div key={p.n} className="min-w-0">
							{change.patches.length > 1 && (
								<div
									className="text-text-muted mb-1 px-1 text-[10.5px]
										font-medium"
								>
									{p.tool} · 第 {p.n} 次修改
								</div>
							)}
							<DiffView
								diff={p.diff}
								file={change.path}
								maxHeight={340}
								hideHeader
							/>
						</div>
					))}
					{/* A git row can have no patch to draw: git keeps no line diff for a
              binary file, and an oversized one is dropped rather than rendered. */}
					{change.patches.length === 0 && change.binary && (
						<div
							className={cn(
								DOCK_INSET,
								'text-text-muted px-2.5 py-2 text-[11px]'
							)}
						>
							二进制文件
						</div>
					)}
					{change.patches.length === 0 &&
						!change.binary &&
						change.truncated && (
							<div
								className={cn(
									DOCK_INSET,
									'text-text-muted px-2.5 py-2 text-[11px]'
								)}
							>
								文件过大，未显示差异
							</div>
						)}
					{change.fuzzy && (
						<div
							className="rounded-md border border-amber-500/25 bg-amber-500/10
								px-2.5 py-1.5 text-[11px] text-amber-700 dark:text-amber-300"
						>
							部分补丁为近似匹配，请核对
						</div>
					)}
				</div>
			)}
		</div>
	);
});

/** The 改动 view's body — file rows with their patches. The dock owns the
 *  frame (title, tabs, scrolling), so this renders rows only. Memoized: the
 *  page re-renders on every streamed token, and `changes` keeps its identity
 *  until a write lands. */
export const ChangesList = memo(function ChangesList({
	changes,
}: {
	changes: FileChange[];
}) {
	// Files start expanded — a first open answers "what changed" directly —
	// but a long agentic turn can produce dozens of patches. Mounting every
	// DiffView for all of them put thousands of nodes in the dock, so above a
	// small threshold rows start collapsed and expand on click.
	const [closed, setClosed] = useState<Set<string>>(new Set());
	const [opened, setOpened] = useState<Set<string>>(new Set());
	const total = useMemo(
		() => ({
			adds: changes.reduce((n, c) => n + c.adds, 0),
			dels: changes.reduce((n, c) => n + c.dels, 0),
			patches: changes.reduce((n, c) => n + c.patches.length, 0),
		}),
		[changes]
	);
	const crossed = changes.length > 4 || total.patches > 8;
	// Sticky and one-way: the threshold is crossed mid-turn as changes stream
	// in, and flipping the whole list to collapsed at that instant folded away
	// the diff the reader was looking at. On the crossing only the rows that
	// were ALREADY open stay open (they are mounted either way); files that
	// arrive in the same flush or later come in collapsed, which is where the
	// node budget actually went. Sticky also keeps a shrinking list from
	// flip-flopping back to expanded and remounting every DiffView.
	const prevPathsRef = useRef<string[]>([]);
	const [dense, setDense] = useState(crossed);
	if (crossed && !dense) {
		setDense(true);
		setOpened(new Set(prevPathsRef.current));
		setClosed(new Set());
	}
	prevPathsRef.current = changes.map((c) => c.path);
	const toggle = useCallback(
		(path: string) => {
			const flip = (prev: Set<string>) => {
				const next = new Set(prev);
				if (next.has(path)) next.delete(path);
				else next.add(path);
				return next;
			};
			if (dense) setOpened(flip);
			else setClosed(flip);
		},
		[dense]
	);

	return (
		<div className="flex min-h-0 w-full flex-1 flex-col">
			<DockToolbar>
				<DockSummary count={changes.length} unit="个文件">
					{(total.adds > 0 || total.dels > 0) && (
						<span
							className="flex items-center gap-1.5 font-mono text-[11px]
								tabular-nums"
						>
							{total.adds > 0 && (
								<span className="text-emerald-700 dark:text-emerald-400">
									+{total.adds}
								</span>
							)}
							{total.dels > 0 && (
								<span className="text-rose-700 dark:text-rose-400">
									−{total.dels}
								</span>
							)}
						</span>
					)}
				</DockSummary>
			</DockToolbar>
			<div
				data-dock-scroll=""
				className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto"
			>
				<div className="flex w-full flex-col gap-1 px-2 pt-2 pb-3">
					{changes.length === 0 ? (
						<DockEmpty
							icon={FileDiff}
							title="还没有改动"
							hint="会话写入文件后，这里会列出差异"
						/>
					) : (
						changes.map((c) => (
							<FileRow
								key={c.path}
								change={c}
								open={dense ? opened.has(c.path) : !closed.has(c.path)}
								onToggle={toggle}
							/>
						))
					)}
				</div>
			</div>
		</div>
	);
});
