import { applyDraftSettings } from './draft-session';
import { useCoreDevice } from './core-device';
import { MacMenuBridge } from './macos-menu';
import { isMac } from '@/lib/platform';
import {
	startTransition,
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from 'react';
import { flushSync } from 'react-dom';
import { streams } from '@/stores/session-stream';
import {
	acknowledgeQueue,
	acknowledgeRequest,
	resumeCore,
	streamStatus,
	enterDraft,
	newSession as createNewSession,
	notifyConfigChanged,
	openSession as readSessionView,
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
	restoreCompaction,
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
	forgetSessionNotifications,
	notify as pushNotification,
	useNotificationVisibility,
	setSessionTitles,
} from '@/lib/notifications';
import {
	onOpenOnboarding,
	onOpenSettings,
	type OnboardingStep,
	type SettingsTarget,
} from '@/lib/settings-bus';
import { registerCommand, useRegisterCommand } from '@/lib/command-registry';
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
	changesFeed,
	toolRowsFeed,
	subagentTranscript,
	activeChildren,
	onNotificationClick,
	onCoreChange,
	sidebarRow,
	type CoreConnection,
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
import { PluginsPage } from '@/features/plugins';
import { AutomationsPage } from '@/features/automations';
import {
	OnboardingOverlay,
	type OnboardingFinishAction,
} from '@/features/onboarding';
import { RawHistoryDialog } from '@/features/chat/components/raw-history-dialog/index';
import {
	CreateWorkspaceDialog,
	type PrimaryDraft,
} from '@/components/linked-roots';
import { getVersion } from '@tauri-apps/api/app';
import {
	UpdateDialog,
	useStartupUpdateCheck,
	useUpdateStore,
} from '@/features/update';
import { WhatsNewDialog, writeLastSeenVersion } from '@/features/whats-new';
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
 *    user opted in via `devtools = true` in the desktop's `settings.toml`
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
		const onBeforeInput = (e: InputEvent) => {
			// macOS WKWebView can emit ASCII arrow control bytes (FS/GS/RS/US:
			// U+001C..U+001F) as text input for arrow/numpad keys; fonts render
			// them as tofu boxes inside editable fields.
			if (
				e.inputType === 'insertText' &&
				typeof e.data === 'string' &&
				/^[\u001c-\u001f]+$/.test(e.data)
			) {
				e.preventDefault();
			}
		};
		document.addEventListener('contextmenu', onContextMenu, true);
		document.addEventListener('keydown', onKeyDown, true);
		document.addEventListener('beforeinput', onBeforeInput, true);
		return () => {
			document.removeEventListener('contextmenu', onContextMenu, true);
			document.removeEventListener('keydown', onKeyDown, true);
			document.removeEventListener('beforeinput', onBeforeInput, true);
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

type ConnectionPause =
	| 'disconnected'
	| 'shutdown'
	| 'upgrading'
	| 'draining'
	| 'recovering'
	| 'failed';

async function readSelectedView(root: string, id: number) {
	const page = await readSessionView(root, id, 'recover_view');
	if (page.active !== id) throw new Error('当前会话已切换');
	return page;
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
	const conflictId = useAgentStore(
		(s) => s.views.get(`${s.workspaceRoot}:${s.activeId}`)?.conflictId
	);
	const editorActive = useAgentStore(
		(s) => s.views.get(s.workspaceRoot + ':' + s.activeId)?.editorActive
	);
	const uncertain = useAgentStore(
		(s) => s.views.get(`${s.workspaceRoot}:${s.activeId}`)?.interruptedRequests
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
	// Snapshot the title for in-app notifications raised outside React.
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
	const [connection, setConnection] = useState<ConnectionPause>();
	// True after clicking「新建会话」and before the first prompt is sent —
	// the real backend session is created lazily on send.
	const [draftSession, setDraftSession] = useState(false);
	// The full-layout switch veil — only workspace/session switches raise it.
	// Delete, fork and boot keep their in-pane skeleton (boot already has the
	// home splash), so a small action never blanks the whole window.
	const [switchVeil, setSwitchVeil] = useState(false);
	// Only retries of the same draft may reuse its allocated session.
	const pendingDraft = useRef<SessionTarget | null>(null);
	const navigation = useRef({
		seq: 0,
		tail: Promise.resolve(),
		hostRoot: undefined as string | undefined,
	});
	// Drop the loading veil only AFTER the mounted tree has committed and
	// painted — session loads full-mount every turn in one synchronous
	// commit, and if the veil lifts inside that same commit the app shows
	// a frozen half-frame instead of "loading → ready". Two rAFs carries
	// the flag past the next paint boundary.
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
		async function mount(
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
			recovering = false,
			retried = false
		): Promise<void> {
			if (seq !== navigation.current.seq) return;
			const key = `${root}:${id}`;
			const status = r.stream;
			const initial = viewNow(root, id);
			const cold = !initial || initial.provisional;
			const reread = async () => {
				if (retried) throw new Error('当前会话已切换');
				const page = await readSelectedView(root, id);
				return mount(root, id, page, seq, recovering, true);
			};
			// The event pump can get ahead even before open returns. A fragment
			// predating this fold cannot safely be spliced onto an older page.
			if (
				status &&
				cold &&
				!retried &&
				initial?.items.length &&
				streams.newer(key, status)
			)
				return reread();
			const tail = status && cold ? streams.beginFold(key, status) : undefined;
			// A subagent still running when the webview reloaded lost every event
			// that drew its card, and history keeps no row for a child that has not
			// reported — the kernel's live registry is the only description left.
			// Read before the fold: a `delegate` call history never answered is an
			// interrupted child only when nothing is still running.
			const revision = initial?.interactionRevision ?? 0;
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
			const failedFeeds: string[] = [];
			const feedError = (label: string) => (error: unknown) => {
				failedFeeds.push(label);
				console.warn('Could not restore ' + label, error);
				return null;
			};
			const [folded, feed, childRows] = await Promise.all([
				viewFromHistoryChunked(r.history, r.usage, historyStart, {
					dangling: !running,
					liveChildIds,
				}),
				paged
					? changesFeed({ root, id }, SUMMARY_TOOLS).catch(
							feedError('文件改动')
						)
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
				).catch(feedError('子代理记录')),
			]).finally(tail?.dispose);
			if (seq === navigation.current.seq && failedFeeds.length)
				toast.warning(
					failedFeeds.join('、') + '未完整加载，请重新打开会话重试'
				);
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
			folded.interruptedRequests = r.interrupted_requests;
			folded.editorActive = r.editor_active;
			folded.historyConflict = r.stream?.conflict;
			folded.conflictId = r.stream?.conflict_id;
			loadStamp('fold');
			if (seq !== navigation.current.seq) return;
			const before = viewNow(root, id);
			const newer = status && streams.newer(key, status);
			const needsBase = !before || before.provisional;
			// A new actor owns a different stream, even for the same session.
			if (status && needsBase && streams.newerInstance(key, status))
				return reread();
			// Keep a complete newer transcript (including an explicit clear).
			// A newer sequence alone says nothing about whether history is mounted.
			if (newer && !needsBase) {
				// An existing empty cache may predate a remote turn. Ask for
				// the current page once so a later clear still wins.
				if (
					!cold &&
					!retried &&
					!before.items.length &&
					folded.items.length &&
					!before.historyConflict
				)
					return reread();
				if (!recovering) releaseLoading();
				return;
			}
			const changed =
				status &&
				(before?.historyConflict ||
					(before?.instance != null && before.instance !== status.instance) ||
					(before?.historyRevision != null &&
						before.historyRevision !== r.revision) ||
					(before?.queueRevision ?? 0) !== (r.queue_revision ?? 0) ||
					before?.interrupted?.id !== r.interrupted?.id ||
					streams.missing(key, status));
			const replace =
				!newer &&
				!status?.conflict &&
				!status?.running &&
				(recovering ||
					changed ||
					Boolean(before?.editorActive) !== Boolean(folded.editorActive));
			// A cold mount or reconnect can miss the parent's opening StateChanged. Restore
			// queue mode without inventing a turn clock or counting live children.
			if (
				(recovering || cold) &&
				!newer &&
				status?.running &&
				!status.conflict &&
				!r.editor_active &&
				(before?.interactionRevision ?? 0) === revision
			)
				folded.streaming = true;
			// A running checkpoint can lag behind the live prompt and attempt.
			if (status && !status.running && !status.conflict) {
				if (newer) streams.coverPrefix(key, status);
				else streams.snapshot(key, status);
			}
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
				replace,
				newer && needsBase ? tail?.events : undefined
			);
			const currentRevision = viewNow(root, id)?.interactionRevision ?? 0;
			if (status && !newer && revision === currentRevision)
				restoreCompaction(root, id, status);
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
			if (!recovering) releaseLoading();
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
	// A confirmation belongs to one navigation revision. Close it when a
	// reconnect or a later selection invalidates its captured recipient.
	const beginNavigation = useCallback(() => {
		pendingDraft.current = null;
		setPendingDelete(null);
		setPendingFork(null);
		setPendingArchive(null);
		setPendingRename(null);
		setPendingRemoveWs(null);
		setConnection((state) =>
			state === 'recovering' || state === 'failed' ? undefined : state
		);
		return ++navigation.current.seq;
	}, []);
	// Settings is an overlay layer, not a page swap — the workspace stays
	// mounted underneath, so closing it costs nothing (the old takeover
	// unmounted ChatPage and remounted the whole stream on return).
	const [management, setManagement] = useState<
		'settings' | 'automations' | 'plugins' | null
	>(null);
	const managementOpen = management !== null;
	const [settingsPage, setSettingsPage] = useState<SettingsTarget>('general');
	const openManagement = useCallback(
		(page: 'automations' | 'plugins' | 'settings') => {
			setOnboardingOpen(false);
			setManagement(page);
		},
		[]
	);
	// Initial onboarding overlay — auto-opens once on genuinely fresh installs
	// (no config, no workspaces, pending status), and can be re-opened manually
	// from About settings or the unconfigured Welcome banner.
	const [onboardingOpen, setOnboardingOpen] = useState(false);
	const [onboardingStep, setOnboardingStep] = useState<OnboardingStep>(0);
	const [onboardingManual, setOnboardingManual] = useState(false);
	const [onboardingShouldShow, setOnboardingShouldShow] = useState(false);
	const onboardingAutoOpened = useRef(false);
	useRegisterCommand('plugins', () => openManagement('plugins'));
	useEffect(
		() =>
			registerCommand('automations', () => {
				setOnboardingOpen(false);
				setManagement((page) =>
					page === 'automations' ? null : 'automations'
				);
			}),
		[]
	);
	useEffect(
		() =>
			onOpenSettings((page) => {
				setSettingsPage(page);
				openManagement('settings');
			}),
		[openManagement]
	);
	useEffect(
		() =>
			onOpenOnboarding((step) => {
				setManagement(null);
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
				if (!ws) throw new Error('无法读取工作区');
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
			managementOpen
		)
			return;
		onboardingAutoOpened.current = true;
		setOnboardingManual(false);
		setOnboardingStep(0);
		setOnboardingOpen(true);
	}, [wsReady, onboardingShouldShow, managementOpen]);

	// The manager has one active workspace. Order the mutating calls as well
	// as their UI commits: dropping a late reply cannot undo a host switch.
	const [workspaceSetup, setWorkspaceSetup] = useState<boolean | PrimaryDraft>(
		false
	);
	const [failedOpen, setFailedOpen] = useState(false);
	const mounted = useAgentStore((s) => {
		const view = s.views.get(`${workspace.root}:${s.activeId}`);
		return !!view && !view.provisional;
	});
	// A failed or interrupted load has no evidence that the conversation
	// is empty. Keep any already visible transcript during reconnect.
	const missingHistory = useAgentStore((s) => {
		if (!s.activeId) return false;
		const view = s.views.get(`${workspace.root}:${s.activeId}`);
		return (
			!view || (!!view.provisional && !view.items.length && !view.streaming)
		);
	});
	useNotificationVisibility(
		workspace.root,
		activeId,
		failedOpen ||
			!mounted ||
			viewLoading ||
			!wsReady ||
			managementOpen ||
			onboardingOpen ||
			!!workspaceSetup ||
			switchVeil
	);
	// A deliberate shutdown stays stopped until an explicit user action. The
	// forwarder will signal a new binding. Never replay the triggering write.
	const wakeOnDemand = useCallback(() => {
		if (connection !== 'shutdown') return false;
		setConnection('disconnected');
		void resumeCore().catch((error) => {
			setConnection((state) => (state === 'disconnected' ? 'shutdown' : state));
			toast.error(String(error));
		});
		toast.info('正在恢复会话，请稍后重试');
		return true;
	}, [connection]);
	const navigate = (request: {
		root: string | null;
		id?: number;
		veil?: boolean;
		mutation?: 'delete' | 'fork';
		resolveConflict?: string;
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
		if (!request.boot && wakeOnDemand()) return Promise.resolve();
		const seq = beginNavigation();
		setDraftSession(false);
		const current = () => seq === nav.seq;
		bootLoaded.current = true;
		invalidate();
		const isDeletingOther =
			request.mutation === 'delete' &&
			target != null &&
			target.id !== useAgentStore.getState().activeId;
		if (!isDeletingOther) {
			setFailedOpen(false);
			setViewLoading(true);
			setSwitchVeil(!!request.veil);
		}
		// The host can commit a selection before the page reply is lost.
		// Only read the confirmed target. Never repeat the navigation or mutation.
		const restoreSelection = async (root: string, id: number) => {
			try {
				const page = await readSelectedView(root, id);
				if (!current()) return false;
				await mountLoadedView(root, id, page, seq, true);
				return current();
			} catch (error) {
				if (current())
					console.warn('Could not restore selected session', error);
				return false;
			}
		};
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
							: await forkSession(target, request.resolveConflict);
					if ('deleted' in result) {
						if (result.deleted !== target.id)
							throw new Error('删除结果与目标会话不符');
						dropView(target.root, target.id);
						forgetSessionNotifications(target.root, target.id);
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
						const failed =
							result.active > 0 &&
							!(await restoreSelection(target.root, result.active));
						if (!current()) return;
						setFailedOpen(failed);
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
					if (ws.root && ws.active) {
						const restored = await restoreSelection(ws.root, ws.active);
						if (!current()) return;
						setFailedOpen(!restored);
					}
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
						? request.resolveConflict != null
							? await readSessionView(
									selected,
									id,
									'reload_conflict',
									request.resolveConflict
								)
							: await openSession(selected, id)
						: switched;
				if (!current()) return;
				if (!result || (id !== undefined && result.active !== id)) {
					throw new Error('未能打开所选会话');
				}
				if (id !== undefined && !request.boot) {
					loadStamp('ipc:openSession');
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
				const selectedTarget =
					ws?.root === request.root && ws?.active === request.id;
				const changed = ws?.root !== previousRoot || ws?.active !== previousId;
				if (ws) {
					setWorkspace(ws);
					useAgentStore.setState({
						workspaceRoot: ws.root,
						activeId: ws.active ?? 0,
					});
				}
				void refresh({ force: true });
				if (ws?.root && ws.active && (changed || selectedTarget)) {
					const restored = await restoreSelection(ws.root, ws.active);
					if (!current()) return;
					setFailedOpen(!restored);
					if (restored && selectedTarget && request.resolveConflict == null) {
						releaseLoading();
						return;
					}
				} else setFailedOpen(!ws);
				const { root: retryRoot, id: retryId } = request;
				// A desktop activation must not block later clicks if its target is
				// unavailable. Offer a retry separately and leave the inbox unread.
				if (
					retryRoot &&
					retryId &&
					!request.boot &&
					request.resolveConflict == null
				) {
					toast.error(`切换会话失败：${e}`, {
						action: {
							label: '重试',
							onClick: () => void openSessionRef.current(retryRoot, retryId),
						},
					});
				} else toast.error(request.links ? String(e) : `切换会话失败：${e}`);
				releaseLoading();
			}
		};
		nav.tail = nav.tail.then(run, run);
		return nav.tail;
	};

	useEffect(() => {
		let stopped = false;
		let timer: ReturnType<typeof setTimeout> | undefined;
		const stop = onCoreChange((change) => {
			if (stopped) return;
			const { root, session, control } = change;
			if (control === 'plugins') return;
			if (control === 'automations') {
				if (change.notify) {
					const status = change.status;
					const kind =
						status === 'waiting_approval'
							? 'attention'
							: status === 'succeeded'
								? 'turn'
								: 'error';
					const label =
						status === 'succeeded'
							? '执行完成'
							: status === 'waiting_approval'
								? '等待确认'
								: status === 'cancelled'
									? '已停止'
									: status === 'interrupted'
										? '已中断'
										: '执行失败';
					const paused = change.auto_paused ? '（已连续失败自动暂停）' : '';
					pushNotification({
						kind,
						title: `自动任务「${change.task_name ?? ''}」${label}${paused}`,
						body: change.error || undefined,
						root,
						session,
					});
				}
				return;
			}
			if (control === 'settings') {
				notifyConfigChanged();
				refreshAgentChips();
				return;
			}
			if (timer) clearTimeout(timer);
			timer = setTimeout(() => void refresh(), 75);
			if (
				control === 'editor' &&
				!connection &&
				!viewLoading &&
				workspace.root === root &&
				session === activeId
			) {
				const seq = navigation.current.seq;
				void readSelectedView(root, session)
					.then((page) => {
						if (
							!stopped &&
							seq === navigation.current.seq &&
							!page.stream?.running
						)
							return mountLoadedView(root, session, page, seq, true);
					})
					.catch((e) => console.warn('Editor refresh failed', e));
			}
		});
		return () => {
			stopped = true;
			if (timer) clearTimeout(timer);
			void stop.then((unlisten) => unlisten());
		};
	}, [
		workspace.root,
		activeId,
		refresh,
		mountLoadedView,
		connection,
		viewLoading,
	]);

	const recover = useCallback(
		async (removed = false) => {
			const seq = beginNavigation();
			const current = () => seq === navigation.current.seq;
			setConnection('recovering');
			void refresh({ force: true });
			try {
				const ws = await getWorkspaceInfo();
				if (!current()) return;
				if (!ws) throw new Error('无法读取工作区');
				const { workspaceRoot, activeId } = useAgentStore.getState();
				if (removed && !ws.active) {
					if (activeId && workspaceRoot && ws.root === workspaceRoot) {
						dropView(workspaceRoot, activeId);
						forgetSessionNotifications(workspaceRoot, activeId);
					}
					toast.info(
						ws.root
							? '此会话已在其他窗口删除，请重新选择会话。'
							: '工作区已移走，请重新选择。'
					);
				}
				const draft = draftSession && !!ws.root && ws.root === workspaceRoot;
				const id = draft ? 0 : (ws.active ?? 0);
				navigation.current.hostRoot = ws.root;
				if (ws.root && id > 0) {
					const page = await readSelectedView(ws.root, id);
					if (!current()) return;
					await mountLoadedView(ws.root, id, page, seq, true);
					if (!current()) return;
				}
				// Publish the selection and enable its controls only after the page
				// and any live approvals belong to the new binding.
				bootLoaded.current = true;
				setWorkspace(ws);
				setDraftSession(draft);
				useAgentStore.setState({ workspaceRoot: ws.root, activeId: id });
				setFailedOpen(false);
				setConnection((state) => (state === 'recovering' ? undefined : state));
				notifyConfigChanged();
			} catch (error) {
				if (!current()) return;
				console.warn('Session recovery failed', error);
				setConnection('failed');
			} finally {
				if (current()) {
					setWsReady(true);
					releaseLoading();
				}
			}
		},
		[
			beginNavigation,
			draftSession,
			dropView,
			mountLoadedView,
			refresh,
			releaseLoading,
		]
	);

	useEffect(() => {
		const update = (e: Event) => {
			const state = (e as CustomEvent<CoreConnection>).detail;
			switch (state) {
				case 'draining':
					setConnection(state);
					break;
				case 'disconnected':
				case 'upgrading':
				case 'shutdown':
					// A request on the old binding may never settle. It cannot
					// own the next binding's navigation queue or host selection.
					navigation.current = {
						seq: beginNavigation(),
						tail: Promise.resolve(),
						hostRoot: undefined,
					};
					bootSessionLoad.current = Promise.resolve();
					invalidate();
					// An invalidated load can no longer run its reveal callback.
					setViewLoading(false);
					setSwitchVeil(false);
					setWsReady(true);
					setConnection(state);
					break;
				case 'reconnected':
				case 'resync':
				case 'resumed':
				case 'selection_removed':
					void recover(state === 'selection_removed');
					break;
			}
		};
		window.addEventListener('husk:core-connection', update);
		return () => window.removeEventListener('husk:core-connection', update);
	}, [beginNavigation, invalidate, recover]);

	// A failed read is retryable even if the transport stays connected and
	// never emits another state change. A user navigation supersedes the retry.
	useEffect(() => {
		const retryOpen = !connection && failedOpen && !mounted;
		if (connection !== 'failed' && !retryOpen) return;
		const retry = () => void recover();
		const timer = window.setInterval(retry, 3000);
		window.addEventListener('focus', retry);
		return () => {
			window.clearInterval(timer);
			window.removeEventListener('focus', retry);
		};
	}, [connection, recover, failedOpen, mounted]);

	const explainBlockedSend = useCallback(() => {
		if (wakeOnDemand()) return;
		if (connection === 'failed' || (!connection && failedOpen)) void recover();
		if (!connection && editorActive) {
			toast.info('请先在编辑器中关闭会话再继续');
			return;
		}
		toast.info(
			connection === 'draining' || connection === 'upgrading'
				? '正在准备更新，请稍后重试'
				: '正在恢复会话，请稍后重试'
		);
	}, [connection, editorActive, failedOpen, recover, wakeOnDemand]);

	// Recover only the selected stream. Never restart an actor as a side effect
	// of polling, or replace an in-flight draft with a partial checkpoint.
	useEffect(() => {
		const root = workspace.root,
			id = activeId;
		if (
			!root ||
			!id ||
			viewLoading ||
			failedOpen ||
			(connection && connection !== 'draining')
		)
			return;
		const key = `${root}:${id}`;
		let disposed = false,
			busy = false,
			pendingGap = false;
		const check = async () => {
			if (disposed || busy || document.hidden) return;
			busy = true;
			const seq = navigation.current.seq;
			const current = () => !disposed && seq === navigation.current.seq;
			try {
				const cached = viewNow(root, id);
				if (!cached || cached.provisional) {
					const page = await readSelectedView(root, id);
					if (current()) await mountLoadedView(root, id, page, seq, true);
					return;
				}
				const snapshot = await streamStatus(
					root,
					id,
					viewNow(root, id)?.interruptedRequests
				);
				const status = snapshot?.stream;
				if (!current()) return;
				if (
					!status &&
					viewNow(root, id)?.editorActive &&
					!snapshot.editor_active
				) {
					const page = await readSelectedView(root, id);
					if (current()) await mountLoadedView(root, id, page, seq, true);
					return;
				}
				if (!status || streams.newer(key, status)) return;
				const view = viewNow(root, id);
				if (!view) return;
				const reviewChanged =
					(snapshot.interrupted_request_turns ?? []).join() !==
					(view.interruptedRequests ?? []).map((r) => r.turn).join();
				if (status.conflict) {
					if (
						view.historyConflict &&
						view.conflictId === status.conflict_id &&
						!reviewChanged &&
						view.interrupted?.id === snapshot.interrupted?.id
					)
						return;
					// A failed commit leaves the newer transcript in this window.
					// Refresh the warning without folding an older checkpoint
					// over it. Only an explicit discard can replace the transcript.
					const page =
						reviewChanged && !snapshot.interrupted_requests
							? await readSelectedView(root, id)
							: snapshot;
					if (!current() || streams.newer(key, status)) return;
					if (page.stream?.instance !== status.instance) return;
					const local = viewNow(root, id);
					if (
						!local ||
						(local.instance != null && local.instance !== status.instance)
					)
						return;
					useAgentStore.setState((s) => ({
						views: new Map(s.views).set(key, {
							...local,
							historyConflict: true,
							conflictId: status.conflict_id,
							interrupted: page.interrupted,
							interruptedRequests: reviewChanged
								? page.interrupted_requests
								: local.interruptedRequests,
						}),
					}));
					return;
				}
				const missing = streams.missing(key, status);
				if (status.running) {
					restoreCompaction(root, id, status);
					if (missing) {
						const revision = view.interactionRevision ?? 0;
						const live = await activeChildren(root, id);
						if (current()) restoreInteractions(root, id, revision, live);
					}
					return;
				}
				if (
					!missing &&
					!view.historyConflict &&
					!isRunningNow(root, id) &&
					(!snapshot.revision || snapshot.revision === view.historyRevision) &&
					(snapshot.queue_revision ?? 0) === (view.queueRevision ?? 0) &&
					snapshot.interrupted?.id === view.interrupted?.id &&
					!reviewChanged &&
					Boolean(snapshot.editor_active) === Boolean(view.editorActive) &&
					(!view.instance || view.instance === status.instance)
				)
					return;
				const page = await readSelectedView(root, id);
				if (
					!current() ||
					!page.stream ||
					page.stream.running ||
					page.stream.conflict
				)
					return;
				await mountLoadedView(root, id, page, seq, true);
				if (current()) {
					notifyConfigChanged();
					refreshAgentChips();
				}
			} catch (error) {
				if (current()) console.warn('Session refresh failed', error);
			} finally {
				busy = false;
				if (pendingGap) {
					pendingGap = false;
					void check();
				}
			}
		};
		const gap = (e: Event) => {
			if ((e as CustomEvent).detail !== key) return;
			if (busy) pendingGap = true;
			else void check();
		};
		const interval = window.setInterval(check, 15000);
		if (conflict || !mounted) void check();
		window.addEventListener('focus', check);
		window.addEventListener('husk:stream-gap', gap);
		return () => {
			disposed = true;
			window.clearInterval(interval);
			window.removeEventListener('focus', check);
			window.removeEventListener('husk:stream-gap', gap);
		};
	}, [
		workspace.root,
		activeId,
		viewLoading,
		mounted,
		failedOpen,
		mountLoadedView,
		conflict,
		connection,
	]);

	const retrySidebar = () => {
		if (!wakeOnDemand()) void refresh({ force: true });
	};
	const handlePickWorkspace = useCallback(() => setWorkspaceSetup(true), []);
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
			setManagement(null);
			await openSessionRef.current(root, session);
		}, controller.signal).catch((e) => {
			if (!controller.signal.aborted) toast.error(String(e));
		});
		return () => controller.abort();
	}, [wsReady, sessionsLoaded]);

	const handleNewSession = useCallback(() => {
		const root = workspace.root;
		if (!root) return Promise.resolve();
		const nav = navigation.current;
		const seq = beginNavigation();
		bootLoaded.current = true;
		// Retire the previous device grant before hiding its stop control.
		// Keep allocation lazy until the first send.
		const run = async () => {
			if (nav.seq !== seq || navigation.current !== nav) return;
			try {
				await enterDraft(root);
			} catch (error) {
				if (nav.seq === seq && navigation.current === nav) {
					setViewLoading(false);
					setSwitchVeil(false);
					toast.error(String(error));
				}
				return;
			}
			if (nav.seq !== seq || navigation.current !== nav) return;
			// The external store notifies synchronously. Publish its zero ID
			// together with the draft handler so controls never send to ID 0.
			flushSync(() => {
				setDraftSession(true);
				setViewLoading(false);
				setSwitchVeil(false);
				setActiveId(0);
				setFailedOpen(false);
			});
		};
		nav.tail = nav.tail.then(run, run);
		return nav.tail;
	}, [workspace.root, setActiveId, beginNavigation]);

	const handleEnsureSession = useCallback<
		import('@/features/chat/components/composer-bar').EnsureDraftSession
	>(
		(draft, stillSelected) => {
			const root = workspace.root;
			if (!root) return Promise.resolve(null);
			const nav = navigation.current;
			const seq = ++nav.seq;
			const sameDraft = () => navigation.current === nav && seq === nav.seq;
			const current = () => sameDraft() && stillSelected();
			let created: number | null = null;
			const run = async () => {
				if (!current()) return;
				const reserved = pendingDraft.current;
				const id =
					reserved?.root === root ? reserved.id : await createNewSession(root);
				// A changed picker invalidates the send, but the same draft
				// still owns the empty reservation for the next attempt.
				if (!sameDraft()) return;
				if (!Number.isSafeInteger(id) || id <= 0)
					throw new Error('无效的会话编号');
				const target = { root, id };
				pendingDraft.current = target;
				try {
					if (!(await applyDraftSettings(target, draft, current))) return;
				} catch (error) {
					if (current()) toast.error(`应用会话设置失败：${String(error)}`);
					return;
				}
				if (!current()) return;
				pendingDraft.current = null;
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
		const candidate = viewNow(root, id);
		void sidebarRow(root, id)
			.then(({ known_project, row }) => {
				if (!known_project || row || viewNow(root, id) !== candidate) return;
				const state = useAgentStore.getState();
				if (state.workspaceRoot === root && state.activeId === id) return;
				dropView(root, id);
				forgetSessionNotifications(root, id);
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
		if (bootLoaded.current || connection) return;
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
		connection,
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
		const seq = beginNavigation();
		const current = () => seq === nav.seq;
		invalidate();
		const run = async () => {
			if (!current()) return;
			const res = await removeWorkspace(target.root).catch((e) => {
				toast.error(`移除项目失败：${String(e)}`);
				return null;
			});
			if (res) {
				dropWorkspaceViews(target.root);
				forgetSessionNotifications(target.root);
			}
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
					if (seq !== navigation.current.seq) return;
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
	// Office mode uses the active profile's data/office workspace.
	// Prefer the host's canonical flag to keep the sidebar and chat in sync.
	const officeMode =
		workspace.is_office ??
		(!!workspace.office_root && workspace.root === workspace.office_root);

	// The original queue warning has room for one review. Acknowledge only
	// the visible claim or request, then read the next one from the journal.
	const request = uncertain?.[0];
	const remaining =
		(uncertain?.length ?? 0) - 1 + (uncertain?.at(-1)?.remaining ?? 0);
	const [reviewing, setReviewing] = useState(false);
	const reviewInterrupted = async () => {
		if (reviewing || (!request && !interrupted)) return;
		const root = workspace.root;
		const seq = navigation.current.seq;
		setReviewing(true);
		try {
			if (interrupted) await acknowledgeQueue(root, activeId, interrupted.id);
			else if (request) await acknowledgeRequest(root, activeId, request);
			if (seq === navigation.current.seq) {
				window.dispatchEvent(
					new CustomEvent('husk:stream-gap', { detail: `${root}:${activeId}` })
				);
			}
		} catch (e) {
			toast.error(String(e));
		} finally {
			setReviewing(false);
		}
	};
	const workspaceCovered =
		managementOpen || onboardingOpen || switchVeil || !wsReady;
	const deviceError = useCallback(
		(message: string) => toast.error(message),
		[]
	);
	useCoreDevice(
		wsReady && !editorActive && !switchVeil,
		activeId,
		{ kind: 'window', root: workspace.root },
		deviceError
	);
	return (
		<>
			{isMac && '__TAURI_INTERNALS__' in window && (
				<MacMenuBridge
					ready={
						wsReady &&
						!switchVeil &&
						!onboardingOpen &&
						!workspaceSetup &&
						!updateOpen &&
						!rawOpen
					}
					settings={managementOpen}
					workspace={!!workspace.root}
					session={!!activeId && !viewLoading && !failedOpen}
					office={officeMode}
					hasOffice={sidebarProjects.some((project) => project.office)}
					createProject={handlePickWorkspace}
					showTrace={handleShowRaw}
				/>
			)}
			<MainLayout
				workspaceCovered={workspaceCovered}
				terminal={<TerminalDock cwd={workspace.root || undefined} />}
				sidebar={
					<SessionSidebar
						projects={sidebarProjects}
						recents={sidebarRecentEntries}
						paging={paging}
						error={sidebarError}
						onRetry={retrySidebar}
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
						onOpenAutomations={() => openManagement('automations')}
						onOpenPlugins={() => openManagement('plugins')}
						onOpenSettings={() => {
							setSettingsPage('general');
							openManagement('settings');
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
							disabled={viewLoading || conflictId == null}
							onClick={() =>
								void navigate({
									root: workspace.root,
									mutation: 'fork',
									resolveConflict: conflictId,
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
							disabled={viewLoading || conflictId == null}
							onClick={() =>
								void navigate({
									root: workspace.root,
									id: activeId,
									resolveConflict: conflictId,
								})
							}
						>
							放弃本地更改并重新加载
						</button>
					</div>
				)}
				{(interrupted || request) && (
					<div role="alert" className="bg-amber-500/10 px-4 py-2 text-sm">
						{interrupted
							? '队列任务中断，结果未知。'
							: '任务中断，部分操作可能已执行。'}
						请核对执行记录，系统不会自动重试。
						{!interrupted && remaining > 0 && (
							<p>还有 {remaining} 条记录待核对。</p>
						)}
						<pre className="max-h-24 overflow-auto whitespace-pre-wrap">
							{interrupted?.text ??
								request?.input ??
								(request?.operation === 'undo'
									? '撤销上一轮修改'
									: '重试上一个回合')}
						</pre>
						<button
							type="button"
							className="underline"
							disabled={
								viewLoading ||
								reviewing ||
								(!!connection && connection !== 'draining')
							}
							onClick={() => void reviewInterrupted()}
						>
							{!interrupted
								? '已核对'
								: conflict || request
									? '已核对队列任务'
									: '已核对，解除队列暂停'}
						</button>
					</div>
				)}
				<ChatPage
					title={sessionTitle}
					workspaceCovered={workspaceCovered}
					workspaceRoot={workspace.root}
					officeMode={officeMode}
					loading={viewLoading || missingHistory}
					onSendBlocked={
						connection ||
						failedOpen ||
						!wsReady ||
						viewLoading ||
						missingHistory ||
						editorActive
							? explainBlockedSend
							: undefined
					}
					sessionKey={`${workspace.root}:${activeId}`}
					sessionId={activeId}
					sessionsEmpty={noActiveSession}
					onOpenSession={handleOpenSession}
					onNewSession={handleNewSession}
					onEnsureSession={draftSession ? handleEnsureSession : undefined}
					onLoadOlder={handleLoadOlder}
					onShowRaw={handleShowRaw}
					onOpenWorkspace={handlePickWorkspace}
					recents={workspace.recents}
					onOpenRecent={(path) => void handleSwitchWorkspace(path)}
					workspaceReady={wsReady && noActiveSession}
					onRetryWorkspace={sidebarError ? retrySidebar : undefined}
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
			{management === 'settings' && (
				<div className="fixed inset-0 z-40">
					<SettingsPage
						initialTab={settingsPage}
						onClose={() => setManagement(null)}
					/>
				</div>
			)}

			{management === 'plugins' && (
				<div className="fixed inset-0 z-40">
					<PluginsPage onClose={() => setManagement(null)} />
				</div>
			)}
			{management === 'automations' && (
				<div className="fixed inset-0 z-40">
					<AutomationsPage
						workspaces={sidebarProjects
							.filter((p) => !p.office)
							.map((p) => ({ root: p.root, name: p.name }))}
						defaultWorkspace={workspace.root || undefined}
						onClose={() => setManagement(null)}
						onOpenSession={handleOpenSession}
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
					!managementOpen &&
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
