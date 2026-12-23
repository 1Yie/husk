// SessionDock — the one right-hand sidebar. Everything a session produces
// hangs off it: the files the agent changed (改动), the files it generated
// (产物), the background jobs it started (后台) and the subagents it delegated
// (子代理), as tabs. It is independent of the workspace mode (编程 and 工作 both
// get the same dock) and remembers the selected tab and width.
//
// The frame is the dock's; the tab bodies are `ChangesList` / `ArtifactsList`
// / `JobsList` / `SubagentsList`.

import {
	lazy,
	memo,
	Suspense,
	useCallback,
	useEffect,
	useMemo,
	useRef,
	useState,
	type PointerEvent as ReactPointerEvent,
} from 'react';
import { beginLayoutResize } from '@/lib/layout-resize';
import { useBrowserDock } from './use-browser-dock';
import { DockTabs } from './dock-tabs';
import { WorkspaceTools } from './workspace-tools';
import { DockEmpty } from './panel-ui';
import { FolderOpen } from '@keyline-icons/react';
import type { WorkspaceFileRequest } from '@/features/workspace-files/lib/file-reference';
import { DirectoryLoadingSkeleton } from '@/features/workspace-files/components/loading';
import { cn } from '@/lib/utils';
import { framedShell } from '@/lib/platform';
import { ChangesList } from '@/features/chat/components/changes-panel';
import { useRegisterCommand } from '@/lib/command-registry';
import { WorkspaceChangesNotice } from '@/features/chat/components/changes-panel/workspace-changes-notice';
import type { WorkspaceChanges } from '@/features/chat/components/changes-panel/workspace-changes';
import { ArtifactsList } from '@/features/chat/components/artifacts-panel';
import { JobsList } from '@/features/chat/components/jobs-panel';
import { SubagentsList } from '@/features/chat/components/subagents-panel';
import type {
	Artifact,
	BgJob,
	FileChange,
} from '@/features/chat/hooks/stream-view';
import type { SessionChild } from '@/features/chat/hooks/running-children';
import type { ToolChipRow } from '@/features/chat/components/tool-chips/index';
import {
	DOCK_MIN_WIDTH,
	availableDockTabs,
	clampDockWidth,
	resolveDockTab,
	useDockStore,
	type DockTab,
} from './state';

const BrowserPanel = lazy(() => import('../browser-panel'));
const WorkspaceFiles = lazy(() =>
	import('@/features/workspace-files').then((module) => ({
		default: module.WorkspaceFiles,
	}))
);

export const SessionDock = memo(function SessionDock({
	changes,
	workspaceChanges,
	artifacts,
	jobs = [],
	jobsAt = 0,
	subagents = [],
	childRows,
	root = '',
	session = 0,
	onJobs,
	open: openProp,
	workspaceCovered = false,
	snap = false,
	onOpenWorkspace,
	officeMode = false,
	fileRequest,
}: {
	changes: FileChange[];
	/** Current root's Git read state, including a retained stale snapshot. */
	workspaceChanges?: WorkspaceChanges;
	artifacts: Artifact[];
	/** The session's background jobs, and when that snapshot arrived. */
	jobs?: BgJob[];
	jobsAt?: number;
	/** Every delegated child, finished ones included — their cards, and a
	 *  steer box on the ones still out. */
	subagents?: SessionChild[];
	/** Each child's own card by id — the transcript behind its 工作过程. */
	childRows?: Map<number, ToolChipRow>;
	/** Which session the 后台 controls address. */
	root?: string;
	session?: number;
	/** A control call's returned list — written back to the session's view. */
	onJobs?: (jobs: BgJob[]) => void;
	/** Whether the sidebar is shown. Defaults to the store flag. Workspace
	 *  tools are available even without session-generated content. */
	open?: boolean;
	workspaceCovered?: boolean;
	/** Apply open/close instantly, without the slide — set by the page for the
	 *  commit that follows a session switch, which is a jump, not a toggle. */
	snap?: boolean;
	onOpenWorkspace?: () => void;
	officeMode?: boolean;
	fileRequest?: WorkspaceFileRequest;
}) {
	const storeOpen = useDockStore((s) => s.open);
	const open = openProp ?? storeOpen;
	const tab = useDockStore((s) => s.tab);
	const width = useDockStore((s) => s.width);
	const setTab = useDockStore((s) => s.setTab);
	useRegisterCommand('workspace-file', () => {
		if (!root) {
			onOpenWorkspace?.();
			return;
		}
		useDockStore.getState().setOpen(true);
		setTab('files');
	});
	const setWidth = useDockStore((s) => s.setWidth);
	const browserOpen = useDockStore((s) => s.browserOpen);
	const closeBrowser = useDockStore((s) => s.closeBrowser);

	// Width is dragged; a CSS transition would fight the pointer, so the slide
	// is switched off for the duration of the drag. The live width stays local
	// and lands in the store (and localStorage) once, on release — writing it
	// per pointermove was a synchronous storage write every frame.
	const [resizing, setResizing] = useState(false);
	const [dragWidth, setDragWidth] = useState<number | null>(null);
	const dragRef = useRef<{
		x: number;
		width: number;
		next: number;
		frame: number;
		release: (() => void) | null;
	} | null>(null);
	const shownWidth = dragWidth ?? width;

	useEffect(() => {
		if (!resizing || !open) {
			if (resizing) {
				setDragWidth(null);
				setResizing(false);
			}
			return;
		}
		const move = (e: PointerEvent) => {
			const d = dragRef.current;
			if (!d) return;
			// The dock hugs the right edge: dragging its handle left widens it.
			d.next = clampDockWidth(d.width + (d.x - e.clientX));
			// One relayout per frame, however fast the pointer reports.
			if (d.frame) return;
			d.frame = requestAnimationFrame(() => {
				d.frame = 0;
				setDragWidth(d.next);
			});
		};
		const up = () => {
			const d = dragRef.current;
			dragRef.current = null;
			if (d) {
				cancelAnimationFrame(d.frame);
				d.release?.();
				setWidth(d.next);
			}
			setDragWidth(null);
			setResizing(false);
		};
		window.addEventListener('pointermove', move);
		window.addEventListener('pointerup', up);
		window.addEventListener('pointercancel', up);
		window.addEventListener('lostpointercapture', up, true);
		return () => {
			window.removeEventListener('pointermove', move);
			window.removeEventListener('pointerup', up);
			window.removeEventListener('pointercancel', up);
			window.removeEventListener('lostpointercapture', up, true);
			const d = dragRef.current;
			dragRef.current = null;
			if (d) {
				cancelAnimationFrame(d.frame);
				d.release?.();
			}
		};
	}, [open, resizing, setWidth]);

	// Freeze ChatStream virtual-step / rail measurements during the open/close
	// width slide, settling once after the animation finishes.
	const prevOpenRef = useRef(open);
	useEffect(() => {
		if (prevOpenRef.current === open) return;
		prevOpenRef.current = open;
		if (snap || resizing) return;
		const release = beginLayoutResize();
		const timer = window.setTimeout(release, 340);
		return () => {
			window.clearTimeout(timer);
			release();
		};
	}, [open, snap, resizing]);

	const startDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
		e.preventDefault();
		try {
			e.currentTarget.setPointerCapture?.(e.pointerId);
		} catch {
			// Synthetic test PointerEvents without an active pointerId throw here.
		}
		dragRef.current = {
			x: e.clientX,
			width,
			next: width,
			frame: 0,
			release: beginLayoutResize(),
		};
		setResizing(true);
	};

	const handleJobs = useCallback((next: BgJob[]) => onJobs?.(next), [onJobs]);
	const handleReview = useCallback(() => setTab('changes'), [setTab]);
	const handleFiles = useCallback(() => setTab('files'), [setTab]);
	const handleBrowser = useCallback(() => setTab('browser'), [setTab]);

	const webTab = useBrowserDock(root, session, open, tab, workspaceCovered);
	const counts: Record<DockTab, number> = useMemo(
		() => ({
			browser: 0,
			tools: 0,
			files: 0,
			changes: changes.length,
			artifacts: artifacts.length,
			jobs: jobs.length,
			subagents: subagents.length,
		}),
		[changes.length, artifacts.length, jobs.length, subagents.length]
	);
	const tabs = useMemo(
		() => availableDockTabs(counts, { browserOpen, officeMode, webTab }),
		[counts, browserOpen, officeMode, webTab]
	);
	// The stored tab can point at the list that just emptied (a new session,
	// /clear) — fall back to whichever one is on screen.
	const activeTab = resolveDockTab(tab, counts, {
		browserOpen,
		officeMode,
		webTab,
	});

	return (
		<div
			className={cn(
				'relative flex-none overflow-hidden',
				framedShell && 'rounded-lg',
				resizing || snap
					? ''
					: `transition-[width] duration-300 ease-out
						motion-reduce:transition-none`
			)}
			style={{ width: open ? shownWidth + (framedShell ? 8 : 0) : 0 }}
			aria-hidden={!open}
			inert={!open}
		>
			<div
				role="separator"
				aria-orientation="vertical"
				aria-label="调整侧栏宽度"
				aria-valuenow={shownWidth}
				aria-valuemin={DOCK_MIN_WIDTH}
				tabIndex={0}
				data-resizing={resizing && open ? '' : undefined}
				onPointerDown={startDrag}
				onKeyDown={(e) => {
					if (e.key === 'ArrowLeft') setWidth(width + 24);
					else if (e.key === 'ArrowRight') setWidth(width - 24);
				}}
				className={cn(
					`workspace-dock__separator layout-resize-grip absolute inset-y-0 z-10
					cursor-col-resize`,
					framedShell ? 'left-0 w-2' : 'left-0 w-1.5'
				)}
			/>
			<aside
				id="workspace-tools-sidebar"
				aria-label="工作区工具侧栏"
				style={{
					width: shownWidth,
					...(framedShell
						? {
								marginLeft: 8,
								background:
									'color-mix(in srgb, var(--husk-n50) 70%, var(--husk-bg))',
							}
						: {}),
				}}
				className={cn(
					`border-hairline relative flex h-full flex-none flex-col
					overflow-hidden select-none`,
					framedShell
						? 'rounded-lg border'
						: 'border-l bg-[color-mix(in_srgb,var(--husk-n50)_70%,transparent)]',
					activeTab !== 'browser' && [
						!resizing &&
							!snap &&
							`transition-transform duration-300 ease-out
							motion-reduce:transition-none`,
						open ? 'translate-x-0' : 'translate-x-full',
					]
				)}
			>
				{tabs.length > 0 && (
					<DockTabs
						tabs={tabs}
						counts={counts}
						active={activeTab}
						onSelect={setTab}
					/>
				)}
				{!officeMode && (
					<WorkspaceChangesNotice root={root} state={workspaceChanges} />
				)}

				{/* `overflow-x-hidden` is load-bearing, not cosmetic: a box with
            `overflow-y: auto` and `overflow-x: visible` computes the X axis to
            `auto` too, which turns the whole dock into a horizontal scroll
            container. The horizontal scroller is the diff card itself. */}
				<div
					className={cn(
						'min-h-0 w-full flex-1',
						activeTab === 'files'
							? 'overflow-hidden'
							: activeTab === 'tools'
								? 'flex flex-col overflow-x-hidden overflow-y-auto'
								: 'flex min-h-0 flex-col overflow-hidden'
					)}
				>
					{activeTab === 'browser' ? (
						<Suspense
							fallback={open ? <DirectoryLoadingSkeleton header /> : null}
						>
							<BrowserPanel
								workspaceCovered={workspaceCovered}
								key={JSON.stringify([root, session])}
								root={root}
								id={session}
								open={open}
							/>
						</Suspense>
					) : activeTab === 'tools' ? (
						<WorkspaceTools
							root={root}
							hasChanges={changes.length > 0}
							changesCount={changes.length}
							changesDescription={
								workspaceChanges?.error
									? '工作区改动读取失败'
									: workspaceChanges?.at === 0
										? '正在读取工作区改动'
										: undefined
							}
							officeMode={officeMode}
							onReview={handleReview}
							onFiles={handleFiles}
							onBrowser={handleBrowser}
							onOpenWorkspace={onOpenWorkspace}
						/>
					) : activeTab === 'files' ? (
						<Suspense fallback={<DirectoryLoadingSkeleton header />}>
							<WorkspaceFiles
								key={`${root}:${session}`}
								root={root}
								openRequest={
									fileRequest?.workspaceRoot === root &&
									fileRequest.sessionId === session
										? fileRequest
										: undefined
								}
								onOpenWorkspace={onOpenWorkspace}
								onBack={closeBrowser}
							/>
						</Suspense>
					) : activeTab === null ? (
						<DockEmpty
							icon={FolderOpen}
							title="本会话还没有文件产出"
							hint="改动、产物、后台任务和子代理会在产生后出现在这里"
						/>
					) : activeTab === 'changes' ? (
						<ChangesList changes={changes} />
					) : activeTab === 'artifacts' ? (
						<ArtifactsList artifacts={artifacts} />
					) : activeTab === 'jobs' ? (
						<JobsList
							jobs={jobs}
							snapshotAt={jobsAt}
							root={root}
							session={session}
							onJobs={handleJobs}
						/>
					) : (
						<SubagentsList
							children={subagents}
							childRows={childRows}
							root={root}
							session={session}
						/>
					)}
				</div>
			</aside>
		</div>
	);
});
