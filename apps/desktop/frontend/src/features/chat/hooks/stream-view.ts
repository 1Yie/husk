// Stream view model — the display-only shape every render path folds
// into (`applyEvent` for the live stream, `viewFromHistory` for a
// reopened session). Pure data: no React, no IPC.

import type { AgentState, ApprovalActions, PlanPayload } from '@/types';
import type { SessionChild } from '@/features/chat/hooks/running-children';
import type { CodeModeState } from '@/lib/agent-ipc/code-mode';
import type { SessionCost } from '@/lib/agent-ipc/sessions';

/** One run inside a delegated child's body. A text run is the child's streamed
 *  answer, a thinking run its reasoning — both drawn where they happened; a tool
 *  run points at the child's `children` entry by index, so a tool's data is
 *  stored once. */
export type ChildSegment =
	/** `muted` = a side note (a steer sent to the child, a notice), drawn quieter
	 *  than the child's own answer prose. */
	| { kind: 'text'; text: string; muted?: boolean; attempt?: number }
	| { kind: 'thinking'; text: string; attempt?: number }
	| { kind: 'tool'; index: number };

export function compactionStats(data: Record<string, unknown>) {
	const count = (n: unknown) =>
		typeof n === 'number' && Number.isSafeInteger(n) && n >= 0 ? n : undefined;
	const before = count(data.before_tokens);
	const after = count(data.after_tokens);
	if (before === undefined || after === undefined || before < after) return;
	const capacity = count(data.context_window);
	return {
		before,
		after,
		removed: count(data.removed_messages),
		remaining: capacity ? Math.max(0, capacity - after) : undefined,
	};
}

export type StreamItem =
	/** `hi` = global history index — stamped by `viewFromHistory` for
	 * persisted messages; live items leave it undefined. It makes turn
	 * keys stable when older pages prepend above.
	 *
	 * `steer` marks a mid-turn interjection: drawn as a bubble, but it belongs
	 * to the turn already running, so it never advances a turn ordinal — the
	 * same rule as the store's `counts_as_turn`. */
	| { kind: 'user'; text: string; ts?: number; hi?: number; steer?: boolean }
	| {
			kind: 'assistant';
			attempt?: number;
			text: string;
			streaming: boolean;
			/** First-delta arrival (epoch ms) — distinct from `ts` (commit stamp):
			 *  a tools step's phase end is "when the answer STARTED streaming",
			 *  not when it finished writing. */
			startedAt?: number;
			ts?: number;
			hi?: number;
	  }
	| {
			kind: 'thinking';
			attempt?: number;
			text: string;
			done: boolean;
			/** Epoch ms when this thinking block STARTED — stamped by `applyEvent`
			 *  on the first reasoning delta. Drives the status row's "思考中 Xs"
			 *  clock so a session switch doesn't restart it at 0. */
			startedAt?: number;
			/** Epoch ms when the block CLOSED — stamped by `closeOpenThinking`
			 *  live, or persisted `m.ts` on replay. `ts - startedAt` is the settled
			 *  span, same formula the tools step uses. */
			ts?: number;
			hi?: number;
	  }
	| {
			kind: 'tool';
			attempt?: number;
			name: string;
			args: string;
			content?: string;
			ok?: boolean;
			uiType?: string;
			/** Epoch ms when the call STARTED (`ToolCallStarted`) — the tools
			 *  status row's clock anchor, stable across a session switch. */
			startedAt?: number;
			/** Result timestamp (epoch ms) — persisted on replayed items; the
			 *  tools step derives its end stamp from the latest one. */
			ts?: number;
			/** A delegated child's streamed answer text, before its report lands. */
			live?: string;
			/** A delegated child's body in arrival order: reasoning, text and its own
			 *  tool calls interleaved, so the card reads top-to-bottom like a turn. */
			segments?: ChildSegment[];
			/** Set on calls emitted inside another tool (`batch_execute`
			 * items) — the stream nests them under the parent capsule. */
			parent?: string;
			/** Set on a delegated subagent's card: the id a `SteerChild` names. */
			childId?: number;
			/** Set on a delegated subagent's card: its place in the `delegate` batch
			 *  (0-based, input order). The card's `hi` is the PARENT row's index, so
			 *  every child of one batch shares it — this is the other half of the
			 *  child's identity, and the fallback whenever the persisted log lost the
			 *  `child_id` its report header carries. Also stamped on each
			 *  `batch_execute` item folded out of history, where every item shares its
			 *  capsule's `hi` in exactly the same way. */
			childIndex?: number;
			/** A delegated child's own history was fetched and folded onto this
			 *  card — replaying it again would duplicate its rows. */
			transcriptLoaded?: boolean;
			/** A delegated child parked on a question for the parent agent — the
			 *  question text; cleared when the parent answers. */
			waiting?: string;
			/** Started with `background: true` — it runs on after its turn ended. */
			background?: boolean;
			/** The provider's invocation id — what pairs a queued card with the call
			 *  that starts it. */
			callId?: string;
			imagePaths?: string[];
			/** Announced for this round but not dispatched yet. */
			queued?: boolean;
			/** Live Code Mode stages for this call. Absent on replay. */
			codeMode?: import('@/features/chat/components/tool-chips/code-mode-trace').CodeModeTrace;
			hi?: number;
			approval?: {
				requestId: number;
				diff?: string;
				fuzzy?: boolean;
				reason?: string;
				/** Grant buttons this card offers (associate another directory). */
				actions?: ApprovalActions;
				resolved?: boolean;
				approved?: boolean;
				/** Closed by the kernel's timeout, not by a verdict — the card says
				 *  「审批超时」 instead of reading as a plain refusal. */
				timedOut?: boolean;
			};
	  }
	| {
			kind: 'approval';
			callId?: string;
			childId?: number;
			requestId: number;
			toolName: string;
			diff: string;
			fuzzy: boolean;
			reason?: string;
			actions?: ApprovalActions;
			resolved?: boolean;
			approved?: boolean;
			/** See the tool row's `approval.timedOut` — set by `ApprovalTimedOut`. */
			timedOut?: boolean;
			hi?: number;
	  }
	| {
			kind: 'system';
			text: string;
			/** Emitted between turns — folds into its own block. */
			standalone?: boolean;
			/** Arrival stamp — a system notice after a tools phase ends that
			 *  phase's clock (`phaseEnd` on the step). */
			ts?: number;
			hi?: number;
	  }
	| {
			kind: 'compaction';
			manual: boolean;
			stats?: ReturnType<typeof compactionStats>;
			ts?: number;
			hi?: number;
	  }
	| {
			kind: 'plan';
			/** The `submit_plan` payload — parsed once at ingest. */
			plan: PlanPayload;
			ts?: number;
			hi?: number;
	  };

/** The child's own half of its identity: the `child_id` its report header
 *  names, or — when the log lost it, or the child has not reported — its place
 *  in the batch. Two children of one `delegate` share their parent row's `hi`,
 *  so this is what tells the siblings apart — and the items nested under one
 *  `batch_execute` capsule need that same half for the same reason. */
export function childIdentity(
	childId: number | undefined,
	childIndex: number | undefined
): string {
	return childId != null ? `c${childId}` : `i${childIndex ?? 0}`;
}

/** The id a tool chip's row carries — the key its open state is held by, and
 *  its React key. `hi` (global history index) survives a prepended page and
 *  `idx` is the live-only fallback. A nested item needs its own half too: its
 *  `hi` is the PARENT row's index, so the children of one `delegate` batch — and
 *  the items of one `batch_execute` capsule — all carried one id, so opening one
 *  card opened every sibling and their keys collided. `childIndex` is what
 *  marks such an item, and the letters in that half also keep it clear of the
 *  live path's `tool-<idx>`. */
export function toolRowId(
	item: Extract<StreamItem, { kind: 'tool' }>,
	idx: number
): string {
	if (item.hi == null) return `tool-${idx}`;
	if (
		item.childIndex != null &&
		item.childId != null &&
		item.parent !== 'delegate'
	)
		return `tool-${item.hi}-c${item.childId}-i${item.childIndex}`;
	if (item.childIndex != null) {
		return `tool-${item.hi}-${childIdentity(item.childId, item.childIndex)}`;
	}
	return `tool-${item.hi}`;
}

/** How a file landed in the changes panel (add/update/delete). */
export type ChangeKind = 'add' | 'update' | 'delete';

/** One patch a write tool applied to `path`; `n` is the touch counter. */
export interface ChangePatch {
	tool: string;
	diff: string;
	n: number;
}

/** A file the agent touched this session. */
export interface FileChange {
	path: string;
	kind: ChangeKind;
	patches: ChangePatch[];
	adds: number;
	dels: number;
	fuzzy: boolean;
	/** True while the only diffs came from `ApprovalRequested` previews —
	 * not yet committed (pending or denied). Cleared on ToolCallFinished. */
	pending?: boolean;
	/** Workspace-level rows only: git found no line diff to show — the file is
	 * binary, or too large to render — so `patches` is empty and the panel says
	 * why instead of drawing an empty card. */
	binary?: boolean;
	truncated?: boolean;
}

/** A workspace file the session produced — office documents
 *  (pptx/docx/xlsx), downloaded assets, etc. Office mode's counterpart to
 *  `changes`: those tools write whole files, never emit diffs. Registered
 *  by `recordArtifact` on mutating tool results (the args locator IS the
 *  file path), rebuilt from persisted history the same way. */
export interface Artifact {
	/** Workspace-relative path (office sessions resolve it under the
	 *  office workspace root). */
	path: string;
	/** Basename — the row label. */
	name: string;
	/** Lowercased extension — picks the row icon; gates the ready-toast to
	 *  document types (asset downloads list quietly). */
	ext: string;
	/** Tool that last wrote it (`office_create`, `web_download`, …). */
	tool: string;
	/** Epoch ms of the last write event. */
	updatedAt: number;
}

export interface ToolInspection {
	sent: Record<
		string,
		{ description: string; parameters: unknown; tokens: number }
	>;
	deferred: string[];
	omitted: Record<string, string>;
	external: number;
	external_tokens?: number;
	excluded?: Record<string, string>;
}

/** Prompt composition by category, in estimated tokens. */
export interface ContextBreakdown {
	/** Live estimates only. Historical snapshots have aggregate counts. */
	sources?: Record<string, number>;
	changed_sources?: string[];
	tool_count?: number;
	tool_inspection?: ToolInspection;
	child_tool_inspection?: ToolInspection;
	child_tool_inspections?: Record<string, ToolInspection>;
	message_count?: number;
	system: number;
	tools: number;
	user: number;
	memory: number;
	assistant: number;
	reasoning: number;
	tool_calls: number;
	tool_results: number;
	other: number;
}

/** One background job (`bg_run`) as the host reports it — `husk:bg_jobs`
 *  carries the session's whole list. */
export interface BgJob {
	id: string;
	command: string;
	state:
		| { kind: 'running' }
		| { kind: 'paused' }
		/** `label` is the tool's wording (`exited(0)`, `killed(timeout)`), shown
		 *  as is; `code` is set only for a normal exit. `reason` is what the view
		 *  branches on — never the label's text. */
		| { kind: 'done'; label: string; code: number | null; reason: BgEndReason };
	/** Wall-clock start, epoch ms. */
	started_at_ms: number;
	/** Run time at the snapshot, paused time excluded — a running job's clock
	 *  ticks on from here. */
	elapsed_ms: number;
	notify: boolean;
	/** The context that started the job installed its own completion sink.
	 *  `false` in a host that installs one per session means a delegated
	 *  child's job — it reports to this list and nobody else. */
	has_own_sink: boolean;
	/** Read back from the session's saved record: the run is over and its
	 *  process is gone, so the row can be looked at but not acted on. */
	restored?: boolean;
	/** A restored row's saved log tail — its log file went with the process. */
	log_tail?: string;
}

/** Why a job ended, as the host's monitor decided it. */
export type BgEndReason =
	'exited' | 'signaled' | 'killed' | 'timeout' | 'log_cap' | 'error';

export interface SessionView {
	attempt?: number;
	/** Reject a late runtime snapshot when a newer interaction arrived during the read. */
	interactionRevision?: number;
	codeMode?: CodeModeState;
	/** An unresolved `QuestionAsked` — the composer renders it in the same
	 * slot as an approval strip. Cleared when answered (locally), when the
	 * turn ends, or when a new prompt lands. */
	pendingQuestion?: {
		requestId: number;
		question: string;
		options: import('@/types').AskOption[];
	};
	items: StreamItem[];
	/** Index into the full persisted history where `items[0]` starts —
	 * `> 0` means older pages exist and can be fetched via `history_page`.
	 * Undefined for live-only views. */
	historyStart?: number;
	/** Full persisted message count — the rail uses it to size the
	 * overview track against the whole session, not just loaded pages. */
	historyTotal?: number;
	/** Full turn count (non-hidden user messages) — drives the rail's
	 * unloaded placeholder marks. */
	turnTotal?: number;
	/** Ordinal (among non-hidden user turns) of the first turn inside the
	 * loaded slice — the exact position of the loaded/unloaded boundary on
	 * the rail. The unloaded dots are ordinals `0 .. turnOffset-1`, and a
	 * dot click seeks straight to its own ordinal. */
	turnOffset?: number;
	/** Minted by the event pump for a session that had no view yet: its rows are
	 *  only the events that streamed in, not the session. `loadView` replaces a
	 *  provisional buffer with the history fold; a real one is never replaced. */
	provisional?: boolean;
	/** Real model runs (assistant rounds) in the whole session — not user
	 *  prompts. Absent on old snapshots; the header falls back to loaded
	 *  assistant rows. */
	runTotal?: number;
	/** Real tool/task steps in the whole session. */
	taskTotal?: number;
	state: AgentState | null;
	streaming: boolean;
	/** A `UserPrompt` opened a turn no settled `StateChanged` has closed —
	 *  what `standalone` tags off (state alone can't tell: a manual
	 *  `/compact` is Compacting between turns). */
	turnOpen: boolean;
	/** Epoch ms when the CURRENT turn began — stamped on `UserPrompt` /
	 *  `TurnRetry`. The "this turn has been running Xs" statistic reads
	 *  `Date.now() - turnStartedAt`; being a view field, it survives a session
	 *  switch (the old per-mount wall clock reset to 0). Undefined once the
	 *  turn settles. */
	turnStartedAt?: number;
	compactionStartedAt?: number;
	/** Occupancy of the summarized context, independent of the last request. */
	compactedPrompt?: number;
	orchModel?: string;
	usageProvider?: string;
	/** Independent of the latest usage and the currently selected model. */
	sessionCost?: SessionCost;
	usage: {
		provider?: string;
		model?: string;
		prompt: number;
		completion: number;
		contextWindow: number;
		/** Prompt tokens served from the provider cache (cache hits) —
		 * `prompt - cachedTokens - cacheWriteTokens` is the uncached share billed
		 * at full input rate. */
		cachedTokens: number;
		/** Prompt tokens written to the provider cache this round (Anthropic);
		 * 0 when the wire does not report writes. */
		cacheWriteTokens: number;
	};
	/** Estimated composition of the last request's prompt (backend
	 * heuristic, `husk:context_breakdown`). Proportions only — the card
	 * scales them to `usage.prompt`. Absent until the first live round. */
	contextBreakdown?: ContextBreakdown;
	/** Assistant output rate (tok/s) — a live estimate while deltas flow
	 * (chars/4 over active stream time), finalized from the real
	 * `completion_tokens` when the `Usage` event lands. Resets each turn. */
	toksPerSec: number;
	/** Internal accumulators for `toksPerSec`. `activeMs` sums only the
	 * gaps between consecutive deltas (capped per gap), so tool-execution
	 * pauses don't drag the decode-rate reading down. */
	rate: { chars: number; activeMs: number; lastAt: number | null };
	/** Files the agent wrote this session — feeds the changes panel.
	 *  Accumulated live by `applyEvent`, rebuilt by `viewFromHistory`. */
	changes: FileChange[];
	/** Files the session PRODUCED whole — office docs + downloads. Feeds
	 *  the office artifacts dock; a new document registration also fires
	 *  the ready-toast. */
	artifacts: Artifact[];
	/** Parked follow-up prompts — the kernel's queue (`SetQueued` writes,
	 *  `QueuedPrompts` events echo it back, `open` seeds it from
	 *  `SessionMeta`). Lives on the view so a session switch preserves it. */
	queuedPrompts: string[];
	queueRevision?: number;
	historyConflict?: boolean;
	conflictId?: string;
	instance?: number;
	historyRevision?: string;
	interruptedRequests?: import('@/lib/agent-ipc/sessions').InterruptedRequest[];
	editorActive?: boolean;
	interrupted?: { id: number; text: string } | null;
	/** Steers the composer has sent that the host has not echoed back yet —
	 *  the「等待插入」rows above the input. The host says nothing when it takes
	 *  a steer, so an entry retires only when the engine reports it injected
	 *  (`UserSteer`) or the host ran the late text as a prompt (`UserPrompt`).
	 *  Client-owned: nothing seeds it from the persisted session. */
	pendingSteers: string[];
	/** The session's background jobs — replaced whole by every `husk:bg_jobs`
	 *  snapshot, seeded by `bg_list` when a view is rebuilt. `bgJobsAt` is
	 *  when the list arrived, the base the running clocks tick from. */
	bgJobs: BgJob[];
	bgJobsAt: number;
	/** The session's delegated children as folded out of the whole-log
	 *  `tool_rows_feed` when it was opened — a snapshot taken beside the page,
	 *  not a live list. `sessionChildren` merges it with the mounted page's
	 *  cards into the 子代理 sidebar's list; every entry carries the `delegate`
	 *  row's global `hi` so the merge can tell which card the page already has.
	 *  Absent when the feed read failed. */
	feedChildren?: SessionChild[];
}

export const emptyView = (): SessionView => ({
	items: [],
	changes: [],
	artifacts: [],
	queuedPrompts: [],
	pendingSteers: [],
	bgJobs: [],
	bgJobsAt: 0,
	state: null,
	streaming: false,
	turnOpen: false,
	usage: {
		prompt: 0,
		completion: 0,
		contextWindow: 0,
		cachedTokens: 0,
		cacheWriteTokens: 0,
	},
	toksPerSec: 0,
	rate: { chars: 0, activeMs: 0, lastAt: null },
});

/** Whether the kernel is parked on a tool approval. It pauses in exactly this
 *  state and nowhere else, so it is the authoritative answer to "is anything
 *  waiting for a verdict right now" — a card's own `resolved` flag is not,
 *  because it depends on a `ToolCallFinished` that a cancelled or superseded
 *  call may never emit. */
export function isAwaitingApproval(state: AgentState | null): boolean {
	return (
		typeof state === 'object' &&
		state !== null &&
		'AwaitingToolConfirmation' in state
	);
}

/** The parent's state only describes its own engine. A child request remains
 * actionable until that child finishes, times out or receives a verdict. */
export function pendingApprovalOf(
	view: SessionView,
	answered?: ReadonlySet<number>
): {
	childId?: number;
	requestId: number;
	toolName: string;
	args?: string;
	diff: string;
	reason?: string;
	/** Grant buttons this card offers, if the host asked a question that can
	 *  be answered by one (associating a directory). */
	actions?: { id: string; label: string; description?: string }[];
} | null {
	const parentWaiting = view.state === null || isAwaitingApproval(view.state);
	for (let i = view.items.length - 1; i >= 0; i--) {
		const it = view.items[i];
		if (it.kind !== 'tool' && it.kind !== 'approval') continue;
		if (it.childId == null && !parentWaiting) continue;
		if (
			it.kind === 'tool' &&
			it.approval &&
			!it.approval.resolved &&
			!answered?.has(it.approval.requestId)
		) {
			return {
				childId: it.childId,
				requestId: it.approval.requestId,
				toolName: it.name,
				args: it.args,
				diff: it.approval.diff || '',
				reason: it.approval.reason,
				actions: it.approval.actions,
			};
		}
		if (
			it.kind === 'approval' &&
			!it.resolved &&
			!answered?.has(it.requestId)
		) {
			return {
				childId: it.childId,
				requestId: it.requestId,
				toolName: it.toolName,
				diff: it.diff,
				reason: it.reason,
				actions: it.actions,
			};
		}
	}
	return null;
}
