import {
	OpenUISession,
	type UISession,
} from '@/features/chat/components/openui/session';
// Chat page — the conversation column of the main window: window title
// bar (with the git/usage meter), the scrollable stream, and the composer.
import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from 'react';
import { GlobalSearch } from '@/features/global-search';
import { pickWorkspaceDir } from '@/lib/agent-ipc/sessions';
import { Plus } from '@keyline-icons/react';
import { toast } from '@/lib/toast';
import { framedShell } from '@/lib/platform';
import { cn } from '@/lib/utils';
import { useLinkedRoots } from '@/lib/linked-roots';
import {
	onOfficePreview,
	webAddress,
	WorkspaceNavigationContext,
} from '@/lib/workspace-navigation';
import { LegacyChangeRecovery } from './legacy-change-recovery';
import { TitleBar } from '@/components/title-bar';
import { useLayoutStore } from '@/app/layout/layout-store';
import { ChatStream } from '@/features/chat/components/chat-stream';
import type {
	WorkspaceFileRequest,
	WorkspaceFileTarget,
} from '@/features/workspace-files/lib/file-reference';
import { SessionDock } from '@/features/chat/components/dock';
import {
	resolveDockTab,
	useDockStore,
} from '@/features/chat/components/dock/state';
import {
	ComposerBar,
	type EnsureDraftSession,
} from '@/features/chat/components/composer-bar';
import {
	WorkspaceWelcome,
	type RecentWorkspace,
} from '@/features/chat/components/workspace-welcome';
import {
	useActiveView,
	useAgentChips,
	useAgentStore,
	useDismissedChildren,
	useHasMoreHistory,
	useHasView,
	viewNow,
} from '@/stores/agent-store';
import {
	listBgJobs,
	openPath,
	saveArtifact,
	sendPrompt,
	statPaths,
} from '@/lib/agent-ipc/index';
import { jobTone, summarizeJobs } from '@/lib/bg-jobs';
import { dockPill } from '@/lib/dock-pill';
import { isAppInFront } from '@/lib/desktop-notify';
import { useWorkspaceChanges } from '@/features/chat/hooks/use-workspace-changes';
import {
	sessionChildren as sessionChildrenOf,
	withoutDismissed,
} from '@/features/chat/hooks/running-children';
import { agentRowsByChild } from '@/features/chat/hooks/agent-rows';
import { useRegisterCommand } from '@/lib/command-registry';
import type { BgJob } from '@/features/chat/hooks/stream-view';

/** Document extensions that pop the ready-toast — the office deliverable.
 *  Downloaded assets (images etc.) register silently in the dock. */
const DOC_EXTS = new Set(['pptx', 'ppt', 'docx', 'doc', 'xlsx', 'xls', 'pdf']);

interface ChatPageProps {
	title: string;
	workspaceCovered?: boolean;
	workspaceRoot: string;
	/** Active workspace is the office pseudo-workspace — the composer's
	 *  mode dropdown only offers「工作」in this state. */
	officeMode?: boolean;
	/** Session/workspace switch in flight — the stream shows a skeleton. */
	loading?: boolean;
	/** Keep drafts and local commands usable while a session is being restored. */
	onSendBlocked?: () => void;
	/** Active session key (`root:id`) — resets the stream's incremental
	 * mount window on session AND workspace switches. */
	sessionKey?: string;
	/** The same session's id, as a value. The key stays the identity the view
	 * is cached under; parsing the id back out of it would be a second way to
	 * say the same thing, and the two could drift. */
	sessionId?: number;
	/** Scroll-top handler — fetches + prepends the next older page. */
	onLoadOlder?: () => Promise<boolean>;
	/** Opens the raw-JSON history viewer. */
	onShowRaw?: () => void;
	/** No workspace open — the welcome page's "打开工作区" button. */
	onOpenWorkspace?: () => void;
	/** Recent workspaces for the welcome page's one-click reopen list. */
	recents?: RecentWorkspace[];
	/** Reopen a recent workspace directly (parked projects keep their state). */
	onOpenRecent?: (path: string) => void;
	/** Boot not resolved — keep the skeleton instead of the empty pane. */
	workspaceReady?: boolean;
	onRetryWorkspace?: () => void;
	/** A successful summary confirms no active session (archives may remain) —
	 *  show welcome instead of a composer that would send to nothing. */
	sessionsEmpty?: boolean;
	/** The empty state's CTA — creates the workspace's next session. */
	onOpenSession?: (root: string, id: number) => void;
	onNewSession?: () => void;
	/** Lazily creates the real session on first send while in draft mode. */
	onEnsureSession?: EnsureDraftSession;
}

export function ChatPage({
	title,
	workspaceCovered,
	workspaceRoot,
	officeMode,
	loading,
	onSendBlocked,
	sessionKey,
	sessionId = 0,
	onLoadOlder,
	onShowRaw,
	onOpenWorkspace,
	recents,
	onOpenRecent,
	workspaceReady = true,
	onRetryWorkspace,
	sessionsEmpty = false,
	onOpenSession,
	onNewSession,
	onEnsureSession,
}: ChatPageProps) {
	const [searchOpen, setSearchOpen] = useState(false);
	useRegisterCommand('global-search', () => {
		if (!workspaceCovered) setSearchOpen(true);
	});
	useRegisterCommand('open-folder', () => {
		void pickWorkspaceDir().then((folder) => {
			if (folder) onOpenRecent?.(folder.path);
		}).catch((error) => toast.error(String(error)));
	});
	useRegisterCommand('new-session', () => onNewSession?.());
	// The conversation's live data comes from the store, not from props: the
	// shell must not be a subscriber of the 60 fps stream (it used to re-render —
	// and drag the sidebar with it — for a whole turn).
	const view = useActiveView();
	const sidebarActivity = useLayoutStore(
		(state) => state.activityPlacement === 'sidebar'
	);
	const [activityHost, setActivityHost] = useState<HTMLDivElement | null>(null);
	const {
		gitInfo,
		ctxWindow: contextWindowHint,
		modelCost,
	} = useAgentChips(view.usage);
	const hasMore = useHasMoreHistory();
	// The composer floats over the stream bottom — measure its real height
	// (card + pb-6 gap + the taller approval/todo banner variants) and feed
	// it to the stream as bottom padding, so the last message can always
	// scroll above the card instead of sliding under it.
	//
	// The observer attaches from a CALLBACK ref, not `useRef` + a one-shot
	// effect. The measured node does not exist on the first render: boot opens
	// on the welcome page (`workspaceRoot === ""`) and the composer branch only
	// mounts once a workspace resolves. An effect grabbing `composerRef.current`
	// ran while that ref was still null, bailed on the `!el` guard, and — with
	// `[]` deps — never ran again, so the ResizeObserver stayed unattached for
	// the whole session and `composerH` stayed pinned at its 160px initial
	// value. Whenever a panel opened (approval / ask_question / task list /
	// queued messages) the composer grew past that frozen reservation and the
	// last message slid under it. Keying the observer to the node itself keeps
	// it honest across mounts.
	const [composerH, setComposerH] = useState(160);
	// The composer's `/@/$` panel is open — it paints above the floating pills,
	// which stand down for as long as it is up.
	const [mentionOpen, setMentionOpen] = useState(false);
	const composerRoRef = useRef<ResizeObserver | null>(null);
	const measureComposer = useCallback((el: HTMLDivElement | null) => {
		composerRoRef.current?.disconnect();
		composerRoRef.current = null;
		if (!el) return;
		// Re-fires on every size change — the composer's height is live (textarea
		// autogrow, panels opening/closing, todo list collapse), and the stream
		// re-pins off the padding this feeds.
		const updateHeight = () => {
			const h = el.offsetHeight || el.getBoundingClientRect().height;
			if (h > 0) {
				setComposerH(h);
			}
		};
		updateHeight();
		const ro = new ResizeObserver(updateHeight);
		ro.observe(el);
		composerRoRef.current = ro;
	}, []);

	// Ghost-filter — artifact rows register from tool args, so a file the
	// session later renamed or deleted (`web_download` wrote x.png → `mv`
	// made it .jpg) would still list. Stat the paths and drop the missing;
	// the filtered list feeds the dock, the title-bar count and the toast.
	const [missingArtifacts, setMissingArtifacts] = useState<Set<string>>(
		new Set()
	);
	const artifactRels = view.artifacts.map((a) => a.path).join('\n');
	useEffect(() => {
		const paths = artifactRels.split('\n').filter(Boolean);
		if (paths.length === 0) {
			setMissingArtifacts(new Set());
			return;
		}
		let live = true;
		void statPaths(paths)
			.then((res) => {
				if (!live) return;
				setMissingArtifacts(new Set(paths.filter((p) => res[p] !== true)));
			})
			.catch(() => {});
		return () => {
			live = false;
		};
	}, [artifactRels]);
	const artifacts = useMemo(
		() => view.artifacts.filter((a) => !missingArtifacts.has(a.path)),
		[view.artifacts, missingArtifacts]
	);

	// Background jobs: a view rebuilt from history has none until asked, and
	// the live feed only speaks on a change — seed the list once per session.
	// The view lands after the session pointer flips (the fold is async), so the
	// seed waits for it: a write into a session with no view is dropped, and this
	// effect would never run again.
	const hasView = useHasView(workspaceRoot, sessionId);
	const setBgJobs = useAgentStore((s) => s.setBgJobs);
	const writeJobs = useCallback(
		(jobs: BgJob[]) => setBgJobs(workspaceRoot, sessionId, jobs),
		[setBgJobs, workspaceRoot, sessionId]
	);
	// Failed jobs this view has already accounted for — see the toast below.
	// Declared here because the seed writes into it first.
	const seenFailuresRef = useRef<Set<string> | null>(null);
	useEffect(() => {
		if (!workspaceRoot || !sessionId || !hasView) return;
		let live = true;
		void listBgJobs(workspaceRoot, sessionId)
			.then((r) => {
				if (!live) return;
				// A live snapshot may have landed while the read was in flight — the
				// feed is newer than the persisted record, so it keeps the list.
				if (viewNow(workspaceRoot, sessionId)?.bgJobsAt) return;
				// The seed is history, not news: whatever already failed is on the
				// pill and must not toast when the list lands.
				const seen = seenFailuresRef.current ?? new Set<string>();
				for (const j of r.jobs) if (jobTone(j) === 'failed') seen.add(j.id);
				seenFailuresRef.current = seen;
				writeJobs(r.jobs);
			})
			.catch(() => {});
		return () => {
			live = false;
		};
	}, [workspaceRoot, sessionId, hasView, writeJobs]);
	const jobsSummary = useMemo(() => summarizeJobs(view.bgJobs), [view.bgJobs]);
	// Every delegated child of the session, finished ones included: the 子代理
	// view and its capsule stay after a child reports, and come back on reopen
	// because the cards are rebuilt from the persisted log. The list is
	// session-level, so it also carries the children of history above the mounted
	// page (the session-level feed) — otherwise a long session would list only
	// the children of its newest page.
	// The ones the reader cleared are dropped here, at the single point the list
	// is derived: the dock, the count and the capsule then agree, and a cleared
	// child cannot come back through the next event. The stream's own delegate
	// cards are the turn's record and are untouched.
	const dismissedChildren = useDismissedChildren(workspaceRoot, sessionId);
	const sessionChildren = useMemo(
		() => withoutDismissed(sessionChildrenOf(view), dismissedChildren),
		[view, dismissedChildren]
	);
	// Each child's own card, for the sidebar's 工作过程. Built from the mounted items,
	// so it covers the children of this page; a feed-only child has no card.
	const childRows = useMemo(
		() => agentRowsByChild(view?.items ?? []),
		[view?.items]
	);

	const dockVisible = useDockStore((s) => s.open);
	const dockTab = useDockStore((s) => s.tab);
	const browserOpen = useDockStore((s) => s.browserOpen);
	const setDockOpen = useDockStore((s) => s.setOpen);
	const setDockTab = useDockStore((s) => s.setTab);
	const { all: links } = useLinkedRoots(workspaceRoot);
	const linked = useMemo(
		() => links.filter((l) => l.access).map((l) => l.path),
		[links]
	);
	const [fileRequest, setFileRequest] = useState<WorkspaceFileRequest>();
	const fileActivation = useRef(0);
	useEffect(() => {
		setFileRequest(undefined);
	}, [workspaceRoot, sessionId, sessionKey]);
	const handleOpenWorkspaceFile = useCallback(
		(target: WorkspaceFileTarget) => {
			if (
				!workspaceRoot ||
				(target.linkedRoot && !linked.includes(target.linkedRoot))
			)
				return;
			setFileRequest({
				...target,
				workspaceRoot,
				sessionId,
				sessionKey,
				activation: ++fileActivation.current,
			});
			setDockTab('files');
			setDockOpen(true);
		},
		[workspaceRoot, sessionId, sessionKey, setDockTab, setDockOpen, linked]
	);
	const navigation = useMemo(
		() => ({
			root: workspaceRoot,
			linked,
			openFile: handleOpenWorkspaceFile,
			openWeb: (href: string) => {
				const url = webAddress(href);
				if (url) useDockStore.getState().openWeb(workspaceRoot, sessionId, url);
				else toast.error('网址无效或包含登录凭据');
			},
		}),
		[workspaceRoot, linked, sessionId, handleOpenWorkspaceFile]
	);
	useEffect(() => {
		if (officeMode)
			return onOfficePreview((path) => handleOpenWorkspaceFile({ path }));
	}, [officeMode, handleOpenWorkspaceFile]);
	const activeFileRequest =
		fileRequest?.workspaceRoot === workspaceRoot &&
		fileRequest.sessionId === sessionId &&
		fileRequest.sessionKey === sessionKey &&
		(!fileRequest.linkedRoot || linked.includes(fileRequest.linkedRoot))
			? fileRequest
			: undefined;
	const filesTab = useDockStore((s) => s.filesTab);
	// 改动 is the WORKSPACE's uncommitted git files, not this session's write
	// log: a reopened session replays part of its history, so its folded list
	// shrinks while the tree it changed is still dirty. `repo: false` = a plain
	// folder has no git to ask, and the session's own list is all there is.
	const workspaceChanges = useWorkspaceChanges(officeMode ? '' : workspaceRoot);
	const changes = officeMode
		? []
		: workspaceChanges.repo === false
			? view.changes
			: workspaceChanges.files;
	const visibleDockTab = resolveDockTab(
		dockTab,
		{
			changes: changes.length,
			artifacts: artifacts.length,
			jobs: view.bgJobs.length,
			subagents: sessionChildren.length,
		},
		{ browserOpen, officeMode, webTab: dockTab === 'browser' }
	);
	// Restore the live browser only for its own conversation before paint.
	const [dockSnap, setDockSnap] = useState(false);
	const prevSessionKeyRef = useRef(sessionKey);
	useLayoutEffect(() => {
		if (prevSessionKeyRef.current === sessionKey) return;
		prevSessionKeyRef.current = sessionKey;
		const restore =
			sessionStorage.getItem(
				'husk.browser.' + JSON.stringify([workspaceRoot, sessionId])
			) === 'open';
		if (restore) setDockTab('browser');
		else if (useDockStore.getState().tab === 'browser') setDockTab('tools');
		setDockOpen(restore);
		setDockSnap(true);
		const frame = requestAnimationFrame(() => setDockSnap(false));
		return () => cancelAnimationFrame(frame);
	}, [sessionKey, setDockOpen, workspaceRoot, sessionId, setDockTab]);
	// The jobs pill speaks for the 后台 view; the dock pill for the file views.
	// Each reads as open only while the dock shows its own view, so the two
	// never both claim the sidebar. With no files the dock falls back to 后台
	// whatever tab is stored, so that counts as shown too.
	const jobsShown = dockVisible && visibleDockTab === 'jobs';
	// The subagents pill speaks for the 子代理 view — same rule as 后台. Subagents
	// are the dock's last view, so "no files" only lands on them when 后台 is
	// empty too.
	const subagentsShown = dockVisible && visibleDockTab === 'subagents';
	// Which view the pill names: the last FILE view — 后台 is a detour, so the
	// label does not jump while it is up — if it still has content.
	const { tab: activeDockTab, count: activeDockCount } = dockPill({
		filesTab,
		changes: changes.length,
		artifacts: artifacts.length,
	});
	// The 改动 view's own numbers for the pill — same figures its header shows.
	const dockAdds = useMemo(
		() => changes.reduce((n, c) => n + c.adds, 0),
		[changes]
	);
	const dockDels = useMemo(
		() => changes.reduce((n, c) => n + c.dels, 0),
		[changes]
	);
	// The dock pill toggles the file views; from 后台 it switches back to them
	// instead of closing a sidebar the user did not open for files.
	const dockFilesShown =
		dockVisible &&
		(visibleDockTab === 'changes' || visibleDockTab === 'artifacts');
	const handleToggleDock = useCallback(() => {
		if (dockFilesShown) {
			setDockOpen(false);
			return;
		}
		if (activeDockTab) setDockTab(activeDockTab);
		setDockOpen(true);
	}, [dockFilesShown, activeDockTab, setDockOpen, setDockTab]);
	const handleToggleJobs = useCallback(() => {
		if (jobsShown) {
			setDockOpen(false);
			return;
		}
		setDockTab('jobs');
		setDockOpen(true);
	}, [jobsShown, setDockOpen, setDockTab]);
	const handleToggleSubagents = useCallback(() => {
		if (subagentsShown) {
			setDockOpen(false);
			return;
		}
		setDockTab('subagents');
		setDockOpen(true);
	}, [subagentsShown, setDockOpen, setDockTab]);

	// A job that fails is worth a toast with a way to look — once per job, and
	// only for a failure that happened while this view was watching (a reopened
	// session's old failures are already on its pill). The toast is for the
	// user looking at this window: when it is not in front, the notification
	// rules (`notifyForEvent`) send the system notice instead.
	useEffect(() => {
		seenFailuresRef.current = null;
	}, [sessionKey]);
	useEffect(() => {
		// Restored rows are an earlier run's record, never a fresh failure.
		const failed = view.bgJobs.filter(
			(j) => !j.restored && jobTone(j) === 'failed'
		);
		if (seenFailuresRef.current === null) {
			seenFailuresRef.current = new Set(failed.map((j) => j.id));
			return;
		}
		const seen = seenFailuresRef.current;
		for (const j of failed) {
			if (seen.has(j.id)) continue;
			seen.add(j.id);
			if (!isAppInFront()) continue;
			toast.error('后台任务失败', {
				description: j.command,
				duration: 10000,
				action: {
					label: '查看',
					onClick: () => {
						setDockTab('jobs');
						setDockOpen(true);
					},
				},
			});
		}
	}, [view.bgJobs, setDockOpen, setDockTab]);

	const handleCompact = useCallback(() => {
		if (!sessionId) return;
		sendPrompt('/compact', { root: workspaceRoot, id: sessionId }).catch((e) =>
			toast.error(e instanceof Error ? e.message : '压缩失败：' + String(e))
		);
	}, [workspaceRoot, sessionId]);

	const seenArtifactsRef = useRef<Set<string>>(new Set());
	useEffect(() => {
		seenArtifactsRef.current = new Set(artifacts.map((a) => a.path));
	}, [sessionKey]);
	useEffect(() => {
		const seen = seenArtifactsRef.current;
		if (!view.turnOpen) {
			artifacts.forEach((a) => seen.add(a.path));
			return;
		}
		for (const a of artifacts) {
			if (seen.has(a.path)) continue;
			seen.add(a.path);
			if (!DOC_EXTS.has(a.ext)) continue;
			toast.success('产物已生成', {
				description: a.path,
				duration: 15000,
				action: {
					label: '打开',
					onClick: () => {
						if (prevSessionKeyRef.current === sessionKey)
							void openPath(a.path).catch((e) => toast.error(`打开失败：${e}`));
						else toast.error('请先返回生成该文件的会话');
					},
				},
				cancel: {
					label: '另存为',
					onClick: () =>
						void saveArtifact(a.path)
							.then((r) => {
								if (r.saved) toast.success('已另存', { description: r.path });
							})
							.catch((e) => toast.error(`另存失败：${e}`)),
				},
			});
		}
	}, [artifacts, view.turnOpen, handleOpenWorkspaceFile, sessionKey]);

	const uiSession = useMemo<UISession | null>(() => {
		if (!sessionId || !workspaceRoot) return null;
		const current = () => viewNow(workspaceRoot, sessionId);
		return {
			key: JSON.stringify([workspaceRoot, sessionId]),
			view: current,
			subscribe: useAgentStore.subscribe,
			send: async (message) => {
				const live = current();
				if (onSendBlocked) {
					onSendBlocked();
					throw Error('当前会话暂时无法发送');
				}
				if (
					!live ||
					loading ||
					live.historyConflict ||
					live.streaming ||
					live.turnOpen ||
					live.pendingQuestion
				)
					throw Error('请等待当前回合结束后再发送');
				await sendPrompt(message, { root: workspaceRoot, id: sessionId });
			},
		};
	}, [workspaceRoot, sessionId, loading, onSendBlocked]);

	return (
		<WorkspaceNavigationContext.Provider value={navigation}>
			<GlobalSearch
				open={searchOpen}
				root={workspaceRoot}
				onClose={() => setSearchOpen(false)}
				onSession={onOpenSession}
			/>
			<TitleBar
				title={title}
				view={view}
				activityHost={sidebarActivity ? activityHost : null}
				gitInfo={gitInfo}
				contextWindowHint={contextWindowHint}
				modelCost={modelCost}
				onShowRaw={onShowRaw}
				onCompact={onSendBlocked ?? handleCompact}
				noWorkspace={!workspaceRoot}
				// Zero sessions — session-scoped chips (ctx/tokens/cost/rate) would
				// only show config defaults; git is workspace-level and stays.
				noSession={sessionsEmpty}
			/>
			<div className="flex min-h-0 flex-1">
				<div
					ref={setActivityHost}
					className={cn(
						'chat-workspace-card flex min-h-0 min-w-0 flex-1',
						(!workspaceRoot || sessionsEmpty) && 'flex-col',
						sidebarActivity && 'chat-workspace-card--activity',
						framedShell &&
							`chat-workspace-card--inset border-hairline bg-workspace relative
							overflow-hidden rounded-lg border`
					)}
					style={
						framedShell
							? { ['--chat-composer-height' as string]: `${composerH}px` }
							: undefined
					}
				>
					{!workspaceRoot || sessionsEmpty ? (
						<WorkspaceWelcome
							recents={workspaceRoot ? [] : (recents ?? [])}
							loading={!workspaceRoot && !workspaceReady}
							onRetry={onRetryWorkspace}
							workspaceName={workspaceRoot.split(/[\\/]/).filter(Boolean).pop()}
							onOpenWorkspace={() => onOpenWorkspace?.()}
							onOpenRecent={(path) => onOpenRecent?.(path)}
							office={officeMode}
							cta={
								workspaceRoot
									? {
											Icon: Plus,
											label: '新建会话',
											onClick: () => onNewSession?.(),
											hint: '或从左侧「会话」列表新建',
										}
									: undefined
							}
						/>
					) : (
						// Stream + changes dock side by side below the title bar — the
						// title bar spans the full width, so the panel can't cover the
						// window controls. The dock's wrapper animates its width so the
						// stream re-flows smoothly instead of jumping.
						<div
							data-chat-drop-surface=""
							className="relative flex min-h-0 min-w-0 flex-1 flex-col
								transition-[flex-basis,margin] duration-300 ease-out"
						>
							<OpenUISession.Provider value={uiSession}>
								<ChatStream
									// Remount per session — scroll position, pin state, landing
									// flag and the windowing shell state are all per-session.
									key={sessionKey}
									view={view}
									bottomPad={composerH + 24}
									composerH={composerH}
									loading={loading}
									onSendBlocked={onSendBlocked}
									sessionKey={sessionKey}
									hasMore={hasMore}
									onLoadOlder={onLoadOlder}
									dockOpen={dockFilesShown}
									dockCount={activeDockCount}
									dockTab={activeDockTab}
									dockAdds={dockAdds}
									dockDels={dockDels}
									onToggleDock={workspaceRoot ? handleToggleDock : undefined}
									jobs={jobsSummary}
									jobsOpen={jobsShown}
									onToggleJobs={workspaceRoot ? handleToggleJobs : undefined}
									subagents={sessionChildren}
									subagentsOpen={subagentsShown}
									onToggleSubagents={
										workspaceRoot ? handleToggleSubagents : undefined
									}
									suppressPills={mentionOpen}
									workspaceRoot={workspaceRoot}
									onOpenWorkspaceFile={handleOpenWorkspaceFile}
								/>
							</OpenUISession.Provider>

							{/* Bottom gradient mask: subtle, soft dissolve behind the floating composer */}
							<div
								style={{ height: composerH + 16 }}
								className="pointer-events-none absolute inset-x-0 bottom-0 z-10
									bg-gradient-to-t
									from-[color-mix(in_srgb,var(--husk-white)_75%,transparent)]
									via-[color-mix(in_srgb,var(--husk-white)_35%,transparent)]
									to-transparent dark:from-[#16161a]/75 dark:via-[#16161a]/35
									dark:to-transparent"
								aria-hidden="true"
							/>

							{/* z-40: above the stream's floating pill row (z-30) — the command
                panel must paint over it, not behind it. */}
							<div
								ref={measureComposer}
								data-terminal-composer
								className="pointer-events-none absolute inset-x-0 bottom-0 z-40"
							>
								<LegacyChangeRecovery
									root={workspaceRoot}
									sessionId={sessionId}
									running={view.streaming}
								/>
								<ComposerBar
									viewLoading={loading}
									onSendBlocked={onSendBlocked}
									view={view}
									hasChanges={changes.length > 0}
									showTodos={!sidebarActivity}
									workspaceRoot={workspaceRoot}
									sessionKey={sessionKey}
									officeMode={officeMode}
									onMentionOpenChange={setMentionOpen}
									onEnsureSession={onEnsureSession}
								/>
							</div>
						</div>
					)}
				</div>
				<SessionDock
					workspaceCovered={workspaceCovered || searchOpen}
					changes={changes}
					workspaceChanges={
						officeMode || !workspaceRoot ? undefined : workspaceChanges
					}
					artifacts={artifacts}
					jobs={view.bgJobs}
					jobsAt={view.bgJobsAt}
					subagents={sessionChildren}
					childRows={childRows}
					root={workspaceRoot}
					session={sessionId}
					fileRequest={activeFileRequest}
					onJobs={writeJobs}
					open={dockVisible}
					snap={dockSnap}
					onOpenWorkspace={onOpenWorkspace}
					officeMode={officeMode}
				/>
			</div>
		</WorkspaceNavigationContext.Provider>
	);
}
