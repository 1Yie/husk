// agent-store — the kernel event stream plus the pointers it drives.
//
// This was `useAgentEvents`, a hook only App called: every ~60 fps batch
// replaced the views map, so App re-rendered (and dragged its subtree with it)
// for the whole duration of a turn. The stream belongs to no component — the
// pump is module-level here, installed once (`initAgentStore`), and consumers
// subscribe to the slice they actually read.
//
// Views are keyed `${workspaceRoot}:${sessionId}`: a parked workspace's actors
// keep streaming after a switch, so the envelope's root routes each event to the
// right buffer.

import { create } from 'zustand';
import * as agent from '@/lib/agent-ipc';
import {
	acceptCodeModeState,
	type CodeModeState,
} from '@/lib/agent-ipc/code-mode';
import type { AgentEventEnvelope, UiEvent } from '@/types';
import { applyEvent, applyEvents } from '@/features/chat/hooks/apply-event';
import {
	hasRunningChildren,
	type RunningChild,
} from '@/features/chat/hooks/running-children';
import {
	emptyView,
	type BgJob,
	type ChildSegment,
	type SessionView,
	type StreamItem,
} from '@/features/chat/hooks/stream-view';
import { notifyForEvent } from '@/lib/notifications';
import { streams } from './session-stream';
import { toast } from '@/lib/toast';

/** Composite view key — workspace root + per-workspace session id. Internal:
 *  callers go through the selectors below, which own that lookup. */
const viewKey = (root: string, id: number) => `${root}:${id}`;

/** Stable "no view yet" handle: a selector must not mint a fresh object. */
const EMPTY_VIEW: SessionView = emptyView();
const EMPTY_KEYS: ReadonlySet<string> = new Set();

/** The buffer the pump mints for a session that has no view yet — a turn can
 *  start before its history was folded (a parked workspace still streaming, or
 *  an open that has not answered). Marked provisional so `loadView` knows its
 *  rows are a fragment and may replace them with the fold. */
const provisionalView = (): SessionView => ({
	...emptyView(),
	provisional: true,
});

/** A recovery snapshot can confirm a running turn before its next
 *  StateChanged. Otherwise mirror `AgentState::is_active`. */
function isRunningView({ state, streaming }: SessionView): boolean {
	if (streaming) return true;
	return (
		state !== null &&
		state !== 'Idle' &&
		state !== 'Finished' &&
		!(typeof state === 'object' && 'Failed' in state)
	);
}

function runningKeysOf(views: Map<string, SessionView>): Set<string> {
	const out = new Set<string>();
	for (const [k, v] of views) {
		if (isRunningView(v)) out.add(k);
	}
	return out;
}

function sameKeys(a: ReadonlySet<string>, b: ReadonlySet<string>): boolean {
	if (a.size !== b.size) return false;
	for (const k of a) if (!b.has(k)) return false;
	return true;
}

/** Index of the LAST item matching `pred`, or -1 — a repeated child id names the
 *  newest card, which is the one the page is still drawing. */
function lastIndexWhere<T>(
	items: readonly T[],
	pred: (item: T) => boolean
): number {
	for (let i = items.length - 1; i >= 0; i--) if (pred(items[i])) return i;
	return -1;
}

interface AgentStore {
	views: Map<string, SessionView>;
	/** Kept in sync with `views` so its IDENTITY is stable while the same
	 *  sessions are running — a selector returning a fresh Set re-renders on
	 *  every batch. */
	runningKeys: ReadonlySet<string>;
	/** Finished children the reader cleared out of each session's 子代理 view,
	 *  keyed `${root}:${id}` then by `childKey`. Outside the view because the
	 *  list itself is re-derived from the log on every event and from history on
	 *  every reopen — a set is what makes a clear stick. */
	dismissedChildren: Map<string, ReadonlySet<string>>;
	/** Foreground session + the root it lives in. Set by the app shell. */
	workspaceRoot: string;
	activeId: number;
	// Header chips.
	gitInfo: agent.GitInfo | null;
	ctxWindow: number;
	orchActive: boolean;
	modelCost: agent.ModelItem['cost'];
	routeModels?: agent.ModelItem[];

	setWorkspaceRoot: (root: string) => void;
	setActiveId: (id: number) => void;
	/** Install a rebuilt view for `id` — used when a session has no live buffer.
	 *  An existing live buffer keeps its rows/state; only missing meter and
	 *  pagination metadata are seeded from the persisted snapshot. */
	loadView: (
		root: string,
		id: number,
		view: SessionView,
		meta?: {
			historyStart?: number;
			historyTotal?: number;
			turnTotal?: number;
			turnOffset?: number;
			runTotal?: number;
			taskTotal?: number;
		},
		replace?: boolean,
		flushed?: UiEvent[]
	) => void;
	/** Prepend an older-history page — `items` are folded StreamItems already
	 *  stamped with global `hi`s. Idempotent: a stale `before` resolves to a page
	 *  whose `historyStart` is no longer older than the loaded window's, and
	 *  prepending it again would duplicate items AND their `hi` stamps →
	 *  duplicate turn/mark ids → several rail marks matching `activeId`. */
	prependItems: (
		root: string,
		id: number,
		items: StreamItem[],
		historyStart: number,
		turnOffset?: number
	) => void;
	/** Drop a session's cached view — session ids are never reused after
	 *  deletion, but the map would otherwise keep dead buffers forever, and
	 *  `loadView`'s no-overwrite rule would resurrect one if an id ever did
	 *  collide again. */
	dropView: (root: string, id: number) => void;
	/** Drop all cached views, stream cursors, dismissed children and browser
	 *  restore keys belonging to `root` when a workspace is removed. */
	dropWorkspaceViews: (root: string) => void;
	/** Fold a finished subagent's own history onto its card: the body segments,
	 *  and its tool rows spliced in right behind the card so the stream's fold
	 *  nests them under it. A missing card or an already replayed one is a
	 *  no-op — the fetch may land after the view was rebuilt or switched. */
	applyChildTranscript: (
		root: string,
		id: number,
		childId: number,
		segments: ChildSegment[],
		rows: StreamItem[],
		/** `keepRunning`: the card is still open. The body is applied so far, but
		 *  the card is NOT marked replayed — the live stream keeps appending. */
		opts?: { keepRunning?: boolean }
	) => void;
	/** Redraw the cards of subagents the session is still running. A webview that
	 *  reloaded mid-turn lost every event that drew them, and history keeps no
	 *  row for a child that has not reported, so the kernel's live registry is
	 *  the only description left — without a card there is no 子代理 dock entry
	 *  either. A card already on screen is updated in place (its parked
	 *  question), never duplicated: the live stream may have drawn it first. */
	seedRunningChildren: (
		root: string,
		id: number,
		children: readonly RunningChild[]
	) => void;
	/** Replace a session's background-job list — a `bg_list` seed or the list
	 *  a `bg_control` call returned. Live updates arrive as `husk:bg_jobs`. */
	setBgJobs: (root: string, id: number, jobs: BgJob[]) => void;
	setCodeMode: (root: string, id: number, state: CodeModeState) => void;
	/** Park a「等待插入」row — a steer the composer just sent. The host says
	 *  nothing when it takes one, so the row outlives the IPC call and drops
	 *  only on the echo (`UserSteer` / a late `UserPrompt`) or a failed send. */
	addPendingSteer: (root: string, id: number, text: string) => void;
	/** Retire one pending steer — the echo landed or the send failed. */
	dropPendingSteer: (root: string, id: number, text: string) => void;
	/** Clear finished children from a session's 子代理 view: the running and
	 *  parked ones stay, the ended ones are not drawn again. The chat stream's
	 *  own delegate cards are untouched — they are the turn's record. */
	dismissChildren: (root: string, id: number, keys: readonly string[]) => void;
}

// History contains neither parent nor child requests. Reattach live cards
// to the folded rows, including requests that arrived during the read.
function pendingEvents(view: SessionView): UiEvent[] {
	const events: UiEvent[] = [];
	for (const row of view.items) {
		if (row.kind !== 'tool' && row.kind !== 'approval') continue;
		const card = row.kind === 'tool' ? row.approval : row;
		if (!card || card.resolved) continue;
		events.push({
			ApprovalRequested: {
				request_id: card.requestId,
				call_id: row.callId,
				child_id: row.childId,
				tool_name: row.kind === 'tool' ? row.name : row.toolName,
				diff: card.diff ?? '',
				fuzzy: card.fuzzy ?? false,
				actions: card.actions,
			},
		});
	}
	return events;
}

/** Status can recover a missed phase transition without replaying an event
 * or creating a new turn. The caller has checked the snapshot sequence. */
export function restoreCompaction(
	root: string,
	id: number,
	status: agent.StreamStatus
) {
	if (!status.running || status.conflict) return;
	useAgentStore.setState((s) => {
		const key = viewKey(root, id);
		const view = s.views.get(key);
		if (!view || (view.instance != null && view.instance !== status.instance))
			return s;
		const compacting = status.compacting === true;
		if ((view.state === 'Compacting') === compacting) return s;
		const views = new Map(s.views);
		views.set(key, {
			...view,
			state: compacting ? 'Compacting' : null,
			streaming: true,
			compactionStartedAt: undefined,
		});
		return { views, runningKeys: runningKeysOf(views) };
	});
}

export function restoreInteractions(
	root: string,
	id: number,
	revision: number,
	live: Awaited<ReturnType<typeof agent.activeChildren>>
) {
	const children = new Set(live.children.map((child) => child.child_id));
	const events: UiEvent[] = (live.approvals ?? []).filter(
		({ ApprovalRequested: a }) => a.child_id != null && children.has(a.child_id)
	);
	if (live.parent_approval) {
		const a = live.parent_approval.ApprovalRequested;
		events.push(
			{
				StateChanged: {
					AwaitingToolConfirmation: {
						tool_name: a.tool_name,
						diff_summary: a.diff,
					},
				},
			},
			live.parent_approval
		);
	}
	if (live.question) events.push(live.question);
	if (!events.length) return;
	useAgentStore.setState((s) => {
		const k = viewKey(root, id);
		const view = s.views.get(k);
		if (!view || (view.interactionRevision ?? 0) !== revision) return s;
		const views = new Map(s.views);
		views.set(k, applyEvents(view, events));
		return { views, runningKeys: runningKeysOf(views) };
	});
}

export const useAgentStore = create<AgentStore>((set) => ({
	views: new Map(),
	runningKeys: EMPTY_KEYS,
	dismissedChildren: new Map(),
	workspaceRoot: '',
	activeId: 0,
	gitInfo: null,
	ctxWindow: 0,
	orchActive: false,
	modelCost: undefined,

	setWorkspaceRoot: (root) => set({ workspaceRoot: root }),
	setActiveId: (id) => set({ activeId: id }),

	loadView: (root, id, view, meta, replace = false, flushed) =>
		set((s) => {
			const k = viewKey(root, id);
			const cached = s.views.get(k);
			const existing = replace ? undefined : cached;
			// A status read can finish before the page, even on a forced reload.
			if (
				cached?.codeMode &&
				(cached.instance == null || cached.instance === view.instance)
			)
				view = { ...view, codeMode: cached.codeMode };
			if (flushed?.length) {
				// Apply live counts and queue revisions after the persisted totals.
				view = foldBatch({ ...view, ...meta }, flushed);
				meta = undefined;
			}
			const streaming = existing?.streaming || view.streaming;
			// A checkpoint can lag a live cost update, even on a provisional
			// buffer. Authoritative replacements start from their own balance.
			const sessionCost = existing?.sessionCost ?? view.sessionCost;
			// An empty cache cannot supply rows for a nonempty page. Preserve
			// live state (clocks, pending interactions) when filling in history.
			if (
				existing &&
				(existing.provisional ||
					(!existing.items.length &&
						view.items.length > 0 &&
						!existing.historyConflict))
			) {
				const next = new Map(s.views);
				next.set(k, {
					...applyEvents(
						meta ? { ...view, ...meta } : view,
						pendingEvents(existing)
					),
					sessionCost,
					// A provisional view may also be the disconnected actor's last
					// frame. Only its newer stream tail can override the checkpoint.
					compactedPrompt: flushed
						? (existing.compactedPrompt ?? view.compactedPrompt)
						: view.compactedPrompt,
					interactionRevision: existing.interactionRevision,
					attempt: existing.attempt,
					state: existing.state,
					streaming,
					turnOpen: existing.turnOpen,
					turnStartedAt: existing.turnStartedAt,
					compactionStartedAt: existing.compactionStartedAt,
					pendingQuestion: existing.pendingQuestion,
					// The `bg_list` seed writes a list history never had; a live
					// `husk:bg_jobs` snapshot is newer than the persisted record.
					bgJobs: existing.bgJobs,
					bgJobsAt: existing.bgJobsAt,
				});
				const keys = runningKeysOf(next);
				return {
					views: next,
					runningKeys: sameKeys(s.runningKeys, keys) ? s.runningKeys : keys,
				};
			}
			if (existing) {
				// A live buffer can predate the open response. Never replace its
				// rows/state, but fill a missing meter/breakdown from the persisted
				// snapshot — otherwise a session opened while events were already
				// flowing shows 0 tokens/context until its next Usage event.
				const cur = existing.usage;
				const inc = view.usage;
				const hasReading =
					cur.prompt > 0 ||
					cur.completion > 0 ||
					cur.cachedTokens > 0 ||
					cur.cacheWriteTokens > 0 ||
					cur.contextWindow > 0;
				const incomingReading =
					inc.prompt > 0 ||
					inc.completion > 0 ||
					inc.cachedTokens > 0 ||
					inc.cacheWriteTokens > 0 ||
					inc.contextWindow > 0;
				const usage = !hasReading && incomingReading ? inc : cur;
				const contextBreakdown = hasReading
					? existing.contextBreakdown
					: view.contextBreakdown;
				const compactedPrompt = hasReading
					? existing.compactedPrompt
					: (existing.compactedPrompt ?? view.compactedPrompt);
				// The 子代理 list's whole-log snapshot is not derived from the live
				// rows and does not go stale with them: a buffer minted before `open`
				// answered has none, and without seeding it the sidebar would list only
				// the children that happened to replay onto this page.
				const feedChildren = existing.feedChildren ?? view.feedChildren;
				// Pagination is deliberately NOT seeded here. `historyStart` says
				// "items[0] is row historyStart of the full log", and a live buffer
				// built from events cannot promise that: its rows are whatever
				// streamed in since the webview attached, which may start, end or
				// overlap anywhere relative to the page `open` returned. Writing the
				// page's start anyway made `useHasMoreHistory` light up with phantom
				// rail dots and let `prependItems` splice in a page that duplicated
				// or skipped rows. A live buffer keeps its own value (undefined when
				// it has none), exactly as it did before this branch existed.
				const historyStart = existing.historyStart ?? view.historyStart;
				const historyTotal = existing.historyTotal ?? view.historyTotal;
				const turnTotal = existing.turnTotal ?? view.turnTotal;
				const turnOffset = existing.turnOffset ?? view.turnOffset;
				// Counts, unlike pagination, are absolute — the persisted snapshot is
				// the base a live buffer may be missing. A buffer that already tracks
				// them keeps its own figure: `husk:session_counts` re-bases it to the
				// committed history at every turn end, so it is never behind for long
				// and is exact after /clear or compaction.
				const runTotal = existing.runTotal ?? meta?.runTotal ?? view.runTotal;
				const taskTotal =
					existing.taskTotal ?? meta?.taskTotal ?? view.taskTotal;
				if (
					streaming === existing.streaming &&
					usage === existing.usage &&
					sessionCost === existing.sessionCost &&
					compactedPrompt === existing.compactedPrompt &&
					contextBreakdown === existing.contextBreakdown &&
					feedChildren === existing.feedChildren &&
					historyStart === existing.historyStart &&
					historyTotal === existing.historyTotal &&
					turnTotal === existing.turnTotal &&
					turnOffset === existing.turnOffset &&
					runTotal === existing.runTotal &&
					taskTotal === existing.taskTotal
				) {
					return s;
				}
				const next = new Map(s.views);
				next.set(k, {
					...existing,
					streaming,
					usage,
					sessionCost,
					compactedPrompt,
					contextBreakdown,
					feedChildren,
					historyStart,
					historyTotal,
					turnTotal,
					turnOffset,
					runTotal,
					taskTotal,
				});
				return {
					views: next,
					runningKeys:
						streaming && !s.runningKeys.has(k)
							? new Set(s.runningKeys).add(k)
							: s.runningKeys,
				};
			}
			const next = new Map(s.views);
			next.set(k, meta ? { ...view, ...meta } : view);
			const keys = runningKeysOf(next);
			return {
				views: next,
				runningKeys: sameKeys(s.runningKeys, keys) ? s.runningKeys : keys,
			};
		}),

	prependItems: (root, id, items, historyStart, turnOffset) =>
		set((s) => {
			const k = viewKey(root, id);
			const v = s.views.get(k);
			if (!v) return s;
			if (v.historyStart != null && historyStart >= v.historyStart) return s;
			const next = new Map(s.views);
			next.set(k, {
				...v,
				items: [...items, ...v.items],
				historyStart,
				turnOffset: turnOffset ?? v.turnOffset,
			});
			return { views: next };
		}),

	dropView: (root, id) =>
		set((s) => {
			const k = viewKey(root, id);
			streams.drop(k);
			try {
				sessionStorage.removeItem('husk.browser.' + JSON.stringify([root, id]));
			} catch {}
			// The session's cleared-child set belongs to this session's view and goes
			// with it. Its keys carry the delegate row's index, so a key still names
			// one child even when a restarted process reused its id.
			let dismissed = s.dismissedChildren;
			if (dismissed.has(k)) {
				const copy = new Map(dismissed);
				copy.delete(k);
				dismissed = copy;
			}
			if (!s.views.has(k)) {
				return dismissed === s.dismissedChildren
					? s
					: { dismissedChildren: dismissed };
			}
			const next = new Map(s.views);
			next.delete(k);
			const keys = runningKeysOf(next);
			return {
				views: next,
				runningKeys: sameKeys(s.runningKeys, keys) ? s.runningKeys : keys,
				dismissedChildren: dismissed,
			};
		}),

	dropWorkspaceViews: (root) =>
		set((s) => {
			const prefix = `${root}:`;
			let nextViews = s.views;
			let nextDismissed = s.dismissedChildren;
			for (const k of s.views.keys()) {
				if (!k.startsWith(prefix)) continue;
				if (nextViews === s.views) nextViews = new Map(s.views);
				nextViews.delete(k);
				streams.drop(k);
			}
			for (const k of s.dismissedChildren.keys()) {
				if (!k.startsWith(prefix)) continue;
				if (nextDismissed === s.dismissedChildren)
					nextDismissed = new Map(s.dismissedChildren);
				nextDismissed.delete(k);
			}
			try {
				const browserPrefix = 'husk.browser.' + JSON.stringify([root]);
				const rootPrefix = browserPrefix.slice(0, -1) + ',';
				for (let i = sessionStorage.length - 1; i >= 0; i--) {
					const key = sessionStorage.key(i);
					if (key?.startsWith(rootPrefix)) sessionStorage.removeItem(key);
				}
			} catch {}
			if (nextViews === s.views && nextDismissed === s.dismissedChildren)
				return s;
			const keys = runningKeysOf(nextViews);
			return {
				views: nextViews,
				runningKeys: sameKeys(s.runningKeys, keys) ? s.runningKeys : keys,
				dismissedChildren: nextDismissed,
			};
		}),

	applyChildTranscript: (root, id, childId, segments, rows, opts) =>
		set((s) => {
			const k = viewKey(root, id);
			const v = s.views.get(k);
			if (!v) return s;
			const at = lastIndexWhere(
				v.items,
				(it) =>
					it.kind === 'tool' &&
					it.parent === 'delegate' &&
					it.childId === childId
			);
			const card = v.items[at];
			if (card?.kind !== 'tool' || card.transcriptLoaded) return s;
			// A running card's body is a snapshot of a turn still in flight: the live
			// stream is already appending to it, and splicing the snapshot's rows in
			// behind rows that arrived after it would break the segment indexes.
			if (opts?.keepRunning && card.segments?.length) return s;
			// A display record may have already populated this child. Hydrate
			// its prose and direct calls once, preserving recorded descendants.
			const recorded = v.items.filter(
				(row): row is Extract<StreamItem, { kind: 'tool' }> =>
					row.kind === 'tool' &&
					row.childId === childId &&
					row.parent !== 'delegate' &&
					row.hi != null &&
					row.hi === card.hi
			);
			const items = v.items.slice();
			let hydrated = rows;
			if (recorded.length && rows.length) {
				const old = new Set<StreamItem>(recorded);
				for (let i = items.length - 1; i > at; i--)
					if (old.has(items[i])) items.splice(i, 1);
				const direct = new Set(
					rows.flatMap((row) =>
						row.kind === 'tool' && row.callId ? [row.callId] : []
					)
				);
				const nested = recorded.filter(
					(row) => row.parent && direct.has(row.parent)
				);
				const parents = new Set(nested.map((row) => row.parent));
				const descendants = new Set(nested.map((row) => row.callId));
				for (const row of recorded)
					if (row.parent && descendants.has(row.parent)) {
						nested.push(row);
						descendants.add(row.callId);
					}
				hydrated = [
					...rows.filter(
						(row) => row.kind !== 'tool' || !parents.has(row.parent)
					),
					...nested,
				];
			}
			items[at] = opts?.keepRunning
				? { ...card, segments }
				: { ...card, segments, transcriptLoaded: true };
			// Right AFTER the card: the stream's fold walks items in order and
			// attaches each row to the child its `childId` names.
			items.splice(at + 1, 0, ...hydrated);
			const next = new Map(s.views);
			next.set(k, { ...v, items });
			return { views: next };
		}),

	seedRunningChildren: (root, id, children) =>
		set((s) => {
			const k = viewKey(root, id);
			const v = s.views.get(k);
			if (!v || children.length === 0) return s;
			const items = v.items.slice();
			let touched = false;
			for (const child of children) {
				const at = lastIndexWhere(
					items,
					(it) =>
						it.kind === 'tool' &&
						it.parent === 'delegate' &&
						it.childId === child.childId
				);
				if (at < 0) {
					// No card at all — the child started before the webview reloaded, so
					// nothing but this can draw it. `content` stays unset: it is running,
					// which is also what keeps it in the 子代理 dock and its pill.
					items.push({
						kind: 'tool',
						name: child.name,
						args: child.task,
						parent: 'delegate',
						childId: child.childId,
						callId: 'child:' + child.childId,
						background: child.background,
						...(child.waiting ? { waiting: child.waiting } : {}),
						startedAt: Date.now(),
					});
					touched = true;
					continue;
				}
				const card = items[at];
				if (card.kind !== 'tool') continue;
				// The history body of a parked child is an early return. A
				// terminal result from the live stream must never be reopened.
				if (card.content !== undefined && card.waiting == null) continue;
				items[at] = {
					...card,
					callId: card.callId ?? 'child:' + child.childId,
					content: undefined,
					waiting: child.waiting,
					background: child.background ?? card.background,
				};
				touched = true;
			}
			if (!touched) return s;
			const next = new Map(s.views);
			next.set(k, { ...v, items });
			return { views: next };
		}),

	setCodeMode: (root, id, state) =>
		set((s) => {
			const k = viewKey(root, id);
			const view = s.views.get(k) ?? provisionalView();
			const codeMode = acceptCodeModeState(view.codeMode, state, root, id);
			if (codeMode === view.codeMode) return s;
			const views = new Map(s.views);
			views.set(k, { ...view, codeMode });
			return { views };
		}),

	setBgJobs: (root, id, jobs) =>
		set((s) => {
			const k = viewKey(root, id);
			const v = s.views.get(k);
			if (!v) return s;
			const next = new Map(s.views);
			next.set(k, { ...v, bgJobs: jobs, bgJobsAt: Date.now() });
			return { views: next };
		}),

	addPendingSteer: (root, id, text) =>
		set((s) => {
			const k = viewKey(root, id);
			const v = s.views.get(k);
			if (!v) return s;
			const next = new Map(s.views);
			next.set(k, { ...v, pendingSteers: [...v.pendingSteers, text] });
			return { views: next };
		}),

	dropPendingSteer: (root, id, text) =>
		set((s) => {
			const k = viewKey(root, id);
			const v = s.views.get(k);
			if (!v) return s;
			const at = v.pendingSteers.indexOf(text);
			if (at < 0) return s;
			const next = new Map(s.views);
			next.set(k, {
				...v,
				pendingSteers: [
					...v.pendingSteers.slice(0, at),
					...v.pendingSteers.slice(at + 1),
				],
			});
			return { views: next };
		}),

	dismissChildren: (root, id, keys) =>
		set((s) => {
			if (keys.length === 0) return s;
			const k = viewKey(root, id);
			const cur = s.dismissedChildren.get(k);
			const next = new Set<string>(cur);
			let added = false;
			for (const key of keys) {
				if (next.has(key)) continue;
				next.add(key);
				added = true;
			}
			if (!added) return s;
			const map = new Map(s.dismissedChildren);
			map.set(k, next);
			return { dismissedChildren: map };
		}),
}));

/** The foreground session's view — a stable reference until that session's own
 *  buffer changes. */
export function useActiveView(): SessionView {
	return useAgentStore(
		(s) => s.views.get(viewKey(s.workspaceRoot, s.activeId)) ?? EMPTY_VIEW
	);
}

/** Subscribe to a field of the foreground view without rerendering for
 * unrelated streaming text. Selectors should return stable references or
 * primitives, just like a regular Zustand selector. */
export function useActiveViewSelector<T>(select: (view: SessionView) => T): T {
	return useAgentStore((s) =>
		select(s.views.get(viewKey(s.workspaceRoot, s.activeId)) ?? EMPTY_VIEW)
	);
}

/** Whether the foreground session has older history to pull. A boolean, so a
 *  consumer re-renders when it flips, not on every delta. */
export function useHasMoreHistory(): boolean {
	return useAgentStore(
		(s) =>
			(s.views.get(viewKey(s.workspaceRoot, s.activeId))?.historyStart ?? 0) > 0
	);
}

/** Whether a session's view exists yet. The view is folded from history
 *  asynchronously, so anything that has to write INTO it (the `bg_list` seed)
 *  must wait: a write with no view is dropped, not queued. */
export function useHasView(root: string, id: number): boolean {
	return useAgentStore((s) => s.views.has(viewKey(root, id)));
}

/** A session's view outside React, whether or not it is the foreground one. */
export function viewNow(root: string, id: number): SessionView | undefined {
	return useAgentStore.getState().views.get(viewKey(root, id));
}

/** Whether a session's turn is in flight, read outside React. A fold of
 *  persisted history asks this to know whether the live stream will complete
 *  the rows it sees: a `delegate` call with no result yet is only a child that
 *  died with the process when nothing is running any more. */
export function isRunningNow(root: string, id: number): boolean {
	const v = useAgentStore.getState().views.get(viewKey(root, id));
	return v ? isRunningView(v) : false;
}

/** Whether a session has a delegated subagent still running — a boolean, so a
 *  sidebar row re-renders when it flips rather than on every delta. */
export function useHasRunningChildren(root: string, id: number): boolean {
	return useAgentStore((s) => {
		const v = s.views.get(viewKey(root, id));
		return v ? hasRunningChildren(v) : false;
	});
}

export function useRunningKeys(): ReadonlySet<string> {
	return useAgentStore((s) => s.runningKeys);
}

/** The children a session's reader cleared out of the 子代理 view — a stable
 *  Set while nothing is cleared, so the derived list keeps its identity. */
export function useDismissedChildren(
	root: string,
	id: number
): ReadonlySet<string> {
	return useAgentStore(
		(s) => s.dismissedChildren.get(viewKey(root, id)) ?? EMPTY_KEYS
	);
}

/** A legacy model name is priceable only when it identifies one deployment. */
export function usageCost(
	models: agent.ModelItem[] | undefined,
	usage: Pick<SessionView['usage'], 'provider' | 'model'>
) {
	if (!usage.model) return undefined;
	const matches = models?.filter(
		(m) =>
			m.model === usage.model &&
			(usage.provider === undefined || m.provider === usage.provider)
	);
	return matches?.length === 1 ? matches[0].cost : undefined;
}

export function useAgentChips(usage: SessionView['usage']): {
	gitInfo: agent.GitInfo | null;
	ctxWindow: number;
	modelCost: agent.ModelItem['cost'];
} {
	const gitInfo = useAgentStore((s) => s.gitInfo);
	const ctxWindow = useAgentStore((s) =>
		s.orchActive && usage.contextWindow > 0 ? usage.contextWindow : s.ctxWindow
	);
	const modelCost = useAgentStore((s) => usageCost(s.routeModels, usage));
	return { gitInfo, ctxWindow, modelCost };
}

/** Read the foreground view outside React (callbacks that run after a render
 *  they captured — the stale-closure case a ref used to guard). */
export function activeViewNow(): SessionView {
	const s = useAgentStore.getState();
	return s.views.get(viewKey(s.workspaceRoot, s.activeId)) ?? EMPTY_VIEW;
}

// ---------------------------------------------------------------- the pump

/** Git + model chips: refreshed on session switch and at every streaming edge
 *  (a turn is the main thing that dirties the tree and may switch the model). */
/** Only the newest `getModelInfo` may write the chips. Session switches and
 *  streaming edges issue overlapping reads, and IPC resolves in completion
 *  order — a slow response for the session just left would otherwise pin the
 *  header to the previous model's window and price, which is the same A→B→A
 *  flip the composer picker already guards against with its own stamp. */
let chipsSeq = 0;

/** Refresh after the actor confirms a deployment or the selection changes. */
export function refreshAgentChips() {
	const seq = ++chipsSeq;
	const root = useAgentStore.getState().workspaceRoot;
	void agent
		.getGitInfo()
		.then((g) => {
			if (seq === chipsSeq && useAgentStore.getState().workspaceRoot === root)
				useAgentStore.setState({ gitInfo: g });
		})
		.catch(() => {});
	void agent
		.getModelInfo()
		.then((info) => {
			// Stale: a newer read was issued after this one, so this response
			// describes a session that is no longer in front.
			if (!info || seq !== chipsSeq) return;
			const cur =
				info.models.find(
					(m) =>
						m.model === info.active_model && m.provider === info.active_provider
				) ?? info.models.find((m) => m.model === info.active_model);
			useAgentStore.setState({
				// Match the engine default for a direct model with no declared window.
				ctxWindow: cur?.context_window || 256_000,
				orchActive: info.active_orch === 'on',
				modelCost: cur?.cost,
				routeModels: info.models,
			});
		})
		.catch(() => {});
}

function validEnvelope(env: AgentEventEnvelope): boolean {
	if (
		!env ||
		!Number.isSafeInteger(env.session) ||
		(env.root != null && typeof env.root !== 'string')
	)
		return false;
	const e = env.event;
	if (typeof e === 'string') return e === 'TurnRetry';
	if (!e || typeof e !== 'object' || Object.keys(e).length !== 1) return false;
	if ('TextDelta' in e) return typeof e.TextDelta?.text === 'string';
	if ('ReasoningDelta' in e) return typeof e.ReasoningDelta?.text === 'string';
	if ('Custom' in e) return typeof e.Custom?.kind === 'string';
	if ('StreamAttempt' in e)
		return (
			Number.isSafeInteger(e.StreamAttempt?.id) &&
			(e.StreamAttempt.replaces == null ||
				Number.isSafeInteger(e.StreamAttempt.replaces)) &&
			(e.StreamAttempt.child_id == null ||
				Number.isSafeInteger(e.StreamAttempt.child_id))
		);
	if ('UserPrompt' in e) return typeof e.UserPrompt === 'string';
	if ('UserSteer' in e) return typeof e.UserSteer === 'string';
	if ('SystemMessage' in e) return typeof e.SystemMessage === 'string';
	if ('Error' in e) return typeof e.Error === 'string';
	if ('QueuedPrompts' in e)
		return (
			Array.isArray(e.QueuedPrompts?.items) &&
			e.QueuedPrompts.items.every((item) => typeof item === 'string')
		);
	if ('ToolCallStarted' in e || 'ToolCallQueued' in e) {
		const tool = 'ToolCallStarted' in e ? e.ToolCallStarted : e.ToolCallQueued;
		return (
			typeof tool?.name === 'string' && typeof tool.args_preview === 'string'
		);
	}
	if ('ToolCallFinished' in e)
		return (
			typeof e.ToolCallFinished?.name === 'string' &&
			typeof e.ToolCallFinished.content === 'string' &&
			typeof e.ToolCallFinished.ok === 'boolean'
		);
	if ('AssistantMessage' in e) return typeof e.AssistantMessage === 'string';
	if ('StateChanged' in e)
		return (
			e.StateChanged != null &&
			['string', 'object'].includes(typeof e.StateChanged)
		);
	if ('ApprovalRequested' in e)
		return (
			Number.isSafeInteger(e.ApprovalRequested?.request_id) &&
			typeof e.ApprovalRequested.tool_name === 'string' &&
			typeof e.ApprovalRequested.diff === 'string' &&
			(e.ApprovalRequested.actions == null ||
				(Array.isArray(e.ApprovalRequested.actions) &&
					e.ApprovalRequested.actions.every(
						(a) => typeof a?.id === 'string' && typeof a.label === 'string'
					)))
		);
	if ('QuestionAsked' in e)
		return (
			Number.isSafeInteger(e.QuestionAsked?.request_id) &&
			typeof e.QuestionAsked.question === 'string' &&
			Array.isArray(e.QuestionAsked.options) &&
			e.QuestionAsked.options.every((o) => typeof o?.label === 'string')
		);
	return Object.values(e)[0] != null;
}

function foldBatch(view: SessionView, events: UiEvent[]): SessionView {
	let result: SessionView;
	try {
		result = applyEvents(view, events);
	} catch {
		// The usual path copies history once. Only replay the failed
		// session individually, always starting from its untouched view.
		result = view;
		for (const event of events) {
			try {
				result = applyEvent(result, event);
			} catch (error) {
				console.error('Invalid agent event skipped', error);
			}
		}
	}
	if (
		events.some(
			(e) =>
				typeof e === 'string' ||
				'StateChanged' in e ||
				'ApprovalRequested' in e ||
				'ApprovalTimedOut' in e ||
				'QuestionAsked' in e ||
				'QuestionAnswered' in e ||
				'QuestionTimedOut' in e ||
				'UserPrompt' in e ||
				'ToolCallFinished' in e
		)
	)
		return {
			...result,
			interactionRevision: (view.interactionRevision ?? 0) + 1,
		};
	return result;
}

let disposeStore: (() => void) | null = null;

/** Install the kernel subscription and chip refreshes once. Returning the
 * disposer lets app teardown/HMR and integration tests release every listener. */
export function initAgentStore(): () => void {
	if (disposeStore) return disposeStore;
	let disposed = false;
	let unlisten: (() => void) | undefined;

	// Coalesce the kernel stream into ~60 fps batches: the engine already merges
	// deltas (~120 chars/event), but turn-end flushes and tool transitions land
	// as bursts, and one commit per frame beats one per event.
	const queue: AgentEventEnvelope[] = [];
	let timer: ReturnType<typeof setTimeout> | null = null;
	const flush = () => {
		timer = null;
		if (queue.length === 0) return;
		const batch = queue.splice(0, queue.length);
		try {
			const s = useAgentStore.getState();
			const next = new Map(s.views);
			// Group by session so each view copies its history once per batch.
			const byView = new Map<string, AgentEventEnvelope['event'][]>();
			for (const env of batch) {
				const { session, event, root } = env;
				const k = viewKey(root ?? '', session);
				if (!streams.pending(k, env)) continue;
				if (
					typeof event === 'object' &&
					'Custom' in event &&
					(event.Custom.kind === 'code_mode.publication' ||
						event.Custom.kind === 'execution_strategy.changed')
				) {
					const view = next.get(k) ?? provisionalView();
					try {
						const codeMode = acceptCodeModeState(
							view.codeMode,
							event.Custom.payload,
							root ?? '',
							session
						);
						if (codeMode !== view.codeMode) next.set(k, { ...view, codeMode });
					} catch (error) {
						console.error('Invalid code mode event skipped', error);
					}
					continue;
				}
				streams.recordApplied(k, env);
				const g = byView.get(k);
				if (g) g.push(event);
				else byView.set(k, [event]);
			}
			for (const [k, events] of byView) {
				next.set(k, foldBatch(next.get(k) ?? provisionalView(), events));
			}
			// NOTE: `activeId` is deliberately NOT driven by events — otherwise a
			// background session's traffic yanks the visible session, and the
			// frontend's pointer diverges from the backend's `active_id`.
			useAgentStore.setState({
				views: next,
				runningKeys: (() => {
					const keys = runningKeysOf(next);
					return sameKeys(s.runningKeys, keys) ? s.runningKeys : keys;
				})(),
			});
		} catch (error) {
			// One malformed event must not kill the pump: the next batch still runs
			// and the rest of the kernel stream keeps folding.
			console.error('agent event batch failed:', error);
		}
	};

	let stopConnection: (() => void) | undefined;
	void agent
		.onCoreConnection((state) => {
			if (disposed) return;
			const disconnected =
				state === 'disconnected' ||
				state === 'shutdown' ||
				state === 'upgrading';
			if (
				disconnected ||
				state === 'reconnected' ||
				state === 'resync' ||
				state === 'selection_removed'
			) {
				if (timer != null) clearTimeout(timer);
				timer = null;
				queue.length = 0;
				streams.clear();
				++chipsSeq;
				if (disconnected) {
					// Pending approval and question cards belong to the old binding.
					// The composer's unsent drafts live separately from these buffers.
					useAgentStore.setState(({ views, workspaceRoot, activeId }) => {
						const visible = viewKey(workspaceRoot, activeId);
						const retained = new Map<string, SessionView>();
						for (const [key, view] of views) {
							if (key !== visible && !view.historyConflict) continue;
							// Keep the visible transcript until the new snapshot arrives.
							// Only conflicts must survive an ordinary history reload.
							retained.set(key, {
								...view,
								state: null,
								turnOpen: false,
								streaming: false,
								provisional: !view.historyConflict,
								instance: undefined,
								conflictId: undefined,
								codeMode: undefined,
								pendingSteers: [],
								pendingQuestion: undefined,
								interactionRevision: (view.interactionRevision ?? 0) + 1,
								items: view.items.flatMap((row): StreamItem[] => {
									if (row.kind === 'approval' && !row.resolved) return [];
									if (
										row.kind === 'tool' &&
										row.approval &&
										!row.approval.resolved
									)
										return [{ ...row, approval: undefined }];
									return [row];
								}),
							});
						}
						return { views: retained, runningKeys: EMPTY_KEYS };
					});
				}
			}
			window.dispatchEvent(
				new CustomEvent('husk:core-connection', { detail: state })
			);
		})
		.then((stop) => {
			if (disposed) stop();
			else stopConnection = stop;
		});

	void agent
		.onAgentEvent((env) => {
			if (disposed) return;
			if (!validEnvelope(env)) {
				console.error('Invalid agent event skipped');
				return;
			}
			const s = useAgentStore.getState();
			const modelChanged =
				typeof env.event === 'object' &&
				'Custom' in env.event &&
				env.event.Custom.kind === 'husk:model_changed' &&
				(env.root ?? '') === s.workspaceRoot &&
				env.session === s.activeId
					? env.event.Custom
					: null;
			const accepted = streams.accept(
				viewKey(env.root ?? '', env.session),
				env
			);
			// Control events reflect confirmed actor state: a snapshot race must
			// not hide a model/orch change or its failure.
			if (!accepted && !modelChanged) return;
			if (
				accepted &&
				(typeof env.event !== 'object' || !('SystemMessage' in env.event))
			) {
				queue.push(env);
			}
			try {
				// The notification rule reads the pointer NOW rather than from the batch
				// below — "can the user see this" is about this instant, and a background
				// session finishing is exactly what the bell exists for.
				if (modelChanged) {
					const payload = modelChanged.payload as
						{ error?: unknown } | undefined;
					if (typeof payload?.error === 'string' && payload.error.trim()) {
						toast.error(`切换模型失败：${payload.error}`);
					} else {
						agent.notifyConfigChanged();
						refreshAgentChips();
					}
				}
				if (accepted) {
					notifyForEvent(env, { root: s.workspaceRoot, id: s.activeId });
				}
			} catch (error) {
				console.error('agent event notification failed:', error);
			} finally {
				// `finally` is load-bearing: without it a throwing notification leaves
				// `timer` null forever, so every later event only grows `queue` and the
				// stream freezes while memory climbs.
				if (queue.length && timer == null) timer = setTimeout(flush, 16);
			}
		})
		.then((stop) => {
			if (disposed) stop();
			else unlisten = stop;
		});

	// Chips follow the foreground session and its streaming edges. Watched here
	// rather than in an effect so a remount cannot drop the wiring.
	let chipKey = '';
	const syncChips = () => {
		const s = useAgentStore.getState();
		const streaming =
			s.views.get(viewKey(s.workspaceRoot, s.activeId))?.streaming ?? false;
		const key = `${s.workspaceRoot}:${s.activeId}:${streaming}`;
		if (key !== chipKey) {
			chipKey = key;
			refreshAgentChips();
		}
	};
	const unsubscribe = useAgentStore.subscribe(syncChips);
	syncChips();

	// A settings save broadcasts CONFIG_CHANGED_EVENT — re-read so a renamed /
	// repriced / re-windowed model shows immediately.
	window.addEventListener(agent.CONFIG_CHANGED_EVENT, refreshAgentChips);
	// A `git commit` in a terminal cleans the worktree without any event of
	// ours: re-read when the window comes back, which is when the reader looks
	// at the now-stale chip and the 改动 pill.
	window.addEventListener('focus', refreshAgentChips);

	disposeStore = () => {
		if (disposed) return;
		disposed = true;
		streams.clear();
		if (timer !== null) clearTimeout(timer);
		queue.length = 0;
		unlisten?.();
		stopConnection?.();
		unsubscribe();
		window.removeEventListener(agent.CONFIG_CHANGED_EVENT, refreshAgentChips);
		window.removeEventListener('focus', refreshAgentChips);
		++chipsSeq; // pending model reads from a disposed subscription are stale
		disposeStore = null;
	};
	return disposeStore;
}
