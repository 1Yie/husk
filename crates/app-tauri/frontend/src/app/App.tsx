import {
	startTransition,
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from 'react';
import { streams } from '@/stores/session-stream';
import {
	acknowledgeQueue,
	streamStatus,
	newSession as createNewSession,
	openSession as readSessionView,
	setFastMode,
	setOrch,
	type StreamSnapshot,
} from '@/lib/agent-ipc/sessions';
import { useLayoutStore } from '@/app/layout/layout-store';
import { Toaster } from '@/components/ui/notch-toaster';
import { toast } from '@/lib/toast';

import { TerminalDock } from '@/features/terminal/components/terminal-dock';
import {
	activeViewNow,
	isRunningNow,
	refreshAgentChips,
	restoreInteractions,
	useAgentStore,
	useRunningKeys,
	viewNow,
} from '@/stores/agent-store';
import { useAgentSession } from '@/features/chat/hooks/use-agent-session';
import {
	applyChangesFeed,
	childTranscriptCard,
	viewFromHistory,
	viewFromHistoryChunked,
} from '@/features/chat/hooks/view-from-history';
import { SUMMARY_TOOLS } from '@/features/chat/hooks/apply-event';
import {
	childrenFromFeed,
	type RunningChild,
} from '@/features/chat/hooks/running-children';
import {
	emptyView,
	type ChildSegment,
	type StreamItem,
} from '@/features/chat/hooks/stream-view';
import { loadReset, loadStamp } from '@/lib/load-probe';
import {
	forgetToldFailures,
	markSessionRead,
	setSessionTitles,
} from '@/lib/notifications';
import {
	onOpenOnboarding,
	onOpenSettings,
	type OnboardingStep,
	type SettingsTarget,
} from '@/lib/settings-bus';
import {
	getOnboardingState,
	getWorkspaceInfo,
	setOnboardingState,
	type WorkspaceLinkDraft,
	switchWorkspace,
	leaveOffice,
	removeWorkspace,
	forkSession,
	deleteSession,
	pinSession,
	pinSessionGlobal,
	archiveSession,
	renameSession,
	sessionTitle as readSessionTitle,
	exportSession,
	historyPage,
	setAgentMode,
	setModel,
	setPermissionMode,
	setThinkingLevel,
	changesFeed,
	toolRowsFeed,
	subagentTranscript,
	activeChildren,
	onNotificationClick,
	sidebarRow,
	type WorkspaceInfo,
	type SessionTarget,
} from '@/lib/agent-ipc/index';
import type { ProjectOverview } from '@/types';
import type { SessionRow } from '@/types';
import {
	SessionSidebar,
	type SessionActions,
} from '@/features/chat/components/session-sidebar/index';
import { MainLayout } from '@/app/layout/main-layout/index';
import { ChatPage } from '@/features/chat/pages/chat/index';
import { SettingsPage } from '@/features/settings/pages/index';
import { OnboardingOverlay } from '@/features/onboarding/index';
import type { OnboardingFinishAction } from '@/features/onboarding/step-ready';
import { RawHistoryDialog } from '@/features/chat/components/raw-history-dialog/index';
import {
	CreateWorkspaceDialog,
	type PrimaryDraft,
} from '@/components/linked-roots';
import { getVersion } from '@tauri-apps/api/app';
import { UpdateDialog } from '@/features/update/update-dialog';
import { useStartupUpdateCheck } from '@/features/update/use-update';
import { useUpdateStore } from '@/features/update/update-store';
import { WhatsNewDialog } from '@/features/whats-new/whats-new-dialog';
import { writeLastSeenVersion } from '@/features/whats-new/storage';
import { WorkspaceLoadingVeil } from '@/features/chat/components/workspace-loading-veil/index';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from '@/components/ui/dialog';
import { WindowResizeEdges } from '@/components/window-resize-edges';

/** Whether `e.target` is a native-editing surface that keeps its browser
 * context menu (cut/copy/paste/select-all). Text areas and inputs rely on
 * it — Radix menus can't replicate IME/spellcheck entries there. */
function isEditableTarget(e: Event): boolean {
	const el = e.target as HTMLElement | null;
	if (!el || typeof el.closest !== 'function') return false;
	return Boolean(
		el.closest("input, textarea, [contenteditable=true], [contenteditable='']")
	);
}

/** Global chrome policy for the packaged shell:
 *  - right-click belongs to app menus (sidebar rows, chat stream); the
 *    native webview menu is suppressed everywhere except editable fields
 *  - devtools shortcuts are dead keys in production builds UNLESS the
 *    user opted in via `~/.config/husk/settings.toml` `devtools = true`
 *    (read once into `window.__huskDevToolsEnabled` by `frame-probe.ts`'s
 *    sibling bootstrap in `main.tsx`).
 * Dev (`vite dev`) keeps both for debugging. */
function useAppChromeGuards() {
	useEffect(() => {
		const onContextMenu = (e: MouseEvent) => {
			// Dev keeps the native webview menu — right-click inspect is the
			// debugger's front door on WebKitGTK.
			if (import.meta.env.DEV) return;
			// Radix ContextMenuTrigger calls preventDefault itself; letting the
			// event through to a trigger is what opens our custom menu.
			// Order matters: our own triggers win even on editable surfaces (the
			// composer textarea is one), so right-clicking the input opens the app
			// menu instead of doubling up with the native one.
			const el = e.target as HTMLElement | null;
			if (el?.closest?.('[data-allow-contextmenu]')) return;
			if (isEditableTarget(e)) return;
			// Radix context-menu triggers are inside our own menu surfaces —
			// the trigger fires the React handler, then this capture-phase
			// listener would still see the event. Distinguish by what the
			// trigger rendered: a `data-state` attribute exists on the trigger
			// element once Radix wires it, but simplest reliable check is our
			// own opt-in marker applied by ContextMenuTrigger's wrapper.
			e.preventDefault();
		};
		const onKeyDown = (e: KeyboardEvent) => {
			if (import.meta.env.DEV) return;
			const k = e.key;
			const mod = e.ctrlKey || e.metaKey;
			// F12 · Ctrl/Cmd+Shift+I/J/C/K · Cmd/Ctrl+Alt+I/J/C (mac) · Ctrl+U.
			// Opt-in via `window.__huskDevToolsEnabled` (set by the dev-config
			// bootstrap in main.tsx) lets a packaged build open devtools for
			// debugging without rebuilding.
			const devtoolsEnabled =
				(window as { __huskDevToolsEnabled?: boolean })
					.__huskDevToolsEnabled === true;
			const devtools =
				k === 'F12' ||
				(mod &&
					e.shiftKey &&
					['i', 'I', 'j', 'J', 'c', 'C', 'k', 'K'].includes(k)) ||
				(mod && e.altKey && ['i', 'I', 'j', 'J', 'c', 'C'].includes(k)) ||
				(e.ctrlKey && (k === 'u' || k === 'U'));
			if (devtools && !devtoolsEnabled) e.preventDefault();
		};
		document.addEventListener('contextmenu', onContextMenu, true);
		document.addEventListener('keydown', onKeyDown, true);
		return () => {
			document.removeEventListener('contextmenu', onContextMenu, true);
			document.removeEventListener('keydown', onKeyDown, true);
		};
	}, []);
}

/** Fetch and fold the transcript of every finished delegated child in a rebuilt
 *  page — the child's own stream was live-only, so a reopened session has just
 *  its report. A few at a time; a child whose history is gone simply keeps its
 *  report, and the store action no-ops if its card is no longer loaded. */
async function hydrateChildTranscripts(
	root: string,
	id: number,
	items: readonly StreamItem[],
	apply: (
		root: string,
		id: number,
		childId: number,
		segments: ChildSegment[],
		rows: StreamItem[]
	) => void
) {
	// One fetch per child — a parallel delegation draws one card each, and a
	// second `delegate` in the same page cannot reuse the first's transcript.
	const cards = new Map<number, string>();
	for (const it of items) {
		if (it.kind !== 'tool' || it.parent !== 'delegate' || it.childId == null)
			continue;
		if (it.content === undefined || it.transcriptLoaded) continue;
		cards.set(it.childId, it.name);
	}
	const pending = [...cards];
	for (let i = 0; i < pending.length; i += 8) {
		await Promise.allSettled(
			pending.slice(i, i + 8).map(async ([childId, label]) => {
				const { messages } = await subagentTranscript(root, id, childId);
				if (messages.length === 0) return;
				const { segments, rows } = childTranscriptCard(
					messages,
					label,
					childId
				);
				apply(root, id, childId, segments, rows);
			})
		);
	}
}

/** Fetch the body a still-running child has so far and fold it onto the card
 *  the reload seeded. The card stays OPEN: this is a head start on a turn that
 *  is still streaming, so the live events keep appending to what lands here. */
async function hydrateRunningChildTranscripts(
	root: string,
	id: number,
	children: readonly RunningChild[],
	apply: (
		root: string,
		id: number,
		childId: number,
		segments: ChildSegment[],
		rows: StreamItem[],
		opts?: { keepRunning?: boolean }
	) => void
) {
	await Promise.allSettled(
		children.map(async (child) => {
			const { messages } = await subagentTranscript(root, id, child.childId);
			if (messages.length === 0) return;
			const { segments, rows } = childTranscriptCard(
				messages,
				child.name,
				child.childId
			);
			apply(root, id, child.childId, segments, rows, { keepRunning: true });
		})
	);
}

export function App() {
	useAppChromeGuards();
	const [workspace, setWorkspace] = useState<WorkspaceInfo>({
		root: '',
		name: '',
		recents: [],
	});
	useEffect(() => {
		if (workspace.storage_warning) {
			toast.warning('当前会话不会保存到磁盘', {
				id: 'session-storage-warning',
				description: workspace.storage_warning,
				duration: 0,
			});
		}
	}, [workspace.storage_warning]);
	// One selector per field: the actions are stable references, so only a real
	// change in `activeId` re-renders this shell — and `useRunningKeys` keeps its
	// identity while the same sessions run, so a streaming turn never does.
	const activeId = useAgentStore((s) => s.activeId);
	const conflict = useAgentStore(
		(s) => s.views.get(`${s.workspaceRoot}:${s.activeId}`)?.historyConflict
	);
	const interrupted = useAgentStore(
		(s) => s.views.get(`${s.workspaceRoot}:${s.activeId}`)?.interrupted
	);
	const setActiveId = useAgentStore((s) => s.setActiveId);
	const loadView = useAgentStore((s) => s.loadView);
	const prependItems = useAgentStore((s) => s.prependItems);
	const dropView = useAgentStore((s) => s.dropView);
	const dropWorkspaceViews = useAgentStore((s) => s.dropWorkspaceViews);
	const applyChildTranscript = useAgentStore((s) => s.applyChildTranscript);
	const seedRunningChildren = useAgentStore((s) => s.seedRunningChildren);
	const runningKeys = useRunningKeys();

	// The store keys every view by `root:id`, and it is the only place the active
	// view is resolved from (`useActiveView`, `activeViewNow`). Keeping its root
	// in sync with the workspace this shell is showing is therefore mandatory —
	// without it every lookup misses and the stream renders empty.
	useLayoutEffect(() => {
		useAgentStore.getState().setWorkspaceRoot(workspace.root);
	}, [workspace.root]);

	// `handleLoadOlder` and the rail's placeholder seek loop keep running through
	// closures captured at an earlier render; reading `historyStart` off a
	// stale view re-fetches the SAME page and duplicates it (→ duplicate `hi`
	// → several black marks in the rail). The store is read AT CALL TIME — the
	// ref this used to need is exactly what `activeViewNow()` returns.
	const {
		projects,
		sessions,
		loaded: sessionsLoaded,
		error: sidebarError,
		refresh,
		invalidate,
		openSession,
		recents: sidebarRecents,
		active: sidebarActive,
		paging,
	} = useAgentSession();
	// The notification center names sessions in the bell AND in desktop toasts,
	// which fire outside any render — it keeps its own copy of the titles.
	useEffect(
		() =>
			setSessionTitles(
				projects.map((p) => ({
					...p,
					sessions: [
						...new Map(
							[
								...sidebarRecents
									.filter((e) => e.root === p.root)
									.map((e) => e.row),
								...p.sessions,
							].map((r) => [r.id, r])
						).values(),
					],
				})),
				true
			),
		[projects, sidebarRecents]
	);
	// True while a session/workspace switch is fetching history + rebuilding
	// the view — the stream renders a skeleton instead of a stale/empty pane.
	// Starts true: before the boot load raises it, an unloaded view would paint
	// the empty-greeting (a greeting flash) for a session that does have turns.
	const [viewLoading, setViewLoading] = useState(true);
	// True after clicking「新建会话」and before the first prompt is sent —
	// the real backend session is created lazily on send.
	const [draftSession, setDraftSession] = useState(false);
	// The full-layout switch veil — only workspace/session switches raise it.
	// Delete, fork and boot keep their in-pane skeleton (boot already has the
	// home splash), so a small action never blanks the whole window.
	const [switchVeil, setSwitchVeil] = useState(false);
	// Drop the loading veil only AFTER the mounted tree has committed and
	// painted — session loads full-mount every turn in one synchronous
	// commit, and if the veil lifts inside that same commit the app shows
	// a frozen half-frame instead of "loading → ready". Two rAFs carries
	// the flag past the next paint boundary.
	const navigation = useRef({
		seq: 0,
		tail: Promise.resolve(),
		hostRoot: undefined as string | undefined,
	});
	const releaseLoading = useCallback(() => {
		const seq = navigation.current.seq;
		refreshAgentChips();
		requestAnimationFrame(() =>
			// The reveal commit mounts the real turn tree (Streamdown/Streamdown
			// blocks) —
			// a transition keeps its render interruptible so the page never
			// goes dead to clicks while a long session opens.
			requestAnimationFrame(() =>
				startTransition(() => {
					if (seq !== navigation.current.seq) return;
					setViewLoading(false);
					setSwitchVeil(false);
				})
			)
		);
	}, []);

	/** Fold the returned page + mount it, then lift the veil after the
	 * commit has painted. */
	const mountLoadedView = useCallback(
		async (
			root: string,
			id: number,
			r: {
				history: Parameters<typeof viewFromHistory>[0];
				history_total?: number;
				turn_total?: number;
				turn_offset?: number;
				run_total?: number;
				task_total?: number;
				usage?: Parameters<typeof viewFromHistory>[1];
				queued_prompts?: string[];
			} & StreamSnapshot,
			seq = navigation.current.seq,
			recovering = false
		) => {
			// A subagent still running when the webview reloaded lost every event
			// that drew its card, and history keeps no row for a child that has not
			// reported — the kernel's live registry is the only description left.
			// Read before the fold: a `delegate` call history never answered is an
			// interrupted child only when nothing is still running.
			const revision = viewNow(root, id)?.interactionRevision ?? 0;
			const live = await activeChildren(root, id).catch(() => ({
				children: [],
				approvals: [],
			}));
			const liveChildIds = new Set(live.children.map((c) => c.child_id));
			const running =
				live.children.length > 0 ||
				('parent_approval' in live && !!live.parent_approval) ||
				('question' in live && !!live.question) ||
				(r.stream?.running ?? isRunningNow(root, id));
			// The changes panel is a session-level summary, not a page-level one: the
			// mounted page is only the newest slice, so the file list is rebuilt from
			// the whole log — in parallel, and a failure keeps the page-derived list
			// rather than showing an empty panel. A page that already holds the whole
			// log has nothing to add, and the feed re-reads the full journal.
			const paged = (r.history_total ?? r.history.length) > r.history.length;
			// Global baseIndex — items[0] sits at historyStart in the full log, so
			// hi = historyStart + i. baseIndex=0 collided with real page indices →
			// duplicate t{hi} turn/mark ids (multiple active rail marks + key remount
			// churn).
			const historyStart =
				(r.history_total ?? r.history.length) - r.history.length;
			const [folded, feed, childRows] = await Promise.all([
				viewFromHistoryChunked(r.history, r.usage, historyStart, {
					dangling: !running,
					liveChildIds,
				}),
				paged
					? changesFeed({ root, id }, SUMMARY_TOOLS).catch(() => null)
					: null,
				// The 子代理 sidebar is a session-level list, and the page is only the
				// newest slice: asked even when the page holds the whole log, because a
				// child's `delegate` row and the `answer_child` that settles it can land
				// on either side of the boundary. A failed read just leaves the list to
				// the mounted page.
				toolRowsFeed(
					id,
					['delegate', 'answer_child', 'subagent_notice'],
					root
				).catch(() => null),
			]);
			if (feed) applyChangesFeed(folded, feed.rows);
			if (childRows)
				folded.feedChildren = childrenFromFeed(childRows.rows, liveChildIds);
			// Cold view rebuild — the parked queue is session state persisted in
			// SessionMeta; seed it so the composer shows the same rows the actor
			// still holds (live updates continue via QueuedPrompts events).
			folded.queuedPrompts = r.queued_prompts ?? [];
			folded.queueRevision = r.queue_revision;
			folded.historyRevision = r.revision;
			folded.instance = r.stream?.instance;
			folded.interrupted = r.interrupted;
			folded.historyConflict = r.stream?.conflict;
			loadStamp('fold');
			if (seq !== navigation.current.seq) return;
			const key = `${root}:${id}`;
			const before = viewNow(root, id);
			const status = r.stream;
			const replace =
				!!status &&
				!status.running &&
				!status.conflict &&
				(recovering ||
					before?.historyConflict ||
					(before?.instance != null && before.instance !== status.instance) ||
					(before?.historyRevision != null &&
						before.historyRevision !== r.revision) ||
					(before?.queueRevision ?? 0) !== (r.queue_revision ?? 0) ||
					before?.interrupted?.id !== r.interrupted?.id ||
					streams.missing(key, status));
			if (status && streams.newer(key, status) && (recovering || replace)) {
				if (!recovering) releaseLoading();
				return;
			}
			if (status && !status.running && !status.conflict)
				streams.snapshot(key, status);
			if (replace) folded.interactionRevision = revision;
			loadView(
				root,
				id,
				folded,
				{
					historyStart,
					historyTotal: r.history_total,
					turnTotal: r.turn_total,
					turnOffset: r.turn_offset,
					runTotal: r.run_total,
					taskTotal: r.task_total,
				},
				replace
			);
			const currentRevision = viewNow(root, id)?.interactionRevision ?? 0;
			if (revision === currentRevision)
				restoreInteractions(root, id, revision, live);
			else {
				// A card was answered or replaced while history was folding.
				// Re-read once without blocking the first paint.
				void activeChildren(root, id)
					.then((fresh) => {
						if (seq === navigation.current.seq)
							restoreInteractions(root, id, currentRevision, fresh);
					})
					.catch(() => {});
			}
			releaseLoading();
			// A delegated child's own stream was live-only: the rebuilt page carries
			// its report, and its body arrives from the kernel afterwards. Off the
			// veil — the page never waits on it.
			void hydrateChildTranscripts(
				root,
				id,
				folded.items,
				applyChildTranscript
			);
			// The cards the reload lost, redrawn from the live registry — a running
			// child also brings back its 子代理 dock entry. Nothing to seed when the
			// view was dropped by a switch in the meantime.
			if (live.children.length > 0 && viewNow(root, id)) {
				const seeded = live.children.map((c) => ({
					childId: c.child_id,
					background: c.background,
					name: c.label,
					task: c.task,
					waiting: c.waiting ?? undefined,
				}));
				seedRunningChildren(root, id, seeded);
				void hydrateRunningChildTranscripts(
					root,
					id,
					seeded,
					applyChildTranscript
				);
			}
		},
		[applyChildTranscript, loadView, releaseLoading, seedRunningChildren]
	);

	// Non-null while the delete confirmation dialog is open — holds the row
	// snapshot taken at click time so the dialog still shows the right title
	// even if the session list refreshes in between.
	type Confirmation = SessionTarget & { title: string; seq: number };
	const [pendingDelete, setPendingDelete] = useState<Confirmation | null>(null);
	// Same pattern for the fork confirmation — duplicating a session's
	// history is additive but irreversible, so it confirms first.
	const [pendingFork, setPendingFork] = useState<Confirmation | null>(null);
	const [pendingRemoveWs, setPendingRemoveWs] = useState<
		(ProjectOverview & { running?: boolean; seq: number }) | null
	>(null);
	// Rename dialog — the row being renamed (with its workspace) + the draft.
	const [pendingRename, setPendingRename] = useState<{
		root: string;
		row: SessionRow;
		seq: number;
	} | null>(null);
	// Archive confirmation — the row being archived and its workspace.
	const [pendingArchive, setPendingArchive] = useState<{
		root: string;
		row: SessionRow;
		seq: number;
	} | null>(null);
	const [renameDraft, setRenameDraft] = useState('');
	// Settings is an overlay layer, not a page swap — the workspace stays
	// mounted underneath, so closing it costs nothing (the old takeover
	// unmounted ChatPage and remounted the whole stream on return).
	const [settingsOpen, setSettingsOpen] = useState(false);
	// Which page the next open lands on — a `/skills` style command asks for a
	// specific one; the sidebar gear always starts at 常规.
	const [settingsPage, setSettingsPage] = useState<SettingsTarget>('general');
	// Initial onboarding overlay — auto-opens once on genuinely fresh installs
	// (no config, no workspaces, pending status), and can be re-opened manually
	// from About settings or the unconfigured Welcome banner.
	const [onboardingOpen, setOnboardingOpen] = useState(false);
	const [onboardingStep, setOnboardingStep] = useState<OnboardingStep>(0);
	const [onboardingManual, setOnboardingManual] = useState(false);
	const [onboardingShouldShow, setOnboardingShouldShow] = useState(false);
	const onboardingAutoOpened = useRef(false);
	useEffect(
		() =>
			onOpenSettings((page) => {
				setOnboardingOpen(false);
				setSettingsPage(page);
				setSettingsOpen(true);
			}),
		[]
	);
	useEffect(
		() =>
			onOpenOnboarding((step) => {
				setSettingsOpen(false);
				setOnboardingStep(step);
				setOnboardingManual(true);
				setOnboardingOpen(true);
			}),
		[]
	);
	// Changes/artifacts sidebar: open state, active tab and width all live in
	// `useDockStore` (see `features/chat/components/dock/state.ts`) — the page
	// reads it directly, so there is nothing to lift into the shell. The veil
	// and settings layers still sit above it here.
	const updateOpen = useUpdateStore((s) => s.open);
	// Silent startup update check — starts only once the sessions are on screen,
	// so the network call never competes with first load or onboarding.
	useStartupUpdateCheck(sessionsLoaded && !onboardingOpen);
	// The trace dialog owns its paged reads.
	const [rawOpen, setRawOpen] = useState(false);
	const handleShowRaw = useCallback(() => {
		// An empty root means workspace info has not loaded; the backend
		// would reject it as a workspace switch.
		if (!activeId || !workspace.root) return;
		setRawOpen(true);
	}, [activeId, workspace.root]);

	// Hold the skeleton until boot resume resolves — no empty-pane flash.
	// Single startup `workspace_info` read populates both the active workspace
	// (when no user navigation beat it) and the welcome fallback `recents`.
	const [wsReady, setWsReady] = useState(false);
	useEffect(() => {
		void getWorkspaceInfo()
			.then((ws) => {
				if (!ws) return;
				if (navigation.current.seq === 0) {
					setWorkspace(ws);
				} else {
					setWorkspace((prev) => ({ ...prev, recents: ws.recents }));
				}
				setWsReady(true);
			})
			.catch((e) => {
				console.error('workspace_info failed:', e);
				setWsReady(true);
			});
		void getOnboardingState()
			.then((state) => {
				if (state?.should_show) setOnboardingShouldShow(true);
			})
			.catch(() => {});
	}, []);
	useEffect(() => {
		if (
			!wsReady ||
			!onboardingShouldShow ||
			onboardingAutoOpened.current ||
			settingsOpen
		)
			return;
		onboardingAutoOpened.current = true;
		setOnboardingManual(false);
		setOnboardingStep(0);
		setOnboardingOpen(true);
	}, [wsReady, onboardingShouldShow, settingsOpen]);

	// The manager has one active workspace. Order the mutating calls as well
	// as their UI commits: dropping a late reply cannot undo a host switch.
	const [workspaceSetup, setWorkspaceSetup] = useState<boolean | PrimaryDraft>(
		false
	);
	const navigate = (request: {
		root: string | null;
		id?: number;
		veil?: boolean;
		mutation?: 'delete' | 'fork';
		discardConflict?: boolean;
		confirmation?: Confirmation;
		boot?: boolean;
		links?: WorkspaceLinkDraft;
	}) => {
		const nav = navigation.current;
		const target = request.confirmation;
		if (
			target &&
			(target.seq !== nav.seq ||
				target.root !== useAgentStore.getState().workspaceRoot)
		)
			return Promise.resolve();
		const seq = ++nav.seq;
		setDraftSession(false);
		setPendingDelete(null);
		setPendingFork(null);
		setPendingArchive(null);
		setPendingRename(null);
		setPendingRemoveWs(null);
		const current = () => seq === nav.seq;
		bootLoaded.current = true;
		invalidate();
		const isDeletingOther =
			request.mutation === 'delete' &&
			target != null &&
			target.id !== useAgentStore.getState().activeId;
		if (!isDeletingOther) {
			setViewLoading(true);
			setSwitchVeil(!!request.veil);
		}
		const run = async () => {
			if (!current()) return;
			const { workspaceRoot: previousRoot, activeId: previousId } =
				useAgentStore.getState();
			const root = nav.hostRoot ?? previousRoot;
			try {
				if (target) {
					if (root !== target.root)
						throw new Error('工作区已切换，请重新选择会话');
					const result =
						request.mutation === 'delete'
							? await deleteSession(target)
							: await forkSession(target);
					if ('deleted' in result) {
						if (result.deleted !== target.id)
							throw new Error('删除结果与目标会话不符');
						dropView(target.root, target.id);
						forgetToldFailures(target.root, target.id);
						for (const warning of result.warnings) toast.error(warning);
					}
					if (!current()) return;
					void refresh({ force: true });
					if (request.mutation === 'fork' && previousId !== result.active)
						evictDiscarded(previousRoot, previousId);
					if (request.mutation === 'delete' && result.active === previousId) {
						if (!isDeletingOther) releaseLoading();
						return;
					}
					setActiveId(result.active);
					if ('view_failed' in result && result.view_failed) {
						releaseLoading();
						return;
					}
					if (result.active > 0)
						await mountLoadedView(target.root, result.active, result, seq);
					else releaseLoading();
					return;
				}
				if (request.root === null) {
					await leaveOffice();
					nav.hostRoot = '';
					if (!current()) return;
					const ws = await getWorkspaceInfo();
					if (!current()) return;
					nav.hostRoot = undefined;
					useAgentStore.setState({
						workspaceRoot: ws.root,
						activeId: ws.active ?? 0,
					});
					setWorkspace(ws);
					await refresh({ force: true });
					if (current()) releaseLoading();
					return;
				}
				const switched =
					request.links || (request.root && request.root !== root)
						? await switchWorkspace(request.root, request.links)
						: null;
				if (switched) nav.hostRoot = switched.root;
				if (!current()) return;
				if (request.links) setWorkspaceSetup(false);
				const selected = switched?.root ?? root;
				const id = request.id;
				const result =
					id !== undefined
						? request.discardConflict
							? await readSessionView(selected, id, 'reload_conflict')
							: await openSession(selected, id)
						: switched;
				if (!current()) return;
				if (!result || (id !== undefined && result.active !== id)) {
					throw new Error('未能打开所选会话');
				}
				if (id !== undefined && !request.boot) {
					loadStamp('ipc:openSession');
					markSessionRead(selected, id);
				}
				if (previousRoot !== selected || previousId !== result.active) {
					evictDiscarded(previousRoot, previousId);
				}
				nav.hostRoot = undefined;
				useAgentStore.setState({
					workspaceRoot: selected,
					activeId: result.active,
				});
				if (selected !== previousRoot || switched) {
					setWorkspace((prev) => ({
						...prev,
						root: selected,
						name: switched?.name ?? prev.name,
						is_office: undefined,
					}));
					void getWorkspaceInfo()
						.then((ws) => {
							if (current() && ws.root === selected) setWorkspace(ws);
						})
						.catch((e) => console.error('workspace_info failed:', e));
				}
				if (switched && id === undefined) void refresh({ force: true });
				if (result.active > 0)
					await mountLoadedView(selected, result.active, result, seq);
				else releaseLoading();
			} catch (e) {
				if (target) {
					if (current()) {
						void refresh();
						toast.error(String(e));
						if (!isDeletingOther) releaseLoading();
					}
					return;
				}
				// Opening a conversation can fail after switching the workspace.
				// Read both fields from one locked snapshot before enabling input.
				const ws = await getWorkspaceInfo().catch(() => null);
				nav.hostRoot = ws?.root;
				if (!current()) return;
				if (ws) setWorkspace(ws);
				useAgentStore.setState({
					workspaceRoot: ws?.root ?? previousRoot,
					activeId: ws?.active ?? 0,
				});
				void refresh({ force: true });
				toast.error(request.links ? String(e) : `切换会话失败：${e}`);
				releaseLoading();
			}
		};
		nav.tail = nav.tail.then(run, run);
		return nav.tail;
	};

	// Recover only the selected stream. Never restart an actor as a side effect
	// of polling, or replace an in-flight draft with a partial checkpoint.
	useEffect(() => {
		const root = workspace.root,
			id = activeId;
		if (!root || !id || viewLoading) return;
		const key = `${root}:${id}`;
		let disposed = false,
			busy = false;
		const check = async () => {
			if (disposed || busy || document.hidden) return;
			busy = true;
			const seq = navigation.current.seq;
			const current = () => !disposed && seq === navigation.current.seq;
			try {
				const snapshot = await streamStatus(root, id);
				const status = snapshot?.stream;
				if (!current() || !status || streams.newer(key, status)) return;
				const view = viewNow(root, id);
				if (!view) return;
				if (status.conflict) {
					if (!view.historyConflict)
						useAgentStore.setState((s) => ({
							views: new Map(s.views).set(key, {
								...view,
								historyConflict: true,
							}),
						}));
					return;
				}
				const missing = streams.missing(key, status);
				if (status.running) {
					if (missing) {
						const revision = view.interactionRevision ?? 0;
						const live = await activeChildren(root, id);
						if (current()) restoreInteractions(root, id, revision, live);
					}
					return;
				}
				if (
					!missing &&
					!isRunningNow(root, id) &&
					(snapshot.queue_revision ?? 0) === (view.queueRevision ?? 0) &&
					snapshot.interrupted?.id === view.interrupted?.id &&
					(!view.instance || view.instance === status.instance)
				)
					return;
				const page = await readSessionView(root, id, 'recover_view');
				if (
					!current() ||
					!page.stream ||
					page.stream.running ||
					page.stream.conflict
				)
					return;
				await mountLoadedView(root, id, page, seq, true);
				if (current()) refreshAgentChips();
			} catch (error) {
				if (current()) console.warn('Session refresh failed', error);
			} finally {
				busy = false;
			}
		};
		const gap = (e: Event) => {
			if ((e as CustomEvent).detail === key) void check();
		};
		const interval = window.setInterval(check, 15000);
		window.addEventListener('focus', check);
		window.addEventListener('husk:stream-gap', gap);
		return () => {
			disposed = true;
			window.clearInterval(interval);
			window.removeEventListener('focus', check);
			window.removeEventListener('husk:stream-gap', gap);
		};
	}, [workspace.root, activeId, viewLoading, mountLoadedView]);

	const handlePickWorkspace = () => setWorkspaceSetup(true);
	const handleSwitchWorkspace = (path: string, { veil = false } = {}) => {
		if (!path || (path === workspace.root && !viewLoading)) return;
		return navigate({ root: path, veil });
	};
	const handleOnboardingSkip = useCallback(() => {
		setOnboardingOpen(false);
		setOnboardingShouldShow(false);
		if (!onboardingManual) {
			void setOnboardingState('skipped').catch(() => {});
			void getVersion()
				.then(writeLastSeenVersion)
				.catch(() => {});
		}
	}, [onboardingManual]);
	const handleOnboardingFinish = (action: OnboardingFinishAction) => {
		setOnboardingOpen(false);
		setOnboardingShouldShow(false);
		void setOnboardingState('completed').catch(() => {});
		if (!onboardingManual) {
			void getVersion()
				.then(writeLastSeenVersion)
				.catch(() => {});
		}
		if (action === 'workspace') {
			setWorkspaceSetup(true);
		} else if (action === 'office' && workspace.office_root) {
			void handleSwitchWorkspace(workspace.office_root, { veil: true });
		}
	};
	const handleSwitchMode = (path: string | null) =>
		path === null
			? navigate({ root: null, veil: true })
			: handleSwitchWorkspace(path, { veil: true });
	const handleOpenSession = (root: string, id: number) => {
		loadReset();
		return navigate({ root, id });
	};

	// A clicked desktop notification lands here once the shell has raised the
	// window — the same way in as the bell row. Through a ref: the listener is
	// installed once the workspace is ready; the ref follows later switches.
	const openSessionRef = useRef(handleOpenSession);
	openSessionRef.current = handleOpenSession;
	const bootLoaded = useRef(false);
	const bootSessionLoad = useRef<Promise<unknown>>(Promise.resolve());
	useEffect(() => {
		if (!wsReady || !sessionsLoaded) return;
		const controller = new AbortController();
		void onNotificationClick(async ({ root, session }) => {
			// A late startup response must not replace the clicked conversation.
			bootLoaded.current = true;
			await bootSessionLoad.current;
			if (controller.signal.aborted)
				throw new Error('notification navigation cancelled');
			await openSessionRef.current(root, session);
		}, controller.signal).catch((e) => {
			if (!controller.signal.aborted) toast.error(String(e));
		});
		return () => controller.abort();
	}, [wsReady, sessionsLoaded]);

	const handleNewSession = useCallback(() => {
		if (!workspace.root) return Promise.resolve();
		const nav = navigation.current;
		nav.seq++;
		setPendingDelete(null);
		setPendingFork(null);
		setPendingArchive(null);
		setPendingRename(null);
		setPendingRemoveWs(null);
		bootLoaded.current = true;
		setDraftSession(true);
		setViewLoading(false);
		setSwitchVeil(false);
		setActiveId(0);
		return Promise.resolve();
	}, [workspace.root, setActiveId]);

	const handleEnsureSession = useCallback(
		(
			draft: import('@/features/chat/components/composer-bar').DraftSessionSettings
		) => {
			const root = workspace.root;
			if (!root) return Promise.resolve(null);
			const nav = navigation.current;
			const seq = ++nav.seq;
			const current = () => seq === nav.seq;
			let created: number | null = null;
			const run = async () => {
				if (!current()) return;
				const id = await createNewSession(root);
				if (!current()) return;
				const target = { root, id };
				const apply = (p: Promise<unknown>) =>
					p.catch((e) => toast.error(`应用会话设置失败：${String(e)}`));
				if (draft.provider && draft.model)
					await apply(setModel(target, draft.provider, draft.model));
				if (draft.thinkingLevel)
					await apply(setThinkingLevel(target, draft.thinkingLevel));
				if (draft.permissionMode)
					await apply(setPermissionMode(target, draft.permissionMode));
				if (draft.agentMode) await apply(setAgentMode(target, draft.agentMode));
				if (draft.fastMode) await apply(setFastMode(draft.fastMode, id, root));
				if (draft.orch === 'on') await apply(setOrch('on', id, root));
				if (!current()) return;
				loadView(root, id, emptyView(), { historyStart: 0 });
				useAgentStore.setState({ workspaceRoot: root, activeId: id });
				setDraftSession(false);
				setViewLoading(false);
				void refresh({ force: true });
				created = id;
			};
			nav.tail = nav.tail.then(run, run);
			return nav.tail.then(() => created);
		},
		[workspace.root, loadView, refresh]
	);

	// Leaving an empty session discards it on the backend. Its cached view must
	// go too, or a later mount of that key would resurface the dropped session.
	// An unloaded row is not a deleted session. Check that single identity in
	// its own workspace instead of treating a paged project as a complete list.
	const evictDiscarded = (root: string, id: number) => {
		if (!id || !root) return;
		void sidebarRow(root, id)
			.then(({ known_project, row }) => {
				if (!known_project || row) return;
				dropView(root, id);
				forgetToldFailures(root, id);
			})
			.catch(() => {}); // Failure is not evidence of deletion.
	};

	/** Older-history page — the stream's scroll-top trigger calls this;
	 * folds the slice with a `baseIndex` so every item carries its global
	 * `hi` and turn keys stay stable across prepends. */
	const handleLoadOlder = useCallback(async () => {
		if (!workspace.root || !activeId) return false;
		const seq = navigation.current.seq;
		const current = () => {
			const state = useAgentStore.getState();
			return (
				seq === navigation.current.seq &&
				state.workspaceRoot === workspace.root &&
				state.activeId === activeId
			);
		};
		if (!current()) return false;
		// Read through the ref — this callback is re-invoked by the seek
		// loop and by scroll events while older closure copies are still
		// alive; the render-captured `active` would hand every call the
		// same stale `before`.
		const start = activeViewNow().historyStart ?? 0;
		if (start <= 0) return false;
		const r = await historyPage(
			{ root: workspace.root, id: activeId },
			start
		).catch((error) => {
			if (current()) toast.error(String(error));
			return null;
		});
		if (!current() || !r?.history.length) return false;
		const folded = await viewFromHistoryChunked(
			r.history,
			undefined,
			start - r.history.length
		);
		// The prepend commit mounts the whole new page in one commit (the
		// scroll-restore needs real heights) — a transition keeps its render
		// interruptible so the stream stays clickable while it lands.
		if (!current() || activeViewNow().historyStart !== start) return false;
		startTransition(() =>
			prependItems(
				workspace.root,
				activeId,
				folded.items,
				start - r.history.length,
				r.turn_offset
			)
		);
		return true;
	}, [workspace.root, activeId, prependItems]);

	// First-load: the kernel resumed the most recent session at boot, but
	// the webview only sees *new* events — rebuild the stream from the
	// persisted snapshot so the resumed session isn't blank. `openSession`
	// is idempotent for a live actor; it only re-reads the store here.
	useEffect(() => {
		if (bootLoaded.current) return;
		// Only a successful summary can declare no active session. A local pointer
		// may already belong to a user-initiated new/open; never replace it with a
		// short-lived older summary, or confuse a failed/unresolved read with empty.
		if (!sessionsLoaded || sidebarError || activeId) return;
		if (!sidebarActive) {
			// Archived rows are still selectable in the sidebar, but there is no
			// conversation to resume/send to. Resolve boot and show the welcome CTA.
			bootLoaded.current = true;
			releaseLoading();
			return;
		}
		const current = sidebarActive.row; // May be outside page 1, even archived.
		// The canonical root from the project tree — `workspace.root` state may
		// still be empty this early in the boot sequence. Wait for it: the view is
		// filed under `root:id`, and if the reader's root differs (even empty) the
		// pane resolves to an empty view and flashes the greeting before the real
		// history lands. This effect re-runs when the root arrives.
		const currentRoot =
			workspace.root || projects.find((p) => p.current)?.root || '';
		if (!currentRoot) return;
		bootLoaded.current = true;
		bootSessionLoad.current = navigate({
			root: currentRoot,
			id: current.id,
			boot: true,
		});
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [
		sessions,
		sidebarActive,
		workspace.root,
		projects,
		sessionsLoaded,
		sidebarError,
		activeId,
		releaseLoading,
	]);

	const activeSession = draftSession
		? undefined
		: sessions.find((s) => (activeId ? s.id === activeId : s.active));
	const sessionTitle = draftSession
		? '新会话'
		: !activeSession
			? '' // zero sessions: no phantom "新会话" in the title bar
			: activeSession?.title === 'new session' || !activeSession?.title
				? '新会话'
				: activeSession.title;
	const pendingDeleteTitle = !pendingDelete
		? ''
		: pendingDelete.title === 'new session' || !pendingDelete.title
			? '新会话'
			: pendingDelete.title;
	const pendingArchiveTitle = !pendingArchive
		? ''
		: pendingArchive.row.title === 'new session' || !pendingArchive.row.title
			? '新会话'
			: pendingArchive.row.title;
	const pendingForkTitle = !pendingFork
		? ''
		: pendingFork.title === 'new session' || !pendingFork.title
			? '新会话'
			: pendingFork.title;

	// Removing a project always confirms — the copy says what happens to its
	// records, and warns louder when a running task would be interrupted.
	const requestRemoveWorkspace = (p: ProjectOverview) =>
		setPendingRemoveWs({ ...p, seq: navigation.current.seq });

	// Serialize workspace removal through the same `navigation` queue as
	// switches/opens so a slow `remove_workspace` or `getWorkspaceInfo` can
	// never overwrite a newer navigation.
	const doRemoveWorkspace = (target: { root: string; seq: number }) => {
		const nav = navigation.current;
		if (target.seq !== nav.seq) return Promise.resolve();
		const seq = ++nav.seq;
		const current = () => seq === nav.seq;
		invalidate();
		const run = async () => {
			if (!current()) return;
			const res = await removeWorkspace(target.root).catch((e) => {
				toast.error(`移除项目失败：${String(e)}`);
				return null;
			});
			if (res) dropWorkspaceViews(target.root);
			if (!current()) return;
			void refresh({ force: true });
			if (res?.removed_active) {
				setDraftSession(false);
				nav.hostRoot = undefined;
				useAgentStore.setState({ workspaceRoot: '', activeId: 0 });
			}
			const ws = await getWorkspaceInfo().catch(() => null);
			if (!current()) return;
			if (ws) setWorkspace(ws);
		};
		nav.tail = nav.tail.then(run, run);
		return nav.tail;
	};

	// Meta edits: run, then re-read the tree; failures still recover the
	// invalidated sidebar instead of leaving it suspended until the next poll.
	const editSession = (op: Promise<unknown>) => {
		invalidate();
		void op
			.then(() => void refresh({ force: true }))
			.catch((e) => {
				toast.error(String(e));
				void refresh();
			});
	};

	const sessionActions: SessionActions = {
		rename: (root, row) => {
			// Sidebar titles are display projections, not editor drafts. Fetch only
			// this title on demand, so opening/saving cannot silently truncate it.
			const seq = navigation.current.seq;
			void readSessionTitle(root, row.id)
				.then(({ title }) => {
					setRenameDraft(title === 'new session' ? '' : title);
					setPendingRename({ root, row, seq });
				})
				.catch((e) => toast.error(String(e)));
		},
		pin: (root, id, pinned) => editSession(pinSession(root, id, pinned)),
		pinGlobal: (root, id, pinned) =>
			editSession(pinSessionGlobal(root, id, pinned)),
		// Archiving hides the session and drops its pins — confirm first.
		// Restoring is harmless and runs directly.
		archive: (root, row, archived) => {
			if (archived)
				setPendingArchive({ root, row, seq: navigation.current.seq });
			else editSession(archiveSession(root, row.id, false));
		},
		exportRecord: (root, id) => {
			void exportSession(root, id)
				.then((r) => {
					if (r.saved) toast.success(`已导出到 ${r.path}`);
				})
				.catch((e) => toast.error(String(e)));
		},
		fork: (root, { id, title }) => {
			setPendingFork({ root, id, title, seq: navigation.current.seq });
		},
		delete: (root, { id, title }) => {
			setPendingDelete({ root, id, title, seq: navigation.current.seq });
		},
	};

	const submitRename = () => {
		if (!pendingRename) return;
		if (pendingRename.seq === navigation.current.seq) {
			editSession(
				renameSession(pendingRename.root, pendingRename.row.id, renameDraft)
			);
		}
		setPendingRename(null);
	};

	// The backend reports `running` from live handles (including parked
	// workspaces); overlaying `runningKeys` (fresh off `StateChanged`
	// events) makes the orb appear the moment a turn starts instead of up
	// to 2s later. Keys are `root:id` — no collision across projects, so a
	// background workspace's running turn keeps its orb too.
	const sidebarProjects = useMemo(() => {
		const runningRoots = new Set(
			[...runningKeys].map((key) => key.slice(0, key.lastIndexOf(':')))
		);
		return projects.map((p) => ({
			...p,
			running: p.running || runningRoots.has(p.root),
			sessions: p.sessions.map((s) => ({
				...s,
				running: s.running || runningKeys.has(`${p.root}:${s.id}`),
			})),
		}));
	}, [projects, runningKeys]);
	const sidebarRecentEntries = useMemo(
		() =>
			sidebarRecents.map((e) => ({
				...e,
				row: {
					...e.row,
					running: e.row.running || runningKeys.has(`${e.root}:${e.row.id}`),
				},
			})),
		[sidebarRecents, runningKeys]
	);

	// A missing workspace is also not a welcome until the summary resolves;
	// a local user-selected pointer always wins over a stale no-active summary.
	const noActiveSession =
		sessionsLoaded &&
		!sidebarError &&
		!sidebarActive &&
		!activeId &&
		!draftSession;
	// Office mode IS a workspace (the `~/.local/share/husk/office`
	// pseudo-workspace). Prefer the host's canonical `is_office` flag so
	// symlinked data dirs never split-brain the sidebar and chat pane.
	const officeMode =
		workspace.is_office ??
		(!!workspace.office_root && workspace.root === workspace.office_root);

	return (
		<>
			<MainLayout
				terminal={<TerminalDock cwd={workspace.root || undefined} />}
				sidebar={
					<SessionSidebar
						projects={sidebarProjects}
						recents={sidebarRecentEntries}
						paging={paging}
						error={sidebarError}
						onRetry={() => void refresh({ force: true })}
						projectsLoaded={sessionsLoaded}
						activeId={draftSession ? -1 : activeId}
						hasWorkspace={wsReady && !!workspace.root}
						onNew={handleNewSession}
						onOpenSession={handleOpenSession}
						actions={sessionActions}
						onPickWorkspace={handlePickWorkspace}
						onPrimary={setWorkspaceSetup}
						onSwitchWorkspace={(path) => void handleSwitchWorkspace(path)}
						onSwitchMode={(path) => void handleSwitchMode(path)}
						onRemoveWorkspace={requestRemoveWorkspace}
						onOpenSettings={() => {
							setSettingsPage('general');
							setSettingsOpen(true);
						}}
						onToggleTerminal={useLayoutStore.getState().toggleTerminal}
					/>
				}
			>
				{conflict && (
					<div
						role="alert"
						className="flex flex-wrap items-center gap-3 bg-amber-500/10 px-4
							py-2 text-sm"
					>
						另一窗口已更新历史，待执行任务已暂停。
						<button
							type="button"
							className="underline"
							onClick={() =>
								void navigate({
									root: workspace.root,
									mutation: 'fork',
									confirmation: {
										root: workspace.root,
										id: activeId,
										title: sessionTitle ?? '',
										seq: navigation.current.seq,
									},
								})
							}
						>
							保留本地副本
						</button>
						<button
							type="button"
							className="underline"
							onClick={() =>
								void navigate({
									root: workspace.root,
									id: activeId,
									discardConflict: true,
								})
							}
						>
							放弃本地更改并重新加载
						</button>
					</div>
				)}
				{interrupted && (
					<div role="alert" className="bg-amber-500/10 px-4 py-2 text-sm">
						队列任务中断，结果未知。请核对执行记录，系统不会自动重试。
						<pre className="max-h-24 overflow-auto whitespace-pre-wrap">
							{interrupted.text}
						</pre>
						<button
							type="button"
							className="underline"
							onClick={() =>
								void acknowledgeQueue(workspace.root, activeId, interrupted.id)
									.then(() =>
										window.dispatchEvent(
											new CustomEvent('husk:stream-gap', {
												detail: `${workspace.root}:${activeId}`,
											})
										)
									)
									.catch((e) => toast.error(String(e)))
							}
						>
							已核对，解除队列暂停
						</button>
					</div>
				)}
				<ChatPage
					title={sessionTitle}
					workspaceCovered={
						settingsOpen || onboardingOpen || switchVeil || !wsReady
					}
					workspaceRoot={workspace.root}
					officeMode={officeMode}
					loading={viewLoading}
					sessionKey={`${workspace.root}:${activeId}`}
					sessionId={activeId}
					sessionsEmpty={noActiveSession}
					onNewSession={handleNewSession}
					onEnsureSession={draftSession ? handleEnsureSession : undefined}
					onLoadOlder={handleLoadOlder}
					onShowRaw={handleShowRaw}
					onOpenWorkspace={handlePickWorkspace}
					recents={workspace.recents}
					onOpenRecent={(path) => void handleSwitchWorkspace(path)}
					workspaceReady={wsReady && noActiveSession}
					onRetryWorkspace={
						sidebarError ? () => void refresh({ force: true }) : undefined
					}
				/>
			</MainLayout>

			{/* Switch veil — same look as the boot splash, over sidebar and chat
          together so the two appear as one. Driven by the view-loading flag.
          Also stays up until the workspace info lands (`!wsReady`): the boot
          splash in index.html fades two frames after mount, and without this
          cover the fade exposed the still-blank pane (white flash) before the
          skeleton could mount. */}
			<WorkspaceLoadingVeil visible={switchVeil || !wsReady} />

			{/* Settings overlay — floats above the workspace, which keeps its
          DOM (and the expensive stream tree) mounted the whole time.
          z-40 on purpose: Radix dropdowns/popovers portal at z-50 and
          must render ABOVE the settings pane — a higher overlay hides
          every KV popup inside it. */}
			{settingsOpen && (
				<div className="fixed inset-0 z-40">
					<SettingsPage
						initialTab={settingsPage}
						onClose={() => setSettingsOpen(false)}
					/>
				</div>
			)}

			{onboardingOpen && (
				<div className="fixed inset-0 z-40">
					<OnboardingOverlay
						initialStep={onboardingStep}
						manual={onboardingManual}
						hasWorkspace={wsReady && !!workspace.root}
						hasOffice={!!workspace.office_root}
						onSkip={handleOnboardingSkip}
						onFinish={handleOnboardingFinish}
					/>
				</div>
			)}

			<UpdateDialog />
			<WhatsNewDialog
				enabled={
					sessionsLoaded &&
					wsReady &&
					!onboardingOpen &&
					!onboardingShouldShow &&
					!settingsOpen &&
					!updateOpen
				}
				onNewSession={workspace.root ? handleNewSession : undefined}
			/>
			{workspaceSetup && (
				<CreateWorkspaceDialog
					initial={
						typeof workspaceSetup === 'object' ? workspaceSetup : undefined
					}
					onClose={() => setWorkspaceSetup(false)}
					onCreate={(root, links) => navigate({ root, links })}
				/>
			)}

			{/* Raw-JSON history viewer — opened from the title-bar icon. */}
			<RawHistoryDialog
				open={rawOpen}
				onOpenChange={setRawOpen}
				sessionId={activeId || null}
				workspaceRoot={workspace.root}
			/>

			{/* Fork confirmation — creates a copy of the session's history. */}
			<Dialog
				open={pendingFork !== null}
				onOpenChange={(open) => {
					if (!open) setPendingFork(null);
				}}
			>
				<DialogContent className="max-w-sm">
					<DialogHeader>
						<DialogTitle className="text-base">Fork 会话</DialogTitle>
						<DialogDescription>
							确定要复制会话「{pendingForkTitle}
							」的完整对话记录，创建一个新会话吗？
						</DialogDescription>
					</DialogHeader>
					<DialogFooter className="gap-2">
						<Button
							variant="outline"
							size="sm"
							onClick={() => setPendingFork(null)}
						>
							取消
						</Button>
						<Button
							size="sm"
							onClick={() => {
								if (!pendingFork) return;
								void navigate({
									root: pendingFork.root,
									mutation: 'fork',
									confirmation: pendingFork,
								});
								setPendingFork(null);
							}}
						>
							Fork
						</Button>
					</DialogFooter>
				</DialogContent>
			</Dialog>

			<Dialog
				open={pendingRemoveWs !== null}
				onOpenChange={(open) => {
					if (!open) setPendingRemoveWs(null);
				}}
			>
				<DialogContent className="max-w-sm">
					<DialogHeader>
						<DialogTitle className="text-base">移除项目</DialogTitle>
						<DialogDescription>
							{pendingRemoveWs?.running ||
							pendingRemoveWs?.sessions.some((r) => r.running)
								? `项目「${pendingRemoveWs?.name}」有任务正在运行，移除会立即中断这些任务。`
								: `确定从列表中移除项目「${pendingRemoveWs?.name}」吗？`}
							会话记录会保留，重新打开该文件夹即可恢复。
						</DialogDescription>
					</DialogHeader>
					<DialogFooter className="gap-2">
						<Button
							variant="outline"
							size="sm"
							onClick={() => setPendingRemoveWs(null)}
						>
							取消
						</Button>
						<Button
							variant="destructive"
							size="sm"
							onClick={() => {
								if (!pendingRemoveWs) return;
								void doRemoveWorkspace(pendingRemoveWs);
								setPendingRemoveWs(null);
							}}
						>
							移除
						</Button>
					</DialogFooter>
				</DialogContent>
			</Dialog>

			<Dialog
				open={pendingRename !== null}
				onOpenChange={(open) => {
					if (!open) setPendingRename(null);
				}}
			>
				<DialogContent className="max-w-sm">
					<DialogHeader>
						<DialogTitle className="text-base">重命名会话</DialogTitle>
						<DialogDescription>留空则恢复为自动生成的标题。</DialogDescription>
					</DialogHeader>
					<form
						onSubmit={(e) => {
							e.preventDefault();
							submitRename();
						}}
					>
						<Input
							autoFocus
							value={renameDraft}
							maxLength={80}
							onChange={(e) => setRenameDraft(e.target.value)}
							placeholder="会话标题"
							className="h-8 text-sm"
						/>
						<DialogFooter className="mt-4 gap-2">
							<Button
								type="button"
								variant="outline"
								size="sm"
								onClick={() => setPendingRename(null)}
							>
								取消
							</Button>
							<Button type="submit" size="sm">
								保存
							</Button>
						</DialogFooter>
					</form>
				</DialogContent>
			</Dialog>

			<Dialog
				open={pendingArchive !== null}
				onOpenChange={(open) => {
					if (!open) setPendingArchive(null);
				}}
			>
				<DialogContent className="max-w-sm">
					<DialogHeader>
						<DialogTitle className="text-base">归档会话</DialogTitle>
						<DialogDescription>
							确定要归档会话「{pendingArchiveTitle}
							」吗？归档后会从列表中隐藏并取消置顶，可在列表底部的「已归档」中恢复。
						</DialogDescription>
					</DialogHeader>
					<DialogFooter className="gap-2">
						<Button
							variant="outline"
							size="sm"
							onClick={() => setPendingArchive(null)}
						>
							取消
						</Button>
						<Button
							size="sm"
							onClick={() => {
								if (!pendingArchive) return;
								const target = pendingArchive;
								setPendingArchive(null);
								if (target.seq !== navigation.current.seq) return;
								invalidate();
								void archiveSession(target.root, target.row.id, true)
									.then((res) => {
										if (res.warnings) {
											for (const warning of res.warnings) toast.error(warning);
										}
										void refresh({ force: true });
										if (!res.switched) return;
										if (target.seq !== navigation.current.seq) return;
										if (res.active && res.active > 0) {
											void navigate({ root: target.root, id: res.active });
										} else {
											setActiveId(0);
										}
									})
									.catch((e) => {
										toast.error(String(e));
										void refresh();
									});
							}}
						>
							归档
						</Button>
					</DialogFooter>
				</DialogContent>
			</Dialog>

			<Dialog
				open={pendingDelete !== null}
				onOpenChange={(open) => {
					if (!open) setPendingDelete(null);
				}}
			>
				<DialogContent className="max-w-sm">
					<DialogHeader>
						<DialogTitle className="text-base">删除会话</DialogTitle>
						<DialogDescription>
							确定要删除会话「{pendingDeleteTitle}
							」吗？此操作无法撤销，会话记录将被永久删除。
						</DialogDescription>
					</DialogHeader>
					<DialogFooter className="gap-2">
						<Button
							variant="outline"
							size="sm"
							onClick={() => setPendingDelete(null)}
						>
							取消
						</Button>
						<Button
							variant="destructive"
							size="sm"
							onClick={() => {
								if (!pendingDelete) return;
								void navigate({
									root: pendingDelete.root,
									mutation: 'delete',
									confirmation: pendingDelete,
								});
								setPendingDelete(null);
							}}
						>
							删除
						</Button>
					</DialogFooter>
				</DialogContent>
			</Dialog>

			<Toaster />
			<WindowResizeEdges />
		</>
	);
}
