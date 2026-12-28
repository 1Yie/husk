import { copyAnswer } from '../openui/protocol';
import {
	memo,
	createContext,
	useContext,
	useEffect,
	useLayoutEffect,
	useRef,
	useState,
	useCallback,
	useMemo,
	startTransition,
	type ReactNode,
	type PointerEvent as ReactPointerEvent,
} from 'react';
import {
	createStepMeasurements,
	stepBoxHeight as boxHeight,
} from './step-measurements';
import { isLayoutResizing, onLayoutResizeEnd } from '@/lib/layout-resize';
export { scrollAnchorDelta } from './step-measurements';
import { MemoStreamdown } from '@/features/chat/components/chat-stream/markdown-stream';
import type { WorkspaceFileTarget } from '@/features/workspace-files/lib/file-reference';

interface WorkspaceLinkProps {
	workspaceRoot?: string;
	onOpenWorkspaceFile?: (target: WorkspaceFileTarget) => void;
}
import {
	toolRowId,
	type SessionView,
	type StreamItem,
} from '@/features/chat/hooks/stream-view';
import {
	AssistantStatus,
	formatElapsed,
} from '@/features/chat/components/assistant-status/index';
import { ChatSkeleton } from '@/features/chat/components/chat-skeleton/index';
import { useScrollNavigation } from './use-scroll-navigation';
import { createScrollWindow } from './scroll-window';
import { createScrollCompensation } from './scroll-compensation';
import { HistoryAnchor } from './history-anchor';
import { createHistoryState, StepHistory } from './history-state';
import { estimateAnswerHeight } from './markdown-layout';
import {
	ToolChips,
	type ToolChipRow,
} from '@/features/chat/components/tool-chips/index';
import { summarizeActivity } from '../tool-chips/tool-activity';
import { codeModeTerminal } from '@/features/chat/components/tool-chips/code-mode-trace';
import {
	Check,
	ChevronUp,
	LoaderCircle,
	CircleCheck,
	CircleX,
	Copy,
	ArrowDown,
	FileDiff,
	Package,
	PanelRightClose,
	PanelRightOpen,
	TextQuote,
	FileArrowRight,
	RotateCcw,
	GitReturn,
} from '@keyline-icons/react';
import { SentMessage, cleanCopyText, parseSentMessage } from './sent-message';
import { TooltipSimple } from '@/components/ui/tooltip';
import {
	ChatTurnRail,
	type RailMark,
} from '@/features/chat/components/chat-stream/chat-turn-rail';
import { opensTurn, railHistoryBoundary } from './rail-history';
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuSeparator,
	ContextMenuTrigger,
} from '@/components/ui/context-menu';
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { toast } from '@/lib/toast';
import { requestQuote, selectionWithin } from '@/lib/selection-bus';
import { cn } from '@/lib/utils';
import {
	INK_OVERLAY_ERROR,
	INK_OVERLAY_SECONDARY,
	INK_OVERLAY_SUCCESS,
	SURFACE_FROSTED,
	SURFACE_FROSTED_HOVER,
} from '@/lib/theme';
import { Orb } from '@/features/chat/components/agent-orb';
import {
	PillIsland,
	type IslandPill,
} from '@/features/chat/components/pill-island';
import type { JobsSummary } from '@/lib/bg-jobs';
import { summarizeChildren } from '@/lib/subagents';
import type { SessionChild } from '@/features/chat/hooks/running-children';
import { loadStamp } from '@/lib/load-probe';
import { retryTurn, undoLastTurn } from '@/lib/agent-ipc/commands';
import { EmptyHeading } from '../empty-heading';
import { PlanCard } from '@/features/chat/components/chat-stream/plan-card';
import { ThinkingBlock } from '@/features/chat/components/chat-stream/turn-blocks';
import type { PlanPayload } from '@/types';

const EMPTY_PROMPTS_WITH_WORKSPACE: readonly [string, string][] = [
	['今天在 ', ' 做点什么？'],
	['', ' 已就绪，从哪里开始？'],
	['在 ', ' 里有什么新想法？'],
	['准备处理 ', ' 的哪部分？'],
	['聊聊 ', '，需要我做些什么？'],
	['一起推进 ', '？'],
];

const EMPTY_PROMPTS_BARE = [
	'今天想做点什么？',
	'从哪里开始？',
	'有什么需要我帮忙的？',
	'准备好了，随时开始',
	'聊聊你的想法吧',
] as const;

/** Empty state for a fresh session — Husk's geometric block mark above one
 *  calm, randomized workspace-scoped prompt line. */
function EmptyGreeting({
	workspaceName,
	sessionKey,
}: {
	workspaceName?: string;
	sessionKey?: string;
}) {
	const index = useMemo(
		() => Math.floor(Math.random() * 1000),
		// eslint-disable-next-line react-hooks/exhaustive-deps
		[sessionKey, workspaceName]
	);
	const wsPrompt =
		EMPTY_PROMPTS_WITH_WORKSPACE[index % EMPTY_PROMPTS_WITH_WORKSPACE.length];
	const barePrompt = EMPTY_PROMPTS_BARE[index % EMPTY_PROMPTS_BARE.length];
	return (
		<div className="my-auto flex flex-col items-center gap-3 pb-16 select-none">
			<EmptyHeading sessionKey={sessionKey}>
				{workspaceName ? (
					<>
						{wsPrompt[0]}
						<span className="font-medium text-neutral-900">
							{workspaceName}
						</span>
						{wsPrompt[1]}
					</>
				) : (
					barePrompt
				)}
			</EmptyHeading>
		</div>
	);
}

function getUserPreview(userText?: string): string {
	if (!userText) return '用户提问';
	return parseSentMessage(userText)
		.body.replace(/[`]/g, '')
		.replace(/\s+/g, ' ')
		.trim();
}

function getAssistantPreview(steps: AssistantStep[]): string {
	for (const step of steps) {
		if (step.type === 'text' && step.text.trim()) {
			// Slice before collapsing — the whitespace regex is O(text) and a
			// thinking trace can run to hundreds of KB; 2k chars still collapse
			// well past the 160-char clip.
			return step.text.slice(0, 2048).trim().replace(/\s+/g, ' ');
		}
	}
	for (const step of steps) {
		if (step.type === 'thinking' && step.text.trim()) {
			return `思考: ${step.text.slice(0, 2048).trim().replace(/\s+/g, ' ')}`;
		}
	}
	for (const step of steps) {
		if (step.type === 'tools' && step.rows.length > 0) {
			return `工具: ${step.rows.map((r) => r.label).join(', ')}`;
		}
	}
	for (const step of steps) {
		if (step.type === 'compaction') return '上下文已压缩';
	}
	for (const step of steps) {
		if (step.type === 'plan') {
			return step.plan.summary.trim() || '计划已提交';
		}
	}
	for (const step of steps) {
		if (step.type === 'system' && step.text.trim()) {
			return step.text.trim();
		}
	}
	return '助手已回复';
}

interface Props extends WorkspaceLinkProps {
	view: SessionView;
	/** Extra bottom room so the last message can scroll above the floating
	 * composer — measured from the real composer height upstream. */
	bottomPad?: number;
	/** Real composer height measured in ChatPage, used to position the
	 * floating scroll-to-bottom button exactly above the composer card. */
	composerH?: number;
	/** True while a session/workspace switch is fetching + rebuilding the
	 * view — renders the skeleton instead of the (stale or empty) stream. */
	loading?: boolean;
	/** Identity of the session on screen (`root:id`) — resets the
	 * incremental render window so a long session mounts its tail first. */
	sessionKey?: string;
	/** Older-history pages exist above the loaded slice. */
	hasMore?: boolean;
	/** Right dock (改动 + 产物) — its toggle shares this centered floating row
	 *  with 回到底部, so both sit on the same axis above the composer. */
	dockOpen?: boolean;
	/** Files in the dock's active view. */
	dockCount?: number;
	/** Which view the dock is showing — the pill names it, so the sidebar's
	 *  state is readable without looking right. */
	dockTab?: 'changes' | 'artifacts' | null;
	/** Line totals of the 改动 view — the pill shows the diff's own numbers. */
	dockAdds?: number;
	dockDels?: number;
	onToggleDock?: () => void;
	/** The session's background jobs in one line — its own pill beside the
	 *  dock's, since jobs are not files. `null` = no jobs, no pill. */
	jobs?: JobsSummary | null;
	/** The dock is open on the 后台 view. */
	jobsOpen?: boolean;
	onToggleJobs?: () => void;
	/** The session's delegated subagents, finished ones included — their own
	 *  capsule beside the jobs pill, which opens the dock's 子代理 view. `[]` =
	 *  no pill. */
	subagents?: SessionChild[];
	/** The dock is open on the 子代理 view. */
	subagentsOpen?: boolean;
	onToggleSubagents?: () => void;
	/** The composer's `/@/$` panel is up — the floating pills stand down so the
	 *  panel does not collide with them. */
	suppressPills?: boolean;
	/** Resolve true when an older page was prepended. */
	onLoadOlder?: () => Promise<boolean>;
}

type ActivityPhase =
	| {
			type: 'thinking';
			text: string;
			done: boolean;
			startedAt?: number;
			/** Persisted block span (ms) — the settled row's `· 20s` on replay. */
			elapsedMs?: number;
	  }
	| {
			type: 'tools';
			rows: ToolChipRow[];
			startedAt?: number;
			/** Latest tool-result stamp (epoch ms) — the fallback phase end when
			 *  nothing followed the step (turn ended right on the tools). */
			endedAt?: number;
			/** First NON-tool item's arrival after this step — the true phase end.
			 *  The tools phase includes the model-wait between/after calls, so
			 *  `phaseEnd ?? endedAt` is the settled span; endedAt alone measures
			 *  only up to the last dispatch's finish. */
			phaseEnd?: number;
	  };

type AssistantStep =
	| Extract<ActivityPhase, { type: 'thinking' }>
	| (Extract<ActivityPhase, { type: 'tools' }> & { phases?: ActivityPhase[] })
	| { type: 'text'; text: string; streaming: boolean; hi?: number }
	| {
			type: 'compaction';
			manual: boolean;
			stats?: Extract<StreamItem, { kind: 'compaction' }>['stats'];
	  }
	| { type: 'system'; text: string }
	| { type: 'plan'; plan: PlanPayload };

// Like the CRM client, infer the request phase from parent output. The
// provider doesn't report GPU timing. A child delta isn't a parent token.
function replyStage(view: SessionView, step?: AssistantStep) {
	const { state } = view;
	if (view.pendingQuestion)
		return { label: '等待回答', variant: 'S3' } as const;
	if (state === 'ScanningWorkspace')
		return { label: '正在扫描工作区', variant: 'S2' } as const;
	if (state === 'Compacting')
		return { label: '正在压缩上下文', variant: 'S2' } as const;
	if (state && typeof state === 'object') {
		if ('Branching' in state)
			return { label: '正在并行推理', variant: 'S1' } as const;
		if (
			'AwaitingToolConfirmation' in state ||
			'AwaitingConsent' in state ||
			'AwaitingPluginConsent' in state
		)
			return { label: '等待确认', variant: 'S3' } as const;
		if ('ExecutingTool' in state && step?.type !== 'tools')
			return { label: '正在执行工具', variant: 'C1' } as const;
	}
	if (step?.type === 'tools') {
		if (step.rows.some((row) => row.approval && !row.approval.resolved))
			return { label: '等待确认', variant: 'S3' } as const;
		if (step.rows.some((row) => row.status === 'running'))
			return { label: '正在执行工具', variant: 'C1' } as const;
		if (step.rows.some((row) => row.status === 'queued'))
			return { label: '工具排队中', variant: 'C1' } as const;
	}
	const tail = step?.type === 'tools' ? step.phases?.at(-1) : step;
	if (
		(tail?.type === 'thinking' && !tail.done) ||
		(tail?.type === 'text' && tail.streaming) ||
		(state === 'StreamingToken' && step?.type !== 'tools')
	)
		return { label: '正在回复', variant: 'B3' } as const;
	return { label: '正在处理', variant: 'S2' } as const;
}

/** Mounted-step window: only steps intersecting (plus overscan) this scroll
 *  root get their real TurnStep. Placeholders carry the rail target ids. */
interface VirtualStepApi {
	historyState: ReturnType<typeof createHistoryState>;
	resumeAnchoring: () => void;
	width: () => number;
	restoreTurn: (el: HTMLElement, previous: number) => void;
	observe: (el: Element, onChange: (visible: boolean) => void) => () => void;
	/** Track height changes above the reader, including within a long step. */
	measure: (
		el: HTMLElement,
		height: number,
		onHeight: (height: number) => void
	) => () => void;
	/** Restore a history prepend/reveal and consume its measurement batch. */
	settle: (delta: number) => void;
	/** Synchronous "is this inside the window the reader will see?" — read in
	 *  a step's first layout pass so the steps on screen mount BEFORE the
	 *  first paint. The observer's first report only arrives after a frame,
	 *  which painted every visible text block as a blank placeholder (the
	 *  white flash when the skeleton lifted). */
	isNear: (el: Element) => boolean;
}

const VirtualStepContext = createContext<VirtualStepApi | null>(null);

interface Turn {
	id: string;
	/** Global history index of the turn's first item — lets a placeholder
	 * click-seek target the right turn after its page loads. */
	hi?: number;
	userText?: string;
	/** The bubble is a mid-turn steer: drawn like a prompt, but not a turn of
	 * its own — it never advances a global turn ordinal. */
	steer?: boolean;
	/** Epoch ms of the user message — footer timestamp on the bubble. */
	ts?: number;
	/** Epoch ms of the last assistant item — the turn-end stamp under the
	 * assistant block. Falls back to `ts` when a turn produced no text. */
	assistantTs?: number;
	steps: AssistantStep[];
}

/** `—— HH:mm ——` / `—— MM-DD HH:mm ——` / `—— YYYY-MM-DD HH:mm ——` —
 * progressively more context the older the turn is. */
function formatTurnTime(ts: number): string {
	const d = new Date(ts);
	const now = new Date();
	const pad = (n: number) => String(n).padStart(2, '0');
	const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
	const sameDay =
		d.getFullYear() === now.getFullYear() &&
		d.getMonth() === now.getMonth() &&
		d.getDate() === now.getDate();
	if (sameDay) return hm;
	const md = `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
	if (d.getFullYear() === now.getFullYear()) return `${md} ${hm}`;
	return `${d.getFullYear()}-${md} ${hm}`;
}

/** Full timestamp for the divider tooltip — date, time with seconds,
 * GMT offset and IANA zone: `2025-09-20 17:37:42 GMT+8 (Asia/Shanghai)`. */
function formatFullTime(ts: number): string {
	const d = new Date(ts);
	const pad = (n: number) => String(n).padStart(2, '0');
	const date = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
	const time = `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
	const offsetMin = -d.getTimezoneOffset();
	const sign = offsetMin >= 0 ? '+' : '-';
	const hours = Math.abs(offsetMin) / 60;
	const gmt = `GMT${sign}${Number.isInteger(hours) ? hours : hours.toFixed(1)}`;
	const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
	return `${date} ${time} ${gmt} (${zone})`;
}

/** Tiny ghost icon-button for the per-message footers. */
function FooterBtn({
	label,
	onClick,
	children,
}: {
	label: string;
	onClick: () => void;
	children: ReactNode;
}) {
	return (
		<TooltipSimple content={label} side="bottom">
			<button
				type="button"
				aria-label={label}
				onClick={onClick}
				className="flex h-5 w-5 cursor-pointer items-center justify-center
					rounded-md text-neutral-500 transition-colors hover:bg-neutral-100
					hover:text-neutral-700"
			>
				{children}
			</button>
		</TooltipSimple>
	);
}

/** Per-side message footer — tiny actions, timestamp trailing last. */
function TurnFooter({
	ts,
	copyText,
	onRetry,
	onUndo,
	align,
	durationMs,
}: {
	ts: number;
	copyText?: string;
	onRetry?: () => void;
	onUndo?: () => void;
	align: 'start' | 'end';
	/** Turn wall time (end stamp − user stamp) — rendered as `耗时 Xs`. */
	durationMs?: number;
}) {
	const [copied, setCopied] = useState(false);
	const [retryOpen, setRetryOpen] = useState(false);
	const [undoOpen, setUndoOpen] = useState(false);
	const copy = async () => {
		if (!copyText) return;
		try {
			await navigator.clipboard.writeText(copyText);
			setCopied(true);
			setTimeout(() => setCopied(false), 1200);
		} catch {
			toast.error('复制失败');
		}
	};
	return (
		<div
			className={cn(
				'flex items-center gap-1.5 text-[11px] text-neutral-500 select-none',
				align === 'end' ? 'justify-end' : 'justify-start'
			)}
		>
			{copyText != null && copyText.trim() !== '' && (
				<FooterBtn label="复制" onClick={() => void copy()}>
					{copied ? (
						<Check className="h-3.5 w-3.5" />
					) : (
						<Copy className="h-3.5 w-3.5" />
					)}
				</FooterBtn>
			)}
			{onRetry && (
				<>
					<FooterBtn label="重试" onClick={() => setRetryOpen(true)}>
						<RotateCcw className="h-3.5 w-3.5" />
					</FooterBtn>
					<Dialog open={retryOpen} onOpenChange={setRetryOpen}>
						<DialogContent className="max-w-sm">
							<DialogHeader>
								<DialogTitle className="text-base">重试回复</DialogTitle>
								<DialogDescription>
									将移除当前回复，并从你的消息重新生成。该操作不可撤销。
								</DialogDescription>
							</DialogHeader>
							<DialogFooter className="gap-2">
								<Button
									variant="outline"
									size="sm"
									onClick={() => setRetryOpen(false)}
								>
									取消
								</Button>
								<Button
									size="sm"
									onClick={() => {
										setRetryOpen(false);
										onRetry();
									}}
								>
									重试
								</Button>
							</DialogFooter>
						</DialogContent>
					</Dialog>
				</>
			)}
			{onUndo && (
				<>
					<FooterBtn label="撤销" onClick={() => setUndoOpen(true)}>
						<GitReturn className="h-3.5 w-3.5" />
					</FooterBtn>
					<Dialog open={undoOpen} onOpenChange={setUndoOpen}>
						<DialogContent className="max-w-sm">
							<DialogHeader>
								<DialogTitle className="text-base">撤销本轮修改</DialogTitle>
								<DialogDescription>
									回滚上一轮 agent 写入的全部文件。已被外部修改过的文件会跳过。
								</DialogDescription>
							</DialogHeader>
							<DialogFooter className="gap-2">
								<Button
									variant="outline"
									size="sm"
									onClick={() => setUndoOpen(false)}
								>
									取消
								</Button>
								<Button
									size="sm"
									onClick={() => {
										setUndoOpen(false);
										onUndo();
									}}
								>
									撤销
								</Button>
							</DialogFooter>
						</DialogContent>
					</Dialog>
				</>
			)}
			<span
				className="cursor-default px-0.5 tabular-nums"
				data-tooltip={formatFullTime(ts)}
			>
				{formatTurnTime(ts)}
			</span>
			{durationMs != null && durationMs >= 1000 && (
				<span className="cursor-default text-neutral-400 tabular-nums">
					耗时 {formatElapsed(durationMs)}
				</span>
			)}
		</div>
	);
}

/** The copyable text of a turn's assistant side — text steps joined,
 * thinking/tool rows excluded (copy = the answer, not the trace). */
function assistantCopyText(turn: Turn): string {
	return turn.steps
		.flatMap((s) => (s.type === 'text' ? [copyAnswer(s.text)] : []))
		.join('\n\n')
		.trim();
}

/** A parsed turn plus the exact item slice it was folded from — the
 * span lets the next render reuse the turn untouched when every item
 * reference still matches (stream events only ever rewrite the tail). */
interface TurnSpan {
	turn: Turn;
	span: StreamItem[];
}

/** Group after linking nested calls. A single step keeps one disclosure,
 * scroll anchor and rail mark as the model alternates thinking and tools. */
function groupActivity(steps: AssistantStep[]): AssistantStep[] {
	const grouped: AssistantStep[] = [];
	let phases: ActivityPhase[] = [];
	const flush = () => {
		if (!phases.length) return;
		const rows = phases.flatMap((phase) =>
			phase.type === 'tools' ? phase.rows : []
		);
		if (!rows.length || phases.length === 1) {
			grouped.push(...phases);
		} else {
			const last = phases[phases.length - 1];
			const startedAt = phases.find(
				(phase) => phase.startedAt != null
			)?.startedAt;
			const endedAt =
				last.type === 'tools'
					? (last.phaseEnd ?? last.endedAt)
					: last.startedAt != null && last.elapsedMs != null
						? last.startedAt + last.elapsedMs
						: undefined;
			grouped.push({ type: 'tools', rows, phases, startedAt, endedAt });
		}
		phases = [];
	};
	for (const step of steps) {
		if (
			step.type === 'thinking' ||
			(step.type === 'tools' &&
				!step.rows.every((row) => row.label === 'code_mode'))
		) {
			phases.push(step);
		} else {
			flush();
			grouped.push(step);
		}
	}
	flush();
	return grouped;
}

/** Fold items[start..] into turn spans, appended to `out`. Identical
 * output to the old single-pass `parseTurns`, just callable on a tail
 * slice so untouched leading turns can be reused by reference. */
function foldTurnSpans(
	items: StreamItem[],
	start: number,
	end: number,
	out: TurnSpan[]
) {
	let currentTurn: Turn | null = null;
	let turnStart = start;

	// The current turn's child cards by id — a nested item finds its card by id
	// whichever step it landed in, so a mid-turn tools step can't strand it.
	let childRows = new Map<number, ToolChipRow>();

	const flush = (end: number) => {
		if (currentTurn) {
			currentTurn.steps = groupActivity(currentTurn.steps);
			out.push({ turn: currentTurn, span: items.slice(turnStart, end) });
			currentTurn = null;
			childRows = new Map();
		}
	};

	// Stable id: `hi` (global history index) survives prepended pages;
	// `ts` (message timestamp) does too; index is the live-only fallback.
	const turnId = (item: StreamItem, idx: number) =>
		item.hi == null
			? item.kind === 'user' && item.ts != null
				? `ts${item.ts}`
				: `i${idx}`
			: `t${item.hi}`;

	const ensureTurn = (item: StreamItem, idx: number) => {
		if (!currentTurn) {
			currentTurn = { id: turnId(item, idx), hi: item.hi, steps: [] };
			turnStart = idx;
		}
		return currentTurn;
	};

	for (let idx = start; idx < end; idx++) {
		const item = items[idx];

		if (item.kind === 'user') {
			flush(idx);
			currentTurn = {
				id: turnId(item, idx),
				hi: item.hi,
				userText: item.text,
				steer: item.steer,
				ts: item.ts,
				steps: [],
			};
			turnStart = idx;
			continue;
		}

		if (item.kind === 'compaction') {
			const step = {
				type: 'compaction' as const,
				manual: item.manual,
				stats: item.stats,
			};
			if (!currentTurn) {
				flush(idx);
				out.push({
					turn: {
						id: turnId(item, idx),
						hi: item.hi,
						steps: [step],
					},
					span: items.slice(idx, idx + 1),
				});
				continue;
			}
			const t = ensureTurn(item, idx);
			t.steps.push(step);
			continue;
		}

		// A between-turns notice is its own block below the previous turn.
		if (item.kind === 'system' && item.standalone) {
			flush(idx);
			out.push({
				turn: {
					id: turnId(item, idx),
					hi: item.hi,
					steps: [{ type: 'system', text: item.text }],
				},
				span: items.slice(idx, idx + 1),
			});
			continue;
		}

		const t = ensureTurn(item, idx);
		const lastStep = t.steps[t.steps.length - 1];

		// A non-tool item landing after a tools step marks the phase's END —
		// the span covers the whole phase (call → model-wait → next call), not
		// just the last dispatch. FIRST follower wins: the assistant commit `ts`
		// arriving later must not stretch it into the answer's write time.
		if (
			item.kind !== 'tool' &&
			item.kind !== 'approval' &&
			lastStep?.type === 'tools' &&
			lastStep.phaseEnd == null
		) {
			const stamp =
				('startedAt' in item ? item.startedAt : undefined) ??
				('ts' in item ? item.ts : undefined);
			if (stamp != null) lastStep.phaseEnd = stamp;
		}

		if (item.kind === 'thinking') {
			t.steps.push({
				type: 'thinking',
				text: item.text,
				done: item.done,
				startedAt: item.startedAt,
				// Settled span — `ts` is stamped when the block closes (live:
				// `closeOpenThinking`; replay: persisted `m.ts`), so the figure
				// survives a session switch that reuses the cached view.
				elapsedMs:
					item.done && item.ts != null && item.startedAt != null
						? item.ts - item.startedAt
						: undefined,
			});
			continue;
		}

		if (item.kind === 'assistant') {
			if (item.ts != null) t.assistantTs = item.ts;
			if (lastStep?.type === 'text') {
				lastStep.text = item.text;
				lastStep.streaming = item.streaming;
				lastStep.hi = item.hi;
			} else {
				t.steps.push({
					type: 'text',
					hi: item.hi,
					text: item.text,
					streaming: item.streaming,
				});
			}
			continue;
		}

		if (item.kind === 'system') {
			t.steps.push({
				type: 'system',
				text: item.text,
			});
			continue;
		}

		if (item.kind === 'plan') {
			// The submitted plan is turn content — the card that ends it.
			t.steps.push({ type: 'plan', plan: item.plan });
			continue;
		}

		if (item.kind === 'tool' || item.kind === 'approval') {
			// Batch children and a subagent's own calls — attach to their parent row
			// instead of counting as a top-level call.
			if (item.kind === 'tool' && item.parent) {
				{
					// A delegated child's id names its card exactly; the label is only
					// the fallback (two children can share one).
					const byId =
						item.parent !== 'delegate' && item.childId != null
							? childRows.get(item.childId)
							: undefined;
					const findParent = (rows: ToolChipRow[]): ToolChipRow | null => {
						for (let j = rows.length - 1; j >= 0; j--) {
							if (
								rows[j].callId === item.parent ||
								(rows[j].label === 'code_mode'
									? rows[j].codeMode?.operations?.some(
											(op) => op.tool_call_id === item.callId
										)
									: rows[j].label === item.parent)
							) {
								return rows[j];
							}
							const nested = rows[j].children
								? findParent(rows[j].children!)
								: null;
							if (nested) return nested;
						}
						return null;
					};
					// Parent may be a top-level row (batch) or a nested agent card (a
					// subagent's own tool calls) — search the WHOLE turn, newest first,
					// not just its last step: a child's card can sit steps earlier.
					const scanTurn = (): ToolChipRow | null => {
						for (let s = t.steps.length - 1; s >= 0; s--) {
							const step = t.steps[s];
							if (step.type !== 'tools') continue;
							const hit = findParent(step.rows);
							if (hit) return hit;
						}
						return null;
					};
					// Within a child, an explicit invocation id takes priority over
					// the agent card. Never search another child's calls by name.
					const parentRow = byId
						? (findParent(byId.children ?? []) ?? byId)
						: scanTurn();
					if (parentRow) {
						const child: ToolChipRow = {
							id: toolRowId(item, idx),
							callId: item.callId,
							imagePaths: item.imagePaths,
							// A subagent is a second agent, not a tool call: give it its
							// own card so it does not read as one more line in the list.
							kind: item.parent === 'delegate' ? 'agent' : undefined,
							// A delegated child's own card: carry its id and its ordered body so
							// a running card can show text and tool runs interleaved.
							childId: item.parent === 'delegate' ? item.childId : undefined,
							segments: item.parent === 'delegate' ? item.segments : undefined,
							label: item.name,
							codeMode: item.codeMode,
							startedAt: item.startedAt,
							chip:
								item.parent === 'delegate'
									? (item.args ?? '')
									: item.args && item.args !== item.name
										? item.args
										: '',
							status:
								item.codeMode && !codeModeTerminal(item.codeMode.stage)
									? item.queued
										? 'queued'
										: 'running'
									: item.uiType === 'rejected'
										? 'rejected'
										: item.content === undefined
											? item.queued
												? 'queued'
												: 'running'
											: item.ok === false
												? 'aborted'
												: 'done',
							// Finished → the report; still running → whatever answer text
							// it streamed (its reasoning rides its own segments).
							detail: item.content
								? [item.content]
								: item.live
									? [item.live]
									: undefined,
							waiting: item.waiting,
							uiType: item.uiType,
							approval: item.approval
								? {
										requestId: item.approval.requestId,
										diff: item.approval.diff ?? '',
										resolved: item.approval.resolved,
										approved: item.approval.approved,
										timedOut: item.approval.timedOut,
									}
								: undefined,
						};
						if (child.childId != null) childRows.set(child.childId, child);
						parentRow.children = [...(parentRow.children ?? []), child];
						continue;
					}
					// No parent found — fall through and draw it as a top-level row
					// rather than dropping the event.
				}
			}
			const row: ToolChipRow =
				item.kind === 'tool'
					? {
							id: toolRowId(item, idx),
							callId: item.callId,
							imagePaths: item.imagePaths,
							// A delegated subagent's own card: a second agent, so it gets the
							// agent card and carries the id a `SteerChild` names.
							kind: item.parent === 'delegate' ? 'agent' : undefined,
							childId: item.childId,
							segments: item.segments,
							label: item.name,
							codeMode: item.codeMode,
							startedAt: item.startedAt,
							chip: item.args && item.args !== item.name ? item.args : '',
							status:
								item.codeMode && !codeModeTerminal(item.codeMode.stage)
									? item.queued
										? 'queued'
										: 'running'
									: item.uiType === 'rejected'
										? 'rejected'
										: item.content === undefined
											? item.queued
												? 'queued'
												: 'running'
											: item.ok === false
												? 'aborted'
												: 'done',
							detail:
								item.codeMode && !codeModeTerminal(item.codeMode.stage)
									? undefined
									: item.content
										? [item.content]
										: item.approval?.diff
											? [item.approval.diff]
											: undefined,
							waiting: item.waiting,
							uiType: item.uiType,
							approval: item.approval
								? {
										requestId: item.approval.requestId,
										diff: item.approval.diff || '',
										resolved: item.approval.resolved,
										approved: item.approval.approved,
										timedOut: item.approval.timedOut,
									}
								: undefined,
						}
					: {
							id: `approval-${item.requestId}`,
							label: item.toolName,
							chip: '请求批准',
							status: item.resolved
								? item.approved
									? 'done'
									: 'aborted'
								: 'running',
							detail: item.diff ? [item.diff] : undefined,
							uiType: item.diff ? 'diff' : undefined,
							approval: {
								requestId: item.requestId,
								diff: item.diff,
								resolved: item.resolved,
								approved: item.approved,
								timedOut: item.timedOut,
							},
						};

			// A child card is findable by id from anywhere later in this turn.
			if (row.kind === 'agent' && row.childId != null)
				childRows.set(row.childId, row);
			if (lastStep?.type === 'tools') {
				lastStep.rows.push(row);
				// The step's clock anchors on its FIRST tool — later calls in the
				// same tools phase extend the run, they don't restart it.
				if (lastStep.startedAt == null && item.kind === 'tool') {
					lastStep.startedAt = item.startedAt;
				}
				// The step's END anchors on its latest tool result — persisted rows
				// carry `ts`, live ones stamp it on `ToolCallFinished`.
				if (item.kind === 'tool' && item.ts != null) {
					lastStep.endedAt = Math.max(lastStep.endedAt ?? 0, item.ts);
				}
			} else {
				t.steps.push({
					type: 'tools',
					rows: [row],
					startedAt: item.kind === 'tool' ? item.startedAt : undefined,
					endedAt: item.kind === 'tool' ? item.ts : undefined,
				});
			}
		}
	}

	flush(end);
}

/** Structural equality over fold output (plain objects, arrays, primitives).
 * Strings shared with the items compare by reference, so this is cheap. */
function sameShape(a: unknown, b: unknown): boolean {
	if (a === b) return true;
	if (
		typeof a !== 'object' ||
		typeof b !== 'object' ||
		a === null ||
		b === null
	)
		return false;
	if (Array.isArray(a)) {
		if (!Array.isArray(b) || a.length !== b.length) return false;
		for (let i = 0; i < a.length; i++) if (!sameShape(a[i], b[i])) return false;
		return true;
	}
	if (Array.isArray(b)) return false;
	const ka = Object.keys(a);
	if (ka.length !== Object.keys(b).length) return false;
	for (const k of ka) {
		if (
			!sameShape(
				(a as Record<string, unknown>)[k],
				(b as Record<string, unknown>)[k]
			)
		)
			return false;
	}
	return true;
}

/** A refolded tail turn is built from fresh objects on every flush. Hand back
 * the previous fold's step objects (and the previous turn itself) wherever the
 * content is unchanged, so a long running turn re-renders only the step that
 * is actually growing instead of every step it has accumulated. */
function reuseTurn(prev: Turn | undefined, next: Turn): Turn {
	if (!prev || prev.id !== next.id) return next;
	let allSame = prev.steps.length === next.steps.length;
	for (let i = 0; i < next.steps.length; i++) {
		const old = prev.steps[i];
		if (old && sameShape(old, next.steps[i])) next.steps[i] = old;
		else allSame = false;
	}
	if (
		allSame &&
		prev.userText === next.userText &&
		prev.ts === next.ts &&
		prev.assistantTs === next.assistantTs &&
		prev.hi === next.hi
	) {
		return prev;
	}
	return next;
}

/** Turns mount all at once, behind the loading veil; `content-visibility: auto` then
 *  skips offscreen layout and paint, so scrolling costs nothing per turn. */

/** Per-turn preview strings — WeakMap'd on the cache-stable Turn so the
 * regex-heavy collapse only runs once per turn instead of once per flush
 * (every flush used to re-run it over EVERY user message). */
const userPreviewCache = new WeakMap<Turn, string>();

function userPreviewOf(turn: Turn): string {
	let s = userPreviewCache.get(turn);
	if (s === undefined) {
		s = getUserPreview(turn.userText);
		userPreviewCache.set(turn, s);
	}
	return s;
}

/** Rail label for the kind of block a step draws. */
const STEP_LABEL: Record<AssistantStep['type'], string> = {
	thinking: '思考',
	text: '输出',
	tools: '工具',
	compaction: '压缩',
	system: '提示',
	plan: '计划',
};

/** Rail preview + weight per step — WeakMap'd on the step object, which the
 * tail reconcile keeps stable, so a flush only recomputes the growing step. */
/** Rail dashes per answer — longer answers fold step runs into one dash. */
const MAX_STEP_MARKS = 6;

const stepMarkCache = new WeakMap<
	AssistantStep,
	{ preview: string; weight: number }
>();

function stepMarkInfo(step: AssistantStep): {
	preview: string;
	weight: number;
} {
	let info = stepMarkCache.get(step);
	if (!info) {
		info = { preview: stepPreview(step), weight: stepWeight(step) };
		stepMarkCache.set(step, info);
	}
	return info;
}

/** One-line rail preview; clipped before the whitespace collapse. */
function stepPreview(step: AssistantStep): string {
	const raw = getAssistantPreview([step]);
	const cut = clipPreview(raw);
	// The mark's own label names the block, so the "思考: " prefix is dropped.
	return cut
		.replace(/^(思考|工具):\s*/, '')
		.replace(/\s+/g, ' ')
		.trim();
}

/** Rail tooltips get one line: 160 characters, then an ellipsis. */
function clipPreview(text: string, max = 160): string {
	return text.length > max ? `${text.slice(0, max).trimEnd()}…` : text;
}

/** Block weight in characters. A tool step counts its cards: the card body
 *  (`detail` — streamed text, report, diff, log) is what makes a turn long to
 *  scroll, not its prose. */
function stepWeight(step: AssistantStep): number {
	if (step.type === 'compaction') return 0;
	// The plan card is a fixed-height block too — its content is reviewed
	// on the card, not weighed for collapse.
	if (step.type === 'plan') return 200;
	if (step.type !== 'tools') return step.text.length;
	let n = 0;
	for (const row of step.rows) {
		n += row.label.length + 40;
		if (row.detail) {
			for (const line of row.detail) n += line.length + 1;
		}
	}
	return n;
}

/** Render the full assistant text without truncation; virtualized steps
 *  handle offscreen DOM cost. */
function AssistantText({
	text,
	animating,
	workspaceRoot,
	onOpenWorkspaceFile,
}: WorkspaceLinkProps & {
	text: string;
	animating?: boolean;
}) {
	return (
		/* The answer is the one surface that opts into the per-word fade:
		 * it is what the reader is watching arrive. */
		<MemoStreamdown
			text={text}
			surface="answer"
			animating={animating}
			streamFx="animate"
			visualAnswers
			workspaceRoot={workspaceRoot}
			onOpenWorkspaceFile={onOpenWorkspaceFile}
		/>
	);
}

/** Anything Streamdown renders differently from plain text: inline markup,
 *  headings/quotes/lists (bulleted and numbered), tables, HTML, links and
 *  autolinks, `$…$` inline math (the renderer enables single-dollar), and
 *  backslash escapes. `\` last in the class — JS regex needs it doubled. */
const PLAIN_MARKUP = /[`*_#[\]|<>~$\\]|https?:\/\/|^\s*(?:[-+>]|\d+[.)])\s/m;

/** One assistant step. `memo` + the tail reconcile in `turns` keep a settled
 * step's object stable, so a delta in a long running turn re-renders only the
 * step that is growing — not every tool row and trace the turn has collected.
 * `streaming` only matters to the last step, so earlier steps ignore it. */
const TurnStep = memo(
	function TurnStep({
		step,
		scope,
		isLastStep,
		streaming,
		allowPlain = true,
		open,
		onOpenChange,
		workspaceRoot,
		onOpenWorkspaceFile,
	}: WorkspaceLinkProps & {
		step: AssistantStep;
		scope: string;
		isLastStep: boolean;
		streaming: boolean;
		/** The plain-text fast path may be used — false for a step that mounted
		 *  as the live tail (see the text branch). */
		allowPlain?: boolean;
		open: boolean;
		onOpenChange: (open: boolean) => void;
	}) {
		if (step.type === 'thinking') {
			return (
				<ThinkingBlock
					text={step.text}
					done={step.done}
					startedAt={step.startedAt}
					elapsedMs={step.elapsedMs}
					open={open}
					onOpenChange={onOpenChange}
				/>
			);
		}

		if (step.type === 'text') {
			const isAnimating = streaming && isLastStep;
			// A tool round usually opens with a one-line preamble ("Let me check
			// …"). Those short, markup-free non-final blocks don't need a full
			// Streamdown pipeline; mounting dozens of them while scrolling was a
			// large part of the jank. Final answers always use Streamdown. The
			// choice is fixed when the step mounts (`allowPlain`): a block mounted
			// while it was the live tail must not swap renderers — and reflow —
			// the moment a tool call makes it "non-last".
			const plain =
				allowPlain &&
				!isLastStep &&
				step.text.length <= 280 &&
				!PLAIN_MARKUP.test(step.text);

			return (
				<div className="w-full min-w-0 text-[14px] [&_p]:max-w-none">
					{plain ? (
						<div className="husk-answer break-words whitespace-pre-wrap">
							{step.text}
						</div>
					) : (
						<AssistantText
							text={step.text}
							animating={isAnimating}
							workspaceRoot={workspaceRoot}
							onOpenWorkspaceFile={onOpenWorkspaceFile}
						/>
					)}
				</div>
			);
		}

		if (step.type === 'tools') {
			// Older execution records still own their artifact viewer.
			if (step.rows.every((row) => row.label === 'code_mode')) {
				return (
					<ToolChips
						rows={step.rows}
						sessionKey={scope}
						workspaceRoot={workspaceRoot}
						renderProse={(text) => (
							<MemoStreamdown
								surface="tool"
								text={text}
								animating={streaming && isLastStep}
							/>
						)}
					/>
				);
			}
			const tail = step.phases?.at(-1);
			const summary = summarizeActivity(
				step.rows,
				streaming && isLastStep,
				tail?.type === 'thinking' && !tail.done ? tail.text : undefined,
				step.phases?.some((phase) => phase.type === 'thinking') ?? false
			);
			const end = step.endedAt ?? step.phaseEnd;
			const elapsedMs =
				summary.mode === 'tools_done' && step.startedAt != null && end != null
					? end - step.startedAt
					: undefined;
			return (
				<AssistantStatus
					mode={summary.mode}
					thinkingText=""
					startedAt={step.startedAt}
					elapsedMs={elapsedMs}
					activityLabel={summary.label}
					failed={summary.mode === 'tools_done' && summary.failed}
					preview={summary.detail}
					open={open}
					onOpenChange={onOpenChange}
				>
					{(step.phases ?? [step]).map((phase, index) =>
						phase.type === 'thinking' ? (
							<ThinkingBlock key={index} {...phase} nested />
						) : (
							<ToolChips
								key={index}
								sessionKey={scope}
								workspaceRoot={workspaceRoot}
								rows={phase.rows}
								renderProse={(text) => (
									<MemoStreamdown
										surface="tool"
										text={text}
										animating={
											summary.mode === 'tools' && (!tail || phase === tail)
										}
									/>
								)}
							/>
						)
					)}
				</AssistantStatus>
			);
		}

		if (step.type === 'system') {
			return (
				<div
					// `w-full` + `min-w-0` + `overflow-wrap:anywhere` — an
					// upstream error carries a compact JSON blob whose
					// unbreakable tail (the whole `)","param":null,...}` run)
					// otherwise becomes this row's min-content width, pushing
					// it past the column and clipping the tail of every
					// wrapped line. Same fix as the user bubble above.
					className="w-full min-w-0 py-1 font-mono text-xs
						[overflow-wrap:anywhere] break-words text-neutral-500 select-none"
				>
					{step.text}
				</div>
			);
		}

		if (step.type === 'compaction') {
			const { stats, manual } = step;
			if (!stats) return <AssistantStatus mode="compacted" thinkingText="" />;
			const { before, after, remaining, removed } = stats;
			const saved = before - after;
			const tokens = (n: number) => n.toLocaleString('zh-CN');
			return (
				<AssistantStatus
					mode="compacted"
					thinkingText=""
					open={open}
					onOpenChange={onOpenChange}
				>
					<div
						className="text-text-secondary ml-6 flex flex-col gap-1 pb-1 text-xs
							leading-5 tabular-nums"
					>
						<div>
							{manual ? '手动压缩' : '自动压缩'}
							{before > 0 && (
								<>
									{' '}
									· 节省{' '}
									{((saved / before) * 100).toLocaleString('zh-CN', {
										maximumFractionDigits: 1,
									})}
									%
									<span className="inline-block">
										（{tokens(saved)} token）
									</span>
								</>
							)}
						</div>
						<div>
							估算占用 {tokens(before)} →{' '}
							<span className="inline-block">{tokens(after)} token</span>
						</div>
						{(remaining !== undefined || removed !== undefined) && (
							<div>
								{remaining !== undefined &&
									`窗口剩余约 ${tokens(remaining)} token`}
								{remaining !== undefined && removed !== undefined && ' · '}
								{removed !== undefined && (
									<span className="inline-block">
										移除 {tokens(removed)} 条消息
									</span>
								)}
							</div>
						)}
					</div>
				</AssistantStatus>
			);
		}

		if (step.type === 'plan') {
			return (
				<div className="w-full min-w-0">
					<PlanCard plan={step.plan} />
				</div>
			);
		}

		return null;
	},
	(a, b) =>
		a.step === b.step &&
		a.scope === b.scope &&
		a.isLastStep === b.isLastStep &&
		a.allowPlain === b.allowPlain &&
		a.open === b.open &&
		a.onOpenChange === b.onOpenChange &&
		a.workspaceRoot === b.workspaceRoot &&
		a.onOpenWorkspaceFile === b.onOpenWorkspaceFile &&
		(!a.isLastStep || a.streaming === b.streaming)
);

/** Real step heights, outliving the VirtualStep instance: a turn trimmed and
 *  revealed again, or a session switched away and back, remounts its steps —
 *  an instance-local ref fell back to the length estimate every time, and
 *  each estimate→real correction moved the content above the reader.
 *
 *  Keyed session-first: turn ids are `t{hi}` — an index into ONE history — so
 *  a flat key let session B's `t12` placeholder inherit session A's height
 *  and land the scroll at the wrong offset. Each bucket includes the measured content width so
 *  resizing a split pane cannot seed another layout with stale heights.
 *
 *  Bounded: sessions evict oldest-first, and touching a session moves it to
 *  the young end of the outer map (insertion order). */
const stepHeights = new Map<string, Map<string, number>>();
const STEP_HEIGHT_CACHE_MAX = 4000;
let stepHeightEntries = 0;

/** Last measured height for one step in one session, if any. An empty scope
 *  is the unscoped bucket — callers that do not identify a session (tests,
 *  a bare `<ChatStream>` with no `sessionKey`) share it, which is what the
 *  cache did before it was scoped. */
function recallStepHeight(scope: string, id: string): number | undefined {
	return stepHeights.get(scope)?.get(id);
}

function rememberStepHeight(scope: string, id: string, height: number) {
	if (!Number.isFinite(height) || height < 0) return;
	let bucket = stepHeights.get(scope);
	if (bucket)
		stepHeights.delete(scope); // re-insert below: touch = youngest
	else bucket = new Map();
	stepHeights.set(scope, bucket);
	if (!bucket.has(id)) stepHeightEntries += 1;
	bucket.set(id, height);
	while (stepHeightEntries > STEP_HEIGHT_CACHE_MAX) {
		if (stepHeights.size === 1) {
			const first = bucket.keys().next().value;
			if (first === undefined) break;
			bucket.delete(first);
			stepHeightEntries--;
			continue;
		}
		const oldest = stepHeights.entries().next().value;
		if (oldest === undefined) break;
		stepHeights.delete(oldest[0]);
		stepHeightEntries -= oldest[1].size;
	}
}

/** Keys that scroll the stream — a reader gesture, same as a wheel. */
const SCROLL_KEYS = new Set([
	'ArrowUp',
	'ArrowDown',
	'PageUp',
	'PageDown',
	'Home',
	'End',
	' ',
]);

/** The dock pill's glyph pair. At rest it shows what the sidebar HOLDS (a
 *  diff marker, a document box); on hover it swaps to the toggle glyph, so
 *  the button says “you have changes” until the pointer asks “what does
 *  clicking do”. Both live in the same box so nothing shifts. */
function DockGlyph({
	open,
	tab,
}: {
	open: boolean;
	tab?: 'changes' | 'artifacts' | null;
}) {
	const cls = 'h-4 w-4';
	const Content = tab === 'artifacts' ? Package : FileDiff;
	const Action = open ? PanelRightClose : PanelRightOpen;
	return (
		<span
			className="relative flex h-4 w-4 flex-none items-center justify-center"
		>
			<span
				className="absolute inset-0 flex items-center justify-center
					transition-opacity duration-150 group-hover:opacity-0"
			>
				<Content className={cls} />
			</span>
			<span
				className="absolute inset-0 flex items-center justify-center opacity-0
					transition-opacity duration-150 group-hover:opacity-100"
			>
				<Action className={cls} />
			</span>
		</span>
	);
}

/** Placeholder height before a step has been measured. Markdown gets a
 *  block-based estimate; status rows are ~one collapsed header. The first
 *  mount measures and caches the real height. */
function estimateStepHeight(step: AssistantStep, width?: number): number {
	switch (step.type) {
		case 'text':
			return estimateAnswerHeight(step.text, width);
		case 'plan':
			return 104;
		case 'system':
			return 28;
		case 'compaction':
		case 'thinking':
		case 'tools':
			return 36;
	}
}

/** A step in the mounted window. Off-window it is a fixed-height placeholder
 *  that still carries the DOM id (rail anchors work); IntersectionObserver
 *  mounts the real TurnStep before it scrolls in and unmounts it after it
 *  leaves the overscan. The chat view owns tool/thinking expansion across
 *  both step unmounts and cross-turn trimming.
 */
const VirtualStep = memo(function VirtualStep({
	step,
	turnId,
	stepIdx,
	isLastStep,
	streaming,
	scope,
	open,
	onStepOpenChange,
	workspaceRoot,
	onOpenWorkspaceFile,
}: WorkspaceLinkProps & {
	step: AssistantStep;
	turnId: string;
	stepIdx: number;
	isLastStep: boolean;
	streaming: boolean;
	/** Session key — the height cache's scope. */
	scope: string;
	open: boolean;
	onStepOpenChange: (turnId: string, stepIdx: number, open: boolean) => void;
}) {
	const api = useContext(VirtualStepContext);
	const [mounted, setMounted] = useState(
		() => typeof IntersectionObserver === 'undefined'
	);
	const id = `chat-turn-${turnId}-step-${stepIdx}`;
	const onOpenChange = useCallback(
		(open: boolean) => onStepOpenChange(turnId, stepIdx, open),
		[onStepOpenChange, turnId, stepIdx]
	);
	// A prepend can change both turnId and stepIdx. Keep the real height:
	// a short estimate could put the end of a visible answer above the reader.
	const textIndex = step.type === 'text' ? step.hi : undefined;
	const cacheId =
		textIndex != null ? `text:${textIndex}` : `${id}:${step.type}`;
	const history = useMemo(
		() => (api ? { id: cacheId, state: api.historyState } : null),
		[api, cacheId]
	);
	const [height, setHeight] = useState(
		() =>
			recallStepHeight(`${scope}:${api?.width()}`, cacheId) ??
			estimateStepHeight(step, api?.width())
	);
	const wrapRef = useRef<HTMLDivElement>(null);
	const measuredRef = useRef(height);
	// The placeholder height the real node replaces — read by the mount's
	// anchoring pass without making that effect depend on `height`.
	const placeholderRef = useRef(height);
	placeholderRef.current = height;
	const mountedRef = useRef(mounted);
	mountedRef.current = mounted;
	const unmountTimerRef = useRef<number | null>(null);
	// The live tail never unmounts: a reader scrolled away from a streaming
	// step would otherwise freeze it at a stale height, and the jump back to
	// the bottom lands short.
	const liveRef = useRef(false);
	liveRef.current = streaming && isLastStep;
	// Renderer choice fixed at mount (see TurnStep's text branch).
	const allowPlainRef = useRef(!(streaming && isLastStep));
	if (!mounted) allowPlainRef.current = !(streaming && isLastStep);

	// First layout pass: a step already inside the (final) viewport mounts in
	// this commit, before paint — no blank-placeholder frame. Steps further
	// away keep waiting for the observer, exactly as before.
	// The first session render precedes installation of the shared observer.
	// Seed those placeholders from their real column width before paint.
	useLayoutEffect(() => {
		if (api || mounted || !wrapRef.current) return;
		const cached = recallStepHeight(
			`${scope}:${wrapRef.current.clientWidth}`,
			cacheId
		);
		if (cached != null) {
			measuredRef.current = cached;
			setHeight(cached);
		}
	}, [api, mounted, scope, cacheId]);
	const firstCheckRef = useRef(false);
	useLayoutEffect(() => {
		if (mounted || firstCheckRef.current || !api || !wrapRef.current) return;
		firstCheckRef.current = true;
		if (api.isNear(wrapRef.current)) setMounted(true);
	}, [api, mounted]);

	useEffect(() => {
		if (!api || !wrapRef.current) return;
		return api.observe(wrapRef.current, (visible) => {
			if (visible) {
				if (unmountTimerRef.current != null) {
					window.clearTimeout(unmountTimerRef.current);
					unmountTimerRef.current = null;
				}
				startTransition(() => setMounted(true));
				return;
			}
			// Hysteresis: a fast scroll must not mount/unmount the same step on
			// every frame. Keep it until it has been out of the overscan for a
			// moment; a re-entry cancels the pending unmount.
			if (!mountedRef.current || unmountTimerRef.current != null) return;
			unmountTimerRef.current = window.setTimeout(() => {
				unmountTimerRef.current = null;
				if (liveRef.current) return;
				// A scroll correction can invalidate an older visibility report.
				// Recheck the actual window before replacing content with a spacer.
				const el = wrapRef.current;
				if (!el || !mountedRef.current || isLayoutResizing() || api.isNear(el))
					return;
				// Flush the measured height in the SAME commit as the unmount so
				// swapping the real node for its placeholder cannot move the scroll.
				const measured = boxHeight(el);
				measuredRef.current = measured;
				setHeight(measured);
				setMounted(false);
			}, 1200);
		});
	}, [api]);

	useEffect(
		() => () => {
			if (unmountTimerRef.current != null)
				window.clearTimeout(unmountTimerRef.current);
		},
		[]
	);

	useLayoutEffect(() => {
		if (!mounted) return;
		const el = wrapRef.current;
		if (!el) return;
		const actual = boxHeight(el);
		measuredRef.current = actual;
		rememberStepHeight(`${scope}:${el.clientWidth}`, cacheId, actual);
		const track = (h: number) => {
			measuredRef.current = h;
			rememberStepHeight(`${scope}:${el.clientWidth}`, cacheId, h);
		};
		// The shared observer batches mount swaps and later growth together.
		if (api) return api.measure(el, placeholderRef.current, track);
		const ro = new ResizeObserver(() => {
			if (wrapRef.current) track(boxHeight(wrapRef.current));
		});
		ro.observe(el);
		return () => ro.disconnect();
	}, [mounted, cacheId, scope, api]);

	useLayoutEffect(() => {
		if (mounted) return;
		// Freeze the placeholder at the last measured height so unmounting a
		// visible step cannot change the scroll height. Layout effect: a passive
		// one let the wrong height paint for a frame.
		if (height !== measuredRef.current) setHeight(measuredRef.current);
	}, [mounted, height]);

	return (
		<div
			ref={wrapRef}
			id={id}
			data-history-text={textIndex}
			data-step-placeholder={mounted ? undefined : ''}
			data-step-mounted={mounted ? '' : undefined}
			data-step-live={liveRef.current ? '' : undefined}
			style={mounted ? undefined : { height }}
			className="w-full"
		>
			{mounted && (
				<StepHistory.Provider value={history}>
					<TurnStep
						step={step}
						scope={scope}
						isLastStep={isLastStep}
						streaming={streaming}
						allowPlain={allowPlainRef.current}
						open={open}
						onOpenChange={onOpenChange}
						workspaceRoot={workspaceRoot}
						onOpenWorkspaceFile={onOpenWorkspaceFile}
					/>
				</StepHistory.Provider>
			)}
		</div>
	);
});

/** Blocks a turn contributes to the mounted budget. A plain user/assistant
 *  turn counts its prompt bubble; a tool-heavy turn counts every step (a
 *  single turn is never split by the cross-turn budget). */
function turnBlockWeight(turn: Turn): number {
	return turn.steps.length + (turn.userText ? 1 : 0);
}

/** Scroll range a column needs before the wheel is worth grabbing. Below it
 *  the stream never emits a scroll event a reader can produce, and the
 *  scroll-up reveal — the only way trimmed turns come back — never fires. */
const MIN_SCROLL_TRAVEL = 240;

/** Back-off before a short column asks again after a page failed to load.
 *  A failure is not "no more history" — but the column emits no scroll
 *  event, so without a timed retry nothing would ever ask again. */
const FILL_RETRY_MS = 2000;

/** Pixels of scroll range, or `null` when the element has no layout at all
 *  (jsdom, a collapsed pane). `null` is not "short": without a real viewport
 *  the trim and reveal rules must stay out of the way rather than guess. */
function scrollTravel(el: HTMLElement): number | null {
	if (el.clientHeight === 0) return null;
	return el.scrollHeight - el.clientHeight;
}

/** One turn's full row — user bubble, assistant steps, turn-end footer.
 * `memo` + the incremental parse cache mean a settled turn's `turn`
 * object survives unchanged across flushes, so a streaming delta only
 * re-renders the LAST turn instead of reconciling the whole history.
 * `streaming` is `view.streaming && isLast` — folded in by the caller so
 * a non-last turn's props stay stable while a turn runs. */
const ChatTurn = memo(function ChatTurn({
	windowed,
	turn,
	retryable,
	streaming,
	scope,
	openSteps,
	onStepOpenChange,
	workspaceRoot,
	onOpenWorkspaceFile,
}: WorkspaceLinkProps & {
	windowed: boolean;
	turn: Turn;
	/** Carries the retry control — the last ANSWER turn, which is not always
	 *  the structurally last one (a manual-compaction block sits after it). */
	retryable: boolean;
	streaming: boolean;
	/** Session key — the height cache's scope, handed down as a prop rather
	 *  than read from context: the stream's first render has no context value
	 *  yet, and a placeholder seeded under the wrong scope fell back to the
	 *  length estimate on every remount. */
	scope: string;
	openSteps?: ReadonlySet<number>;
	onStepOpenChange: (turnId: string, stepIdx: number, open: boolean) => void;
}) {
	// After local reveals or pagination, retain a measured rail target but
	// recycle everything inside distant turns on either side of the reader.
	const api = useContext(VirtualStepContext);
	const shell = useRef<HTMLDivElement>(null);
	const [spacer, setSpacer] = useState(0);
	const previousHeight = useRef(0);
	useLayoutEffect(() => {
		const el = shell.current;
		if (!api || !el) return;
		if (spacer && !windowed) setSpacer(0);
		if (!spacer && previousHeight.current)
			api.restoreTurn(el, previousHeight.current);
		previousHeight.current = spacer;
	}, [api, spacer, windowed]);
	useEffect(() => {
		const el = shell.current;
		if (!windowed || !api || !el) return;
		let timer = 0;
		const stop = api.observe(el, (visible) => {
			window.clearTimeout(timer);
			if (visible) setSpacer(0);
			else
				timer = window.setTimeout(() => {
					if (
						!isLayoutResizing() &&
						!api.isNear(el) &&
						!el.contains(document.activeElement)
					)
						setSpacer(boxHeight(el));
				}, 650);
		});
		return () => {
			window.clearTimeout(timer);
			stop();
		};
	}, [windowed, api]);
	const target = {
		root: workspaceRoot || scope.slice(0, scope.lastIndexOf(':')),
		id: Number(scope.split(':').pop()) || 0,
	};
	// Undo only reverts the turn's file writes (`undo_last_turn`), so offer it
	// only when a tool row carried a diff — a turn that touched no files has
	// nothing to roll back.
	const hasFileChanges = turn.steps.some(
		(step) =>
			step.type === 'tools' &&
			step.rows.some((row) => row.uiType === 'diff' || !!row.approval?.diff)
	);
	const copyText = useMemo(() => assistantCopyText(turn), [turn]);
	if (spacer)
		return (
			<div
				ref={shell}
				id={`chat-turn-${turn.id}`}
				data-turn-placeholder=""
				className="w-full shrink-0"
				style={{ height: spacer }}
			/>
		);
	return (
		<div
			ref={shell}
			id={`chat-turn-${turn.id}`}
			className="flex w-full flex-col gap-3"
			// Every mounted turn lays out for real. `content-visibility: auto`
			// was tried on this shell and reverted: skipping offscreen layout
			// makes the browser substitute a 320px intrinsic guess for the real
			// height, so (a) `getBoundingClientRect` on a block inside a skipped
			// turn returns a zero rect — the rail's anchor table lost entries and
			// the active mark stopped tracking the scroll — and (b) every
			// estimate→real correction moved the content under the reader. The
			// per-flush cost it was meant to save is already gone (memoized turns
			// + span reuse), so real layout is the cheaper, correct option.
		>
			{turn.userText && (
				<div
					id={`chat-turn-${turn.id}-user`}
					className="ms-auto flex w-fit max-w-[80%] flex-col items-end gap-1"
				>
					<SentMessage text={turn.userText} workspaceRoot={target.root} />
					{turn.ts != null && (
						<TurnFooter
							align="end"
							ts={turn.ts}
							copyText={cleanCopyText(turn.userText, target.root)}
						/>
					)}
				</div>
			)}

			{turn.steps.length > 0 && (
				<div
					id={`chat-turn-${turn.id}-assistant`}
					className="flex w-full flex-col items-start gap-2"
				>
					{turn.steps.map((step, stepIdx) => (
						<VirtualStep
							key={`step-${stepIdx}`}
							step={step}
							turnId={turn.id}
							stepIdx={stepIdx}
							isLastStep={stepIdx === turn.steps.length - 1}
							streaming={streaming}
							scope={scope}
							open={openSteps?.has(stepIdx) ?? false}
							onStepOpenChange={onStepOpenChange}
							workspaceRoot={workspaceRoot}
							onOpenWorkspaceFile={onOpenWorkspaceFile}
						/>
					))}
				</div>
			)}
			{/* ts falls back to the prompt's for text-less turns;
			 * hidden while this turn streams. */}
			{turn.steps.length > 0 &&
				!streaming &&
				(turn.assistantTs ?? turn.ts) != null && (
					<div className="-mt-1">
						<TurnFooter
							align="start"
							ts={(turn.assistantTs ?? turn.ts) as number}
							copyText={copyText}
							durationMs={
								turn.assistantTs != null &&
								turn.ts != null &&
								turn.assistantTs > turn.ts
									? turn.assistantTs - turn.ts
									: undefined
							}
							onRetry={retryable ? () => void retryTurn(target) : undefined}
							onUndo={
								retryable && hasFileChanges
									? () => void undoLastTurn(target)
									: undefined
							}
						/>
					</div>
				)}
		</div>
	);
});

export function ChatStream({
	view,
	bottomPad = 128,
	composerH,
	loading,
	sessionKey,
	hasMore,
	onLoadOlder,
	dockOpen,
	dockCount = 0,
	dockTab,
	dockAdds = 0,
	dockDels = 0,
	onToggleDock,
	jobs,
	jobsOpen,
	onToggleJobs,
	subagents,
	subagentsOpen,
	onToggleSubagents,
	suppressPills = false,
	workspaceRoot,
	onOpenWorkspaceFile,
}: Props) {
	const workspaceName = useMemo(() => {
		const colon = sessionKey ? sessionKey.lastIndexOf(':') : -1;
		const root =
			workspaceRoot ||
			(sessionKey && colon > 0 ? sessionKey.slice(0, colon) : '');
		return root.split(/[\\/]/).filter(Boolean).pop() || '';
	}, [workspaceRoot, sessionKey]);
	const scrollRef = useRef<HTMLDivElement>(null);
	const compensation = useRef<ReturnType<
		typeof createScrollCompensation
	> | null>(null);
	const endRef = useRef<HTMLDivElement>(null);
	const contentWidth = useRef(0);
	const [virtualApi, setVirtualApi] = useState<VirtualStepApi | null>(null);
	// Turn ids use global history positions; step ordinals are within the
	// full turn, so trimming the mounted window cannot change this identity.
	const [openSteps, setOpenSteps] = useState(
		() => new Map<string, ReadonlySet<number>>()
	);
	const onStepOpenChange = useCallback(
		(turnId: string, stepIdx: number, open: boolean) => {
			setOpenSteps((previous) => {
				const steps = new Set(previous.get(turnId));
				if (steps.has(stepIdx) === open) return previous;
				if (open) steps.add(stepIdx);
				else steps.delete(stepIdx);
				const next = new Map(previous);
				if (steps.size) next.set(turnId, steps);
				else next.delete(turnId);
				return next;
			});
		},
		[]
	);
	const pinnedRef = useRef(true);
	// A programmatic smooth scroll (rail jump, scroll-to-bottom) is running.
	const {
		active: isSmoothScrollingRef,
		generation,
		cancel,
		navigate,
	} = useScrollNavigation(scrollRef, sessionKey);
	const [isAtBottom, setIsAtBottom] = useState(true);
	// Index of the last user item seen — a newly appended one means the
	// user just submitted, which always re-pins to the bottom.
	const lastUserIdxRef = useRef<unknown>(null);

	// One observer for every step wrapper. Placeholders keep their DOM id, so
	// the rail's existing target lookup keeps working even before the real
	// TurnStep mounts. Created during the FIRST layout pass (not a passive
	// effect): steps run their own layout effects right after, and the API
	// must already exist for their before-paint `isNear` check.
	useLayoutEffect(() => {
		const root = scrollRef.current;
		if (!root || typeof IntersectionObserver === 'undefined') return;
		const windowing = createScrollWindow(root, isLayoutResizing);
		const scroll = createScrollCompensation(root, windowing.syncPosition);
		compensation.current = scroll;
		const isNear = (el: Element) => {
			// Follow the final bottom viewport, not a stale pre-snap scrollTop.
			const rootRect = root.getBoundingClientRect();
			const r = el.getBoundingClientRect();
			const top = r.top - rootRect.top + root.scrollTop;
			const viewTop = pinnedRef.current
				? Math.max(0, root.scrollHeight - root.clientHeight)
				: root.scrollTop;
			return (
				top + r.height >= viewTop - windowing.margin() &&
				top <= viewTop + root.clientHeight + windowing.margin()
			);
		};
		// Bottom-follow and smooth rail jumps own their own final alignment.
		const measurements = createStepMeasurements(
			root,
			() => !pinnedRef.current && !isSmoothScrollingRef.current,
			scroll
		);
		const column = root.firstElementChild;
		if (column) {
			const style = getComputedStyle(column);
			contentWidth.current = Math.round(
				column.clientWidth -
					(parseFloat(style.paddingLeft) || 0) -
					(parseFloat(style.paddingRight) || 0)
			);
		}
		setVirtualApi({
			historyState: createHistoryState(),
			resumeAnchoring: measurements.resumeAnchoring,
			width: () => contentWidth.current,
			measure: measurements.observe,
			settle: measurements.settle,
			observe: windowing.observe,
			isNear,
			restoreTurn(el, previous) {
				if (pinnedRef.current || isSmoothScrollingRef.current) return;
				const rect = el.getBoundingClientRect();
				if (rect.top + previous <= root.getBoundingClientRect().top + 0.5)
					scroll.adjust(rect.height - previous);
			},
		});
		const unsubscribe = onLayoutResizeEnd(() => {
			scroll.finish();
			windowing.refresh(isNear);
		});
		return () => {
			compensation.current = null;
			unsubscribe();
			windowing.disconnect();
			measurements.disconnect();
		};
	}, []);

	useLayoutEffect(() => {
		if (!isAtBottom) virtualApi?.resumeAnchoring();
	}, [isAtBottom, virtualApi]);

	// Only reader input may detach follow mode. Geometry corrections can
	// also emit scroll events, including during the initial backfill.
	const gestureAtRef = useRef(-Infinity);
	const touchY = useRef(0);
	const noteUserScroll = useCallback(
		(up = false) => {
			const interrupted = isSmoothScrollingRef.current;
			cancel();
			const el = scrollRef.current;
			// Only detach follow mode when the stream actually has scroll range;
			// an empty or short stream that fits in the viewport never fires a
			// follow-up scroll event to restore `isAtBottom`, so detaching here
			// would strand the return-to-bottom arrow on screen.
			const canScroll =
				el !== null &&
				(el.scrollHeight - el.clientHeight > 1 || el.scrollTop > 1);
			if ((up && canScroll) || interrupted) {
				pinnedRef.current = false;
				setIsAtBottom(false);
			}
			gestureAtRef.current = performance.now();
			compensation.current?.gesture();
		},
		[cancel]
	);
	// Keyboard paging (PgUp/arrows/Home/space) scrolls the stream whenever
	// focus is not in a text field — the scroller itself is not focusable, so
	// listen on the document. Without it the bottom pin dragged a keyboard
	// reader back down on the next growth.
	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			if (!SCROLL_KEYS.has(e.key)) return;
			const t = e.target as HTMLElement | null;
			if (
				t?.closest(
					"input, textarea, select, [contenteditable='true'], [role='textbox']"
				)
			)
				return;
			if (e.key === 'Home' || e.key === 'End') compensation.current?.finish();
			noteUserScroll(
				['ArrowUp', 'PageUp', 'Home'].includes(e.key) ||
					(e.key === ' ' && e.shiftKey)
			);
		};
		document.addEventListener('keydown', onKey, true);
		return () => document.removeEventListener('keydown', onKey, true);
	}, [noteUserScroll]);
	const noteMiddleClick = useCallback(
		(e: ReactPointerEvent) => {
			if (e.button === 1) noteUserScroll();
		},
		[noteUserScroll]
	);
	const snapBottom = useCallback(() => {
		const el = scrollRef.current;
		if (!el) return;
		el.scrollTo({ top: el.scrollHeight, behavior: 'instant' });
	}, []);

	useEffect(() => {
		// Session switch must land at the newest message — the scroll
		// container is reused across sessions, so its scrollTop and the
		// pinned flag would otherwise keep whatever position the previous
		// session left (that's why some switches opened at the oldest turn).
		pinnedRef.current = true;
		setIsAtBottom(true);
		lastUserIdxRef.current = null;
		// Stale gestures must not veto the landing: a wheel that happened just
		// before the click (or trackpad momentum) would otherwise let the first
		// "not at bottom" event — caused by our own snap racing intrinsic-size
		// growth — read as "the user is scrolling up", leaving the session
		// stranded mid-list. Only a gesture made AFTER the mount counts.
		gestureAtRef.current = -Infinity;
		requestAnimationFrame(() => {
			if (pinnedRef.current) snapBottom();
			requestAnimationFrame(() => {
				if (pinnedRef.current) snapBottom();
			});
		});
	}, [sessionKey, snapBottom]);

	// Land at the newest message once content actually mounts. The
	// sessionKey rAF above fires against the empty/skeleton container and
	// the [view.items] effect can't reach endRef while `loading` still
	// shows the skeleton — so neither reliably lands the scroll. This
	// fires the moment loading clears with items present — every mounted turn
	// is laid out for real by then, so the snap lands on true heights (the
	// column RO re-pins afterwards for growth added above).
	const [landed, setLanded] = useState(false);
	// Layout effect on purpose: the turns mount with the container at scrollTop
	// 0, and a passive effect runs AFTER the browser has already painted that
	// first frame — the reader sees the top of the transcript (or an empty
	// stretch above the tail) for one frame, then the snap jerks to the newest
	// message. Landing before paint removes that flash.
	useLayoutEffect(() => {
		if (landed || loading || view.items.length === 0) return;
		setLanded(true);
		pinnedRef.current = true;
		setIsAtBottom(true);
		// The mounted tail is laid out for real by this commit, so the snap
		// lands on the true height. One rAF re-snap catches fonts or images
		// settling a frame later — nothing else to chase.
		snapBottom();
		requestAnimationFrame(() => {
			if (pinnedRef.current) snapBottom();
		});
	}, [landed, loading, view.items, snapBottom]);

	// ---------- older-history pagination ----------
	const fetchingRef = useRef(false);
	const [fetching, setFetching] = useState(false);
	/** `historyStart` at which the backend answered "no more history" — stops
	 *  the short-column fill from re-asking while `hasMore` catches up. */
	const stalledRef = useRef<number | null>(null);
	/** Pending retry after a page failed — see `FILL_RETRY_MS`. */
	const fillRetryRef = useRef(0);

	const maybeLoadOlder = useCallback(async (): Promise<boolean> => {
		const el = scrollRef.current;
		// Wait for the initial bottom alignment before testing for older pages.
		if (!el || !onLoadOlder || !hasMore || !landed || fetchingRef.current)
			return false;
		fetchingRef.current = true;
		setFetching(true);
		try {
			return await onLoadOlder();
		} finally {
			fetchingRef.current = false;
			setFetching(false);
		}
	}, [hasMore, onLoadOlder, landed]);

	const scrollToBottom = () => {
		compensation.current?.finish();
		pinnedRef.current = true;
		setIsAtBottom(true);
		const el = scrollRef.current;
		if (el)
			navigate(
				() => el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' }),
				snapBottom
			);
		if (marks.length > 0) {
			activeIdxRef.current = marks.length - 1;
			setActiveMarkId(marks[marks.length - 1].id);
		}
	};

	// Span reuse: stream events only mutate the tail (append / rewrite the
	// last items), and `applyEvent` keeps settled item references stable —
	// `items[i] = {...it}` replaces, never edits in place. Leading spans
	// whose item refs still match are reused wholesale; only the tail
	// turn refolds. A prepend shifts indices but keeps refs — detected via
	// `items[delta] === prev.items[0]`; fold just the new head (extending
	// over the old orphan-head span when the splice lands mid-turn), then
	// reuse every old span at its shifted offset so all existing Turn
	// objects keep their identity — a full refold used to invalidate every
	// ChatTurn memo, re-rendering the entire history on each page fetch.
	const parseCacheRef = useRef<{
		items: StreamItem[];
		spans: TurnSpan[];
	} | null>(null);
	const turns = useMemo(() => {
		const items = view.items;
		const spans: TurnSpan[] = [];
		let cursor = 0;
		const prev = parseCacheRef.current;
		if (prev) {
			const delta = items.length - prev.items.length;
			// `delta === items.length` when the previous items were empty —
			// `items[delta]` is out of bounds there, so read it once.
			const boundary =
				delta > 0 && delta < items.length ? items[delta] : undefined;
			// Pure prepend? `prev.items[0]` resurfacing at index `delta` means
			// the old array shifted right wholesale. Fold only the new head —
			// when the splice lands mid-turn (boundary isn't a `user` item),
			// the head fold extends to swallow the old leading orphan span, so
			// the merged turn refolds exactly as a full fold would produce it.
			let spanIdx = 0;
			if (boundary !== undefined && boundary === prev.items[0]) {
				const headEnd =
					boundary.kind === 'user' ? delta : delta + prev.spans[0].span.length;
				foldTurnSpans(items, 0, headEnd, spans);
				cursor = headEnd;
				spanIdx = boundary.kind === 'user' ? 0 : 1;
			}
			for (; spanIdx < prev.spans.length; spanIdx++) {
				const s = prev.spans[spanIdx];
				// The last span of the previous fold is the one still growing (appended
				// rows, an assistant item rewritten in place), so its length and item
				// identities no longer describe it. Reusing it handed the tail fold a run
				// of non-user items, and every flush minted another prompt-less turn;
				// refold it from its own start — a turn begins at a user item.
				if (spanIdx === prev.spans.length - 1) break;

				if (cursor + s.span.length > items.length) break;
				let same = true;
				for (let j = 0; j < s.span.length; j++) {
					if (items[cursor + j] !== s.span[j]) {
						same = false;
						break;
					}
				}
				if (!same) break;
				spans.push(s);
				cursor += s.span.length;
			}
		}
		const firstNew = spans.length;
		foldTurnSpans(items, cursor, items.length, spans);
		// The refolded tail is the running turn: keep its unchanged steps (and
		// the turn itself when nothing moved) so only the growing step renders.
		const prevTail = prev?.spans[prev.spans.length - 1]?.turn;
		for (let i = firstNew; i < spans.length; i++) {
			spans[i] = { ...spans[i], turn: reuseTurn(prevTail, spans[i].turn) };
		}
		parseCacheRef.current = { items, spans };
		return spans.map((s) => s.turn);
	}, [view.items]);

	// Tail-first mount: the unveiling commit mounts only the last MOUNT_CHUNK turns
	// (what the viewport shows), then backfills older turns in small macrotask slices,
	// so no commit grows long enough to block input. Growth happens above the pinned
	// bottom, so it stays invisible. A prepended page mounts in full so the
	// scroll-restore delta measures the real added height. Sized for one commit
	// ≈ <300ms in dev, where StrictMode double-renders.
	const MOUNT_CHUNK = 6;
	const BACKFILL_CHUNK = 4;
	// Mount budget while following the bottom. A running session only ever
	// appended turns and kept every one mounted, so layout, the ResizeObserver
	// re-pin and mark measurement all grew with the session's lifetime —
	// where a reopened page (one history page) stayed smooth. The leading
	// turns unmount again (only while pinned: the loss is above the viewport,
	// and the pin re-snaps the bottom); scrolling up reveals them in
	// REVEAL_CHUNK slices before paging history.
	//
	// Turns alone are the wrong unit: a tool-heavy GPT/Claude turn folds a
	// text preamble + tools row per round, so 30 turns can mean 300+ mounted
	// Streamdown/Collapsible subtrees. Keep the newest blocks under a second
	// budget; the turn cap still protects pure Q&A.
	const MAX_MOUNTED = 30;
	const MAX_MOUNTED_BLOCKS = 120;
	const REVEAL_CHUNK = 8;
	/** Leading turns hidden to stay within the block/turn budget. */
	const hiddenByBudget = useMemo(() => {
		let hidden = turns.length;
		let blocks = 0;
		while (hidden > 0) {
			const weight = turnBlockWeight(turns[hidden - 1]);
			// Always mount the newest turn; a single turn is never split by the
			// cross-turn budget. Otherwise stop before this turn would exceed it.
			if (hidden < turns.length && blocks + weight > MAX_MOUNTED_BLOCKS) break;
			blocks += weight;
			hidden--;
		}
		// Never mount more turns than the old cap, even when every one is tiny.
		return Math.max(hidden, turns.length - MAX_MOUNTED);
	}, [turns]);
	const lastTurnCountRef = useRef(turns.length);
	// Leading turns kept unmounted — decremented by backfill ticks to 0.
	// `hiddenTop` only ever SHRINKS: the old tail-anchored `mounted` count
	// let a newly appended turn push the oldest mounted turn out of the
	// slice — it unmounted (big height loss above the viewport) then
	// remounted one tick later (height back), which is exactly the
	// jump-to-bottom-then-fling-upward the mount window was causing.
	const [hiddenTop, setHiddenTop] = useState<number | null>(null);
	// Initial tail-first backfill — off once it reaches the mount budget or
	// the reader takes over (a trim, a reveal), so it never undoes a trim.
	const [backfilling, setBackfilling] = useState(true);
	const [mountedKey, setMountedKey] = useState(sessionKey);
	if (sessionKey !== mountedKey) {
		setMountedKey(sessionKey);
		setHiddenTop(null);
		setBackfilling(true);
		lastTurnCountRef.current = turns.length;
	}
	const lastStartRef = useRef(view.historyStart);
	if (view.historyStart !== lastStartRef.current) {
		lastStartRef.current = view.historyStart;
		// Prepended page mounts in full — the scroll-restore delta must
		// measure the real added height.
		setHiddenTop(0);
		lastTurnCountRef.current = turns.length;
	}
	// Start at the tail-first chunk, but never lower than the block budget
	// (a huge turn/short history can need more leading turns hidden than 6).
	const tailStart = Math.max(0, turns.length - MOUNT_CHUNK);
	if (hiddenTop === null && turns.length > 0) {
		setHiddenTop(Math.max(tailStart, hiddenByBudget));
	}
	const hidden = hiddenTop ?? Math.max(tailStart, hiddenByBudget);
	useEffect(() => {
		if (!loading) loadStamp('content-mounted');
	}, [loading]);

	// Backfill stops at the block/turn budget: a session kept live in memory
	// can hold hundreds of turns, and re-mounting all of them on every switch
	// back is exactly the cost the budget exists to avoid.
	const backfillFloor = hiddenByBudget;
	useEffect(() => {
		if (!backfilling) return;
		// Backfill mounts turns ABOVE the viewport with no scroll compensation —
		// that is only invisible while the bottom pin re-anchors the column. Once
		// the reader has scrolled away, each chunk would push what they are
		// reading down; stop and leave the rest to the scroll-up reveal, which
		// compensates.
		if (hidden <= backfillFloor || (landed && !pinnedRef.current)) {
			setBackfilling(false);
			return;
		}
		// Idle + transition: each chunk's mount is a Streamdown/highlighter-heavy
		// commit — run it in idle time AND as an interruptible transition so
		// a long session's backfill storm never holds the main thread hostage
		// (previously: back-to-back synchronous commits, clicks queued dead).
		const schedule =
			window.requestIdleCallback ??
			((f: () => void) => window.setTimeout(f, 32));
		const cancel =
			window.cancelIdleCallback ?? ((id: number) => window.clearTimeout(id));
		const id = schedule(() =>
			startTransition(() =>
				setHiddenTop((h) =>
					Math.max(backfillFloor, (h ?? hidden) - BACKFILL_CHUNK)
				)
			)
		);
		if (hidden - BACKFILL_CHUNK <= backfillFloor) loadStamp('backfill-done');
		return () => cancel(id as number);
	}, [hidden, backfilling, backfillFloor, landed, isAtBottom]);

	// Trim while following the bottom. Only a NEW turn can grow the settled
	// block total; a live turn's own steps must not evict older turns
	// mid-stream. The turn count guard also keeps a prepend/reveal from being
	// undone.
	useEffect(() => {
		const countChanged = turns.length !== lastTurnCountRef.current;
		if (countChanged) lastTurnCountRef.current = turns.length;
		if (!countChanged || backfilling || loading || !pinnedRef.current) return;
		if (hidden >= hiddenByBudget) return;
		// Trimming never takes the last of the scroll range: a column shorter
		// than the viewport cannot be scrolled, and every route back to older
		// content hangs off a scroll event. `ensureScrollable` owns that case.
		const el = scrollRef.current;
		const travel = el ? scrollTravel(el) : null;
		if (travel !== null && travel < MIN_SCROLL_TRAVEL) return;
		startTransition(() => setHiddenTop(hiddenByBudget));
	}, [turns.length, hidden, hiddenByBudget, backfilling, loading]);

	const revealTrimmed = useCallback((to: number) => {
		setBackfilling(false);
		startTransition(() =>
			setHiddenTop((h) => Math.min(h ?? to, Math.max(0, to)))
		);
	}, []);
	// The stream must always leave the reader something to scroll with. A column
	// with no scroll range emits no scroll event at all, and BOTH ways older
	// content arrives hang off that event: the trimmed-turn reveal, and the
	// `scrollTop < 480` history fetch. A short column therefore stranded a
	// session on the handful of blocks still mounted — the only escape was the
	// rail, which pages up from a click instead of a scroll.
	const ensureScrollable = useCallback(() => {
		if (loading || !landed || backfilling) return;
		const el = scrollRef.current;
		if (!el) return;
		const travel = scrollTravel(el);
		if (travel === null || travel >= MIN_SCROLL_TRAVEL) return;
		if (hidden > 0) {
			// Locally trimmed turns first: they are already in memory, so this is
			// the cheap way back to a scrollable column.
			revealTrimmed(hidden - REVEAL_CHUNK);
			return;
		}
		if (!hasMore || fetching || fetchingRef.current) return;
		// A page that resolved `false` means the history is drained from this
		// offset. The parent's `hasMore` catches up a render later; until it does
		// the rule must not re-ask, or a drained session would spin on IPC.
		if (stalledRef.current === (view.historyStart ?? 0)) return;
		if (fillRetryRef.current !== 0) return;
		const asked = view.historyStart ?? 0;
		maybeLoadOlder().then(
			(loaded) => {
				if (!loaded) stalledRef.current = asked;
			},
			() => {
				fillRetryRef.current = window.setTimeout(() => {
					fillRetryRef.current = 0;
					ensureScrollableRef.current();
				}, FILL_RETRY_MS);
			}
		);
	}, [
		loading,
		landed,
		backfilling,
		hidden,
		hasMore,
		fetching,
		view.historyStart,
		maybeLoadOlder,
		revealTrimmed,
	]);
	// The column ResizeObserver is set up once; it reaches the current rule
	// through this ref rather than re-subscribing on every dep change.
	const ensureScrollableRef = useRef(ensureScrollable);
	ensureScrollableRef.current = ensureScrollable;
	useEffect(() => () => window.clearTimeout(fillRetryRef.current), []);
	// A new page (or another session) makes the drain probe meaningful again.
	useEffect(() => {
		stalledRef.current = null;
	}, [view.historyStart, sessionKey]);
	// Runs on every input the rule reads (a trim, a landing, a page arriving),
	// and on the geometry changes those deps cannot see — a window resize, a
	// first layout after the window was hidden, the dock opening. `resize` and
	// the column ResizeObserver below both call it for that half.
	useLayoutEffect(() => {
		ensureScrollable();
	}, [ensureScrollable]);
	useEffect(() => {
		window.addEventListener('resize', ensureScrollable);
		return () => window.removeEventListener('resize', ensureScrollable);
	}, [ensureScrollable]);

	const visibleTurns = hidden > 0 ? turns.slice(hidden) : turns;

	// The turn the retry/copy footer belongs to. A manual-compaction block is
	// its own turn at the tail, but retrying is about the last ANSWER — the
	// button must stay on the previous turn instead of moving onto the card.
	const lastAnswerIdx = useMemo(() => {
		for (let i = visibleTurns.length - 1; i >= 0; i--) {
			const t = visibleTurns[i];
			if (t.userText || t.steps.some((s) => s.type !== 'compaction')) return i;
		}
		return visibleTurns.length - 1;
	}, [visibleTurns]);

	const stage = view.streaming
		? replyStage(view, visibleTurns.at(-1)?.steps.at(-1))
		: undefined;

	const marks = useMemo<RailMark[]>(() => {
		if (turns.length === 0) return [];

		const list: RailMark[] = [
			{
				id: 'mark-top',
				type: 'top',
				targetId: 'chat-stream-top',
				previewTitle: '回到顶部',
				previewSnippet: '',
			},
		];

		// Unloaded-history placeholders — the rail is an overview of the
		// WHOLE session, so turns above the loaded page still occupy their
		// share as faded dots (click pages up to that region). Two rows per
		// unloaded turn: the loaded side spends a user mark AND an assistant
		// mark per turn, so one row per unloaded turn made the unloaded share
		// read as half its real length and put the load boundary in the wrong
		// place on the strip.
		const { unloaded, boundaryTurn } = railHistoryBoundary(turns, view);
		// A real half-loaded answer is missing one prompt; standalone notices
		// and fully loaded views contribute no phantom placeholder.
		const openTurns = Math.max(0, unloaded - (boundaryTurn ? 1 : 0));
		const PH_CAP = 120;
		const boundaryRows = boundaryTurn ? 1 : 0;
		const openRows = Math.max(
			0,
			Math.min(openTurns * 2, PH_CAP - boundaryRows)
		);
		for (let i = 0; i < openRows; i++) {
			// Exact two-rows-per-turn pairing while the range fits; even mapping
			// back onto the real ordinal range once the cap compresses it.
			const phIndex =
				openRows === openTurns * 2
					? Math.floor(i / 2)
					: Math.round(
							(i / Math.max(1, openRows - 1)) * Math.max(0, openTurns - 1)
						);
			list.push({
				id: `mark-ph-${i}`,
				type: 'placeholder',
				phIndex,
				targetId: '',
				previewTitle: '未加载的历史',
				previewSnippet: `第 ${phIndex + 1} 个回合`,
			});
		}
		if (boundaryTurn) {
			list.push({
				id: 'mark-ph-boundary',
				type: 'placeholder',
				// Its prompt is ordinal `unloaded - 1`; clicking lands on the
				// answer below because that is the half that is actually loaded.
				phIndex: Math.max(0, unloaded - 1),
				targetId:
					boundaryTurn.steps.length > 0
						? `chat-turn-${boundaryTurn.id}-assistant`
						: '',
				previewTitle: '未加载的历史',
				// `turnOffset` counts the boundary turn as unloaded, so its prompt is
				// 1-based `unloaded`.
				previewSnippet: `第 ${Math.max(1, unloaded)} 个回合的提问`,
			});
		}

		// Turn numbers are GLOBAL ordinals, not loaded indices: on a reopened
		// session the first loaded turn is turn `unloaded + 1` — or `unloaded`
		// when the page cut it in half — so "#1" was naming a turn the reader
		// was not looking at. Only a turn WITH a prompt advances the ordinal:
		// the page-boundary half-turn and a manual-compaction block have no user
		// turn of their own, and counting them shifted every later "#N". A steer
		// bubble keeps its mark but stays inside the turn it interrupted.
		let ordinal = unloaded;
		turns.forEach((turn, idx) => {
			if (opensTurn(turn)) ordinal += 1;
			const turnNum = ordinal;
			// Keep marks for locally trimmed turns too: the rail is the session
			// overview, and handleSelectMark reveals the turn before landing on a
			// step. Skipping them made the left rail lose anchors past the mount
			// budget.
			if (turn.userText) {
				// Length from the COLLAPSED preview, not the raw text: a `/skill` or
				// `@file` mention expands into a multi-kilobyte preamble that the
				// bubble never shows, and measuring that would peg every such prompt
				// at full width.
				const userPreview = userPreviewOf(turn);
				list.push({
					id: `mark-${turn.id}-user`,
					type: 'user',
					turnId: turn.id,
					targetId: `chat-turn-${turn.id}-user`,
					previewTitle: turn.steer
						? `用户插话 · 第 ${Math.max(1, turnNum)} 轮`
						: `用户提问 #${turnNum}`,
					previewSnippet: clipPreview(userPreview),
					len: userPreview.length,
				});
			}

			if (turn.steps.length > 0) {
				const isLastTurn = idx === turns.length - 1;
				// One mark per block, not per turn: a turn is the prompt plus every
				// block the answer arrived in (thinking / tools / prose), and a single
				// dash per turn flattened agentic turns into stubs. A long agentic
				// answer, though, ran to dozens of identical dashes between two
				// prompts, so past MAX_STEP_MARKS consecutive steps share one dash
				// (it lands on the first step of its run).
				const n = turn.steps.length;
				const groups = Math.min(n, MAX_STEP_MARKS);
				for (let g = 0; g < groups; g++) {
					const from = Math.floor((g * n) / groups);
					const to = Math.floor(((g + 1) * n) / groups);
					const step = turn.steps[from];
					const isStreaming = view.streaming && isLastTurn && to === n;
					let len = 0;
					for (let k = from; k < to; k++)
						len += stepMarkInfo(turn.steps[k]).weight;
					const extra = to - from - 1;
					list.push({
						id: `mark-${turn.id}-step-${from}`,
						type: 'assistant',
						turnId: turn.id,
						targetId: `chat-turn-${turn.id}-step-${from}`,
						previewTitle:
							(step.type === 'compaction'
								? `上下文已压缩${step.manual ? '（手动）' : '（自动）'}`
								: step.type === 'system'
									? '系统提醒'
									: `助手回复 #${turnNum} · ${STEP_LABEL[step.type]}`) +
							(extra > 0 ? ` 等 ${extra + 1} 段` : '') +
							(isStreaming ? ' (生成中)' : ''),
						previewSnippet: stepMarkInfo(step).preview,
						len,
						isStreaming,
					});
				}
			} else if (idx === turns.length - 1 && view.streaming) {
				list.push({
					id: `mark-${turn.id}-assistant-waiting`,
					type: 'assistant',
					turnId: turn.id,
					targetId: 'chat-reply-wait',
					previewTitle: `助手回复 #${turnNum}`,
					previewSnippet: '正在等待回复…',
					isStreaming: true,
				});
			}
		});

		// Last mark: `handleSelectMark`'s is-last branch jumps to the newest message.
		list.push({
			id: 'mark-end',
			type: 'end',
			targetId: 'chat-stream-end',
			previewTitle: '跳到最新',
			previewSnippet: '',
		});

		return list;
	}, [
		turns,
		view.streaming,
		view.historyStart,
		view.turnOffset,
		view.turnTotal,
	]);

	// Preview text changes on every delta; geometry only changes when the
	// rendered content grows or marks mount/unmount. Keep the observers and
	// measurement callbacks stable while their inputs follow the latest render.
	const marksRef = useRef(marks);
	marksRef.current = marks;
	const markTargets = useMemo(
		() => marks.map((mark) => `${mark.id}:${mark.targetId}`).join('\n'),
		[marks]
	);
	const measureMarks = useCallback(() => {
		if (isLayoutResizing()) return;
		const el = scrollRef.current;
		if (!el) return;
		const containerTop = el.getBoundingClientRect().top;
		const base = el.scrollTop - containerTop;
		const tops: { id: string; top: number }[] = [];
		let prev = -Infinity;
		for (const mark of marksRef.current) {
			if (mark.type === 'top') continue;
			const target = document.getElementById(mark.targetId);
			if (!target) continue;
			const rect = target.getBoundingClientRect();
			// A block inside a `content-visibility: auto` subtree that is
			// currently skipped has NO layout box — its rect is all zeros, which
			// would land in `tops` as a bogus ≈scrollTop value and break the
			// monotonic order the active-mark binary search depends on (that is
			// exactly how the rail ended up highlighting the wrong mark).
			if (rect.width === 0 && rect.height === 0) continue;
			// Windowed rebuilds can still measure marginally out of order; clamp
			// so the array stays sorted no matter what.
			const top = Math.max(rect.top + base, prev);
			prev = top;
			tops.push({ id: mark.id, top });
		}
		markTopsRef.current = tops;
	}, []);

	const [activeMarkId, setActiveMarkId] = useState<string>('mark-top');
	/** Index of `activeMarkId` inside `marks` — `updateActiveMark` starts its
	 *  walk here, so a scroll frame measures one or two marks instead of all. */
	const activeIdxRef = useRef(0);

	// Absolute scroll-content offsets per mark — measured ONCE after each
	// layout commit, not per scroll event. The old version did N×
	// getElementById + getBoundingClientRect inside every scroll callback
	// (2 marks per turn → hundreds of forced layout reads per frame).
	const markTopsRef = useRef<{ id: string; top: number }[]>([]);
	// Fresh view handle for the placeholder seek loop — `onLoadOlder`'s
	// resolution precedes the prop update by a render.
	const viewRef = useRef(view);
	viewRef.current = view;
	const turnsRef = useRef(turns);
	turnsRef.current = turns;
	const updateActiveMark = useCallback(() => {
		if (isSmoothScrollingRef.current || isLayoutResizing()) return;
		const el = scrollRef.current;
		const marks = marksRef.current;
		if (!el || marks.length === 0) return;

		const { scrollTop, scrollHeight, clientHeight } = el;

		// Bottom first: when the loaded slice roughly fits the viewport both
		// branches match, and the newest message is the honest description of
		// what is on screen — "top" was highlighting the first mark there.
		if (scrollHeight - scrollTop - clientHeight < 48) {
			activeIdxRef.current = marks.length - 1;
			setActiveMarkId(marks[marks.length - 1].id);
			return;
		}

		if (scrollTop < 32) {
			// Very top of the loaded slice. When the history above it is still
			// unloaded, that boundary IS the last placeholder dot — pointing at
			// "回到顶部" there read as "scrolled into the load region and the
			// rail jumped to the top".
			const firstLoaded = marks.findIndex(
				(m) => m.type !== 'top' && m.type !== 'placeholder'
			);
			const hasPlaceholders = marks.some((m) => m.type === 'placeholder');
			const idx = hasPlaceholders && firstLoaded > 0 ? firstLoaded - 1 : 0;
			activeIdxRef.current = idx;
			setActiveMarkId(marks[idx].id);
			return;
		}

		// Walk out from the mark highlighted last, measuring as we go, and stop
		// on the last mark whose top sits above the trigger line. Positions are
		// read HERE, in the scroll frame, not from a cached table: a turn's height
		// changes outside an items update all the time (an expanded tool row, a
		// late image, a font swap), and a cached table then points at the wrong
		// mark — or at marks that no longer exist — so the rail sat on a highlight
		// that had nothing to do with the viewport. A couple of layout reads per
		// frame is the price of always being right.
		const trigger = scrollTop + 100;
		const containerTop = el.getBoundingClientRect().top;
		const topOf = (m: RailMark): number | null => {
			if (!m.targetId) return null; // placeholder — never in the DOM
			const node = document.getElementById(m.targetId);
			if (!node) return null; // windowed out
			const rect = node.getBoundingClientRect();
			if (rect.width === 0 && rect.height === 0) return null;
			return rect.top - containerTop + scrollTop;
		};
		let idx = Math.min(Math.max(activeIdxRef.current, 0), marks.length - 1);
		while (idx + 1 < marks.length) {
			const next = topOf(marks[idx + 1]);
			if (next === null) {
				idx++; // no box to compare (a placeholder) — step over it
				continue;
			}
			if (next <= trigger) idx++;
			else break;
		}
		while (idx > 0) {
			const cur = topOf(marks[idx]);
			if (cur === null) {
				idx--;
				continue;
			}
			if (cur > trigger) idx--;
			else break;
		}
		activeIdxRef.current = idx;
		setActiveMarkId(marks[idx].id);
	}, []);

	// Measure structural changes here; ResizeObserver covers text growth,
	// expanding a thinking/tool row, images, and fonts. A folded reasoning
	// delta has no geometry to measure.
	useEffect(() => {
		measureMarks();
		updateActiveMark();
	}, [measureMarks, updateActiveMark, markTargets, hidden, loading]);

	useEffect(() => {
		const el = scrollRef.current;
		const col = el?.firstElementChild;
		if (!el || !col) return;
		let debounce = 0;
		let fillFrame = 0;
		const geometryChanged = () => {
			if (isLayoutResizing()) {
				// Keep the visible bottom following the *real* viewport during a split
				// resize, without reconciling virtual steps or rail state every frame.
				if (pinnedRef.current) el.scrollTop = el.scrollHeight;
				return;
			}
			// Growth below the viewport → re-anchor the bottom while following.
			// The pin's own scroll events can't clear follow-mode anymore (only
			// a real gesture can), so the landing converges frame by frame. The
			// write stays in this callback: ResizeObserver delivers after layout
			// and before paint, so the offset lands in the same frame as the
			// growth. Deferring it to requestAnimationFrame painted the grown
			// column unpinned for one frame, then snapped — a line-height bounce
			// on every streamed delta.
			if (pinnedRef.current && !isSmoothScrollingRef.current)
				el.scrollTo({ top: el.scrollHeight, behavior: 'instant' });
			// A column or viewport that changed height without the window resizing
			// (first layout after a hidden window, the dock opening) may have
			// dropped under the scroll range the reader needs.
			if (!fillFrame) {
				fillFrame = requestAnimationFrame(() => {
					fillFrame = 0;
					if (!isLayoutResizing()) ensureScrollableRef.current();
				});
			}
			// A layout change moves every mark below it: re-measure AND re-derive
			// the highlight, otherwise the rail keeps pointing at offsets that no
			// longer exist until the reader happens to scroll again.
			window.clearTimeout(debounce);
			debounce = window.setTimeout(() => {
				measureMarks();
				updateActiveMark();
			}, 250);
		};
		const ro = new ResizeObserver((entries) => {
			for (const entry of entries)
				if (entry.target === col && entry.contentRect?.width)
					contentWidth.current = Math.round(entry.contentRect.width);
			geometryChanged();
		});
		const unsubscribe = onLayoutResizeEnd(geometryChanged);
		ro.observe(col);
		// The viewport too: the dock shrinks the scroller, not the column.
		ro.observe(el);
		return () => {
			unsubscribe();
			window.clearTimeout(debounce);
			cancelAnimationFrame(fillFrame);
			ro.disconnect();
		};
	}, [measureMarks, updateActiveMark]);

	const lastUserKey = useMemo(() => {
		for (let i = view.items.length - 1; i >= 0; i--) {
			const item = view.items[i];
			if (item.kind === 'user') return item.hi ?? item;
		}
		return null;
	}, [view.items]);
	// `historyStart` / session the last key was read against — tells a page
	// prepended above from a prompt appended below.
	const keyStartRef = useRef({ start: view.historyStart, session: sessionKey });
	useEffect(() => {
		// A fresh prompt re-pins; history prepends preserve the existing key.
		// Stream growth follows through ResizeObserver instead of forcing
		// scrollIntoView (and layout) on every reasoning delta.
		//
		// Except when the loaded slice had NO user row yet: a tool-heavy last
		// turn can fill the whole first page, so the key starts null and the
		// first older page brings that turn's prompt in. That key change comes
		// from ABOVE (same session, historyStart moved back) — not a new prompt;
		// re-pinning there yanked the reader to the bottom on the first scroll
		// up after launch.
		const prev = keyStartRef.current;
		const prepended =
			prev.session === sessionKey &&
			prev.start != null &&
			view.historyStart != null &&
			view.historyStart < prev.start;
		keyStartRef.current = { start: view.historyStart, session: sessionKey };
		if (
			lastUserKey !== null &&
			lastUserKey !== lastUserIdxRef.current &&
			!prepended
		) {
			cancel();
			compensation.current?.finish();
			pinnedRef.current = true;
			endRef.current?.scrollIntoView({ block: 'end' });
		}
		lastUserIdxRef.current = lastUserKey;
		const marks = marksRef.current;
		if (pinnedRef.current) {
			setIsAtBottom(true);
			if (marks.length > 0) {
				activeIdxRef.current = marks.length - 1;
				setActiveMarkId(marks[marks.length - 1].id);
			}
		}
	}, [
		lastUserKey,
		markTargets,
		sessionKey,
		loading,
		view.historyStart,
		cancel,
	]);

	const markRafRef = useRef(0);
	useEffect(() => () => cancelAnimationFrame(markRafRef.current), []);
	const onScroll = () => {
		// A split preview expands the frozen viewport and can clamp scrollTop.
		// That programmatic scroll is not the reader returning to the bottom.
		if (isLayoutResizing()) return;
		const el = scrollRef.current;
		if (!el) return;
		compensation.current?.progress();
		const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
		// Clamp `scrollTop` at 0 so macOS WKWebView top rubber-band overscroll
		// (`scrollTop < 0`) on a non-overflowing stream does not look scrolled up.
		const atBottom =
			maxScroll <= 1 || maxScroll - Math.max(0, el.scrollTop) <= 1;
		// Programmatic smooth scrolls emit intermediate events far from the
		// bottom — letting them rewrite pinnedRef kills follow-mode mid-
		// animation, and content growth during the animation then strands
		// the scroll short of the new bottom with the pin dead.
		if (!isSmoothScrollingRef.current) {
			if (atBottom) pinnedRef.current = true;
			else if (performance.now() - gestureAtRef.current < 400) {
				// A wheel/touch just happened → the user is really scrolling up.
				pinnedRef.current = false;
			}
		}
		setIsAtBottom(pinnedRef.current);
		if (el.scrollTop < 480) {
			// Locally trimmed turns come back first; history pages only once
			// everything loaded is mounted again.
			// Use this event's gesture-qualified pin state. Landing, smooth
			// scrolling and programmatic geometry changes still keep their pin.
			if (hidden > 0) {
				if (landed && !pinnedRef.current) {
					revealTrimmed(hidden - REVEAL_CHUNK);
				}
			} else void maybeLoadOlder();
		}
		// One mark update per frame max — scroll events fire faster than
		// frames, and the rail highlight doesn't need event-rate precision.
		if (!markRafRef.current) {
			markRafRef.current = requestAnimationFrame(() => {
				markRafRef.current = 0;
				updateActiveMark();
			});
		}
	};

	const handleSelectMark = (mark: RailMark) => {
		compensation.current?.finish();
		cancel();
		const request = generation.current;
		const jump = (el: HTMLElement, id = el.id) =>
			navigate(
				() => el.scrollIntoView({ behavior: 'smooth', block: 'start' }),
				() => document.getElementById(id)?.scrollIntoView({ block: 'start' })
			);
		if (mark.type === 'top') {
			pinnedRef.current = false;
			setIsAtBottom(false);
			activeIdxRef.current = 0;
			setActiveMarkId(mark.id);
			navigate(() =>
				scrollRef.current?.scrollTo({ top: 0, behavior: 'smooth' })
			);
			return;
		}

		if (mark.type === 'placeholder') {
			// Show the pick immediately: paging up takes a moment per page, and
			// without this the rail kept highlighting whatever mark was active while
			// the click looked like it had done nothing at all.
			pinnedRef.current = false;
			setIsAtBottom(false);
			activeIdxRef.current = marks.indexOf(mark);
			setActiveMarkId(mark.id);
			// The boundary dot's own prompt sits above the slice, but the answer
			// it belongs to is already mounted right below it — land there
			// instead of paging up to a turn whose tail is what this dot stands
			// for (paging would also be wrong: the prompt it names can only
			// arrive together with the answer that is already here).
			if (mark.targetId) {
				const mounted = document.getElementById(mark.targetId);
				if (mounted) {
					jump(mounted);
					return;
				}
			}
			// Page up until the dot's OWN turn is loaded, then scroll to it.
			// With `turnOffset` the ordinal is exact: an accumulated slice's
			// user turns are ordinals `turnOffset, turnOffset+1, …` in order, so
			// the target is the `phIndex − turnOffset`-th user turn. Without the
			// field (a view built before it existed) this falls back to
			// estimating a message index from the average turn length.
			const ordinal = mark.phIndex ?? 0;
			const loadedUser = turnsRef.current.reduce(
				(n, t) => n + (opensTurn(t) ? 1 : 0),
				0
			);
			const unloadedNow = Math.max(
				0,
				(viewRef.current.turnTotal ?? loadedUser) - loadedUser
			);
			const start = viewRef.current.historyStart ?? 0;
			const approx = Math.round(
				(ordinal + 0.5) * (start / Math.max(1, unloadedNow))
			);
			void (async () => {
				// Page up until the dot's region is actually in. The old loop had
				// two traps: a blind 12-iteration cap that gave up mid-way — after
				// which the target lookup fell back to the topmost loaded turn,
				// reading as "clicked an unloaded dot, jumped to the top" — and a
				// bare `setTimeout(0)` wait that burned those iterations in
				// milliseconds whenever a page was already in flight. Now it waits
				// out an in-flight page, stops only at real end conditions, and
				// lets the prepend's transition commit before picking the target.
				const nextFrame = () =>
					new Promise<void>((r) => {
						const t = window.setTimeout(r, 60);
						requestAnimationFrame(() => {
							window.clearTimeout(t);
							r();
						});
					});
				for (let i = 0; i < 400; i++) {
					if (generation.current !== request) return;
					const cur = viewRef.current;
					const hs = cur.historyStart ?? 0;
					const inYet =
						cur.turnOffset == null ? hs <= approx : cur.turnOffset <= ordinal;
					if (inYet || hs <= 0) break; // region in / session start reached
					if (fetchingRef.current) {
						await nextFrame(); // a page is already loading — let it land
						continue;
					}
					// Share the in-flight guard with scroll-driven pagination.
					const prepended = await maybeLoadOlder();
					if (!prepended && !fetchingRef.current) break; // history ended
					await nextFrame();
				}
				await nextFrame();
				if (generation.current !== request) return;
				const loaded = turnsRef.current;
				let target: (typeof loaded)[number] | undefined;
				const off = viewRef.current.turnOffset;
				if (off == null) {
					target =
						loaded.find((t) => t.hi != null && t.hi >= approx) ??
						loaded[loaded.length - 1];
				} else {
					const userTurns = loaded.filter(opensTurn);
					const idx = Math.min(
						Math.max(ordinal - off, 0),
						userTurns.length - 1
					);
					target = userTurns[idx] ?? loaded[0];
				}
				const el = target
					? document.getElementById(`chat-turn-${target.id}`)
					: null;
				if (el) {
					pinnedRef.current = false;
					setIsAtBottom(false);
					jump(el);
				}
			})();
			return;
		}

		const isLast = marks[marks.length - 1]?.id === mark.id;
		pinnedRef.current = isLast;
		setIsAtBottom(isLast);
		activeIdxRef.current = marks.indexOf(mark);
		setActiveMarkId(mark.id);

		if (isLast) {
			navigate(
				() =>
					endRef.current?.scrollIntoView({ behavior: 'smooth', block: 'end' }),
				snapBottom
			);
			return;
		}

		const el =
			document.getElementById(mark.targetId) ??
			(mark.turnId
				? document.getElementById(`chat-turn-${mark.turnId}`)
				: null);
		if (el) {
			const targetId = mark.targetId;
			jump(el, targetId);
			return;
		}
		// Trimmed off the mounted window — mount down to its turn, then land.
		const turnIdx = mark.turnId
			? turns.findIndex((t) => t.id === mark.turnId)
			: -1;
		if (turnIdx >= 0 && turnIdx < hidden) {
			revealTrimmed(turnIdx);
			requestAnimationFrame(() => {
				if (generation.current !== request) return;
				const target = document.getElementById(mark.targetId);
				if (!target) return;
				jump(target);
			});
			return;
		}
		// Windowed out — scroll to the shell's measured position; the IO
		// margin mounts the content before it enters the viewport.
		const t = markTopsRef.current.find((x) => x.id === mark.id)?.top;
		if (t != null && scrollRef.current) {
			navigate(() =>
				scrollRef.current?.scrollTo({ top: t - 24, behavior: 'smooth' })
			);
		}
	};

	// ---- Right-click menu -------------------------------------------------
	// The native context menu is suppressed app-wide; the stream gets its own
	// so a selected passage can be copied or handed to the composer as a
	// quote. `selRef` mirrors the selection captured at menu-open time —
	// reading `window.getSelection()` inside the item callback can race the
	// browser clearing it.
	const selRef = useRef('');
	const [hasSelection, setHasSelection] = useState(false);
	const streamRootRef = useRef<HTMLDivElement>(null);

	const syncSelection = () => {
		const text = selectionWithin(streamRootRef.current);
		selRef.current = text;
		setHasSelection(text.length > 0);
	};

	const copySelection = async () => {
		const text = selRef.current;
		if (!text) return;
		try {
			await navigator.clipboard.writeText(text);
		} catch {
			// WebKit fallback when the async clipboard API is unavailable.
			const ta = document.createElement('textarea');
			ta.value = text;
			ta.style.position = 'fixed';
			ta.style.opacity = '0';
			document.body.appendChild(ta);
			ta.select();
			try {
				document.execCommand('copy');
			} catch {
				toast.error('复制失败');
			}
			document.body.removeChild(ta);
		}
	};

	const askAboutSelection = () => {
		const text = selRef.current.trim();
		if (!text) return;
		requestQuote(text);
		// Collapse the highlight once the quote is handed off — the composer
		// echo is now the canonical view of it.
		window.getSelection()?.removeAllRanges();
		setHasSelection(false);
	};

	const pasteToComposer = async () => {
		try {
			const clip = await navigator.clipboard.readText();
			if (clip) requestQuote(clip);
		} catch {
			toast.error('无法读取剪贴板');
		}
	};

	// Turn rows are memoized as a whole — mark-highlight changes and
	// at-bottom toggles during scroll then skip the entire subtree
	// instead of re-rendering hundreds of turn divs per crossing.

	// Whether the floating row above the composer carries the dock pill — the
	// jump-to-bottom arrow lays itself out differently in the two cases.
	//
	// The pill speaks for THIS session: it exists because the session produced
	// files, never because the surrounding repository happens to be dirty. The
	// working tree's own state is the title bar chip's business.
	const dockPillVisible = !!onToggleDock && dockCount > 0;
	const jobsPillVisible = !!onToggleJobs && !!jobs;
	// The subagents' capsule: it says how many children are out, and opens the
	// dock's 子代理 view where each of them can be read and steered.
	const subagentPill =
		subagents && subagents.length > 0 ? summarizeChildren(subagents) : null;
	// The row's capsules in their fixed order; PillIsland decides which of them
	// speak and which wait as icons.
	const pills: IslandPill[] = [];
	if (dockPillVisible) {
		const what = dockTab === 'artifacts' ? '产物' : '改动';
		pills.push({
			key: 'dock',
			label: '侧栏',
			tooltip: dockOpen
				? `关闭侧栏（${what} ${dockCount}）`
				: `打开侧栏 · ${what} ${dockCount}`,
			onClick: onToggleDock,
			pressed: dockOpen,
			data: {
				'data-dock-state': dockOpen ? 'open' : 'closed',
				'data-dock-tab': dockTab ?? undefined,
			},
			// The sidebar's state, not just a badge: the glyph follows what the
			// pill would show, and an “open the sidebar” arrow on hover.
			icon: <DockGlyph open={!!dockOpen} tab={dockTab} />,
			// The numbers are the view's own: a diff reads as its line counts
			// (+/−), a document list as its file count.
			text:
				dockTab === 'changes' ? (
					<>
						<span
							className={cn(
								'flex-none font-mono whitespace-nowrap tabular-nums',
								INK_OVERLAY_SUCCESS
							)}
						>
							+{dockAdds}
						</span>
						<span
							className={cn(
								'flex-none font-mono whitespace-nowrap tabular-nums',
								INK_OVERLAY_ERROR
							)}
						>
							−{dockDels}
						</span>
					</>
				) : (
					<span className="flex-none font-mono whitespace-nowrap tabular-nums">
						{dockCount} 个文件
					</span>
				),
		});
	}
	if (jobsPillVisible && jobs) {
		pills.push({
			key: 'jobs',
			label: '后台任务',
			tooltip: jobsOpen ? '收起后台任务' : `后台任务 · ${jobs.text}`,
			onClick: onToggleJobs,
			pressed: jobsOpen,
			data: { 'data-jobs-tone': jobs.tone },
			// One 16px box for every tone: the collapsed width is the icon's, and it
			// must not jump 2px when a job fails.
			icon: (
				<span className="flex h-4 w-4 flex-none items-center justify-center">
					{jobs.tone === 'running' ? (
						// The orb's own travel, not a spinner: the same family of motion
						// as the session's activity glyphs. The 20px glyph overhangs the
						// 16px lane by 2px a side, so the collapsed width does not move.
						<Orb
							variant="B2"
							size={20}
							className="-m-[2px] text-sky-700 dark:text-sky-300"
						/>
					) : jobs.tone === 'failed' ? (
						<CircleX className={cn('h-4 w-4', INK_OVERLAY_ERROR)} />
					) : (
						// A touch smaller: a filled check carries more ink than an
						// outlined cross at one size.
						<CircleCheck className={cn('h-3.5 w-3.5', INK_OVERLAY_SUCCESS)} />
					)}
				</span>
			),
			text: (
				<span
					className={cn(
						'flex-none whitespace-nowrap',
						jobs.tone === 'failed' && INK_OVERLAY_ERROR
					)}
				>
					{jobs.text}
				</span>
			),
		});
	}
	if (subagentPill) {
		pills.push({
			key: 'subagents',
			label: '子代理',
			tooltip: subagentsOpen ? '收起子代理' : `子代理 · ${subagentPill.text}`,
			onClick: onToggleSubagents,
			pressed: subagentsOpen,
			// In its own 16px box like the jobs glyph, so every capsule's collapsed
			// width is the same. The orb while a child is out; once all of them
			// ended, the same verdict glyphs the jobs capsule uses.
			icon: (
				<span className="flex h-4 w-4 flex-none items-center justify-center">
					{subagentPill.tone === 'running' ? (
						<Orb
							variant="G2"
							size={24}
							label="子代理"
							// The helix's dots are 2px at this size; the negative margin keeps the
							// 16px box and its collapsed width while the sphere gets room.
							className="-m-1.5 text-violet-700 dark:text-violet-300"
						/>
					) : subagentPill.tone === 'failed' ? (
						<CircleX className={cn('h-4 w-4', INK_OVERLAY_ERROR)} />
					) : (
						<CircleCheck className={cn('h-3.5 w-3.5', INK_OVERLAY_SUCCESS)} />
					)}
				</span>
			),
			data: { 'data-subagents-tone': subagentPill.tone },
			text: (
				<span
					className={cn(
						'flex-none whitespace-nowrap',
						subagentPill.tone === 'failed' && INK_OVERLAY_ERROR
					)}
				>
					{subagentPill.text}
				</span>
			),
		});
	}
	// The arrow yields to whichever pills are up — one rule for the row.
	const anyPill = pills.length > 0;
	const hideScrollToBottom =
		isAtBottom || loading || (view.items.length === 0 && !view.streaming);

	return (
		<ContextMenu>
			<ContextMenuTrigger asChild>
				<div
					ref={streamRootRef}
					onContextMenu={syncSelection}
					className="relative flex min-h-0 w-full flex-1 flex-col bg-white
						select-text"
				>
					{/* The rail's lane stops where the floating composer starts, so the
          strip can never be laid over it. */}
					<ChatTurnRail
						marks={marks}
						activeId={activeMarkId}
						onSelectMark={handleSelectMark}
						loading={loading}
						bottomInset={composerH ?? (bottomPad ? bottomPad - 24 : 0)}
					/>

					<div
						className="stream-scroll"
						data-terminal-scroll
						data-terminal-pinned={isAtBottom}
						ref={scrollRef}
						onScroll={onScroll}
						onWheel={(e) => {
							if (e.ctrlKey || (e.deltaY === 0 && e.deltaX !== 0)) return;
							// A wheel inside a scrollable tool result may never reach
							// the stream. Leave follow mode alone until its own edge.
							if (e.deltaY < 0) {
								for (
									let node = e.target as HTMLElement | null;
									node && node !== e.currentTarget;
									node = node.parentElement
								) {
									if (
										node.scrollTop > 0 &&
										/auto|scroll/.test(getComputedStyle(node).overflowY)
									)
										return;
								}
							}
							noteUserScroll(e.deltaY < 0);
						}}
						onTouchStart={(e) => {
							touchY.current = e.touches[0].clientY;
							noteUserScroll();
						}}
						onTouchMove={(e) => {
							const y = e.touches[0].clientY;
							noteUserScroll(y > touchY.current);
							touchY.current = y;
						}}
						// Middle-click autoscroll is a reader scroll too (keyboard paging
						// is caught at document level — see the SCROLL_KEYS effect).
						onPointerDown={noteMiddleClick}
					>
						{/* pl-11 reserves the rail lane — only once the rail renders
            (content or loading); an empty session keeps symmetric
            padding so the greeting stays centred. */}
						<div
							className={cn(
								`mx-auto flex min-h-full w-full max-w-3xl shrink-0 flex-col
								gap-4 pt-4 pr-4`,
								loading || view.items.length > 0 ? 'pl-11' : 'pl-4'
							)}
						>
							{loading ? (
								// Loading = skeleton INSTEAD of content — the old
								// session's turns must never linger under it.
								<ChatSkeleton />
							) : (
								<>
									{view.items.length === 0 && !view.streaming && (
										<EmptyGreeting
											workspaceName={workspaceName}
											sessionKey={sessionKey}
										/>
									)}

									{hasMore && (
										<div
											role="status"
											aria-label={
												fetching
													? '正在加载更早的消息'
													: '继续上滑加载更早的消息'
											}
											className="text-muted-foreground/60 flex h-6 shrink-0
												items-center justify-center"
										>
											{fetching ? (
												<LoaderCircle
													aria-hidden
													className="size-4 motion-safe:animate-spin"
												/>
											) : (
												<ChevronUp aria-hidden className="size-4" />
											)}
										</div>
									)}
									<HistoryAnchor
										root={scrollRef}
										hidden={hidden}
										start={view.historyStart}
										settle={virtualApi?.settle}
									>
										<VirtualStepContext.Provider value={virtualApi}>
											{visibleTurns.map((turn, turnIdx) => {
												const isLast = turnIdx === visibleTurns.length - 1;
												return (
													<ChatTurn
														key={turn.id}
														windowed={
															visibleTurns.length > MAX_MOUNTED && !isLast
														}
														turn={turn}
														retryable={turnIdx === lastAnswerIdx}
														streaming={view.streaming && isLast}
														scope={sessionKey ?? ''}
														openSteps={openSteps.get(turn.id)}
														onStepOpenChange={onStepOpenChange}
														workspaceRoot={workspaceRoot}
														onOpenWorkspaceFile={onOpenWorkspaceFile}
													/>
												);
											})}
										</VirtualStepContext.Provider>
									</HistoryAnchor>

									{/* The turn clock stays mounted across every activity change. */}
									{view.streaming && (
										<div id="chat-reply-wait">
											<AssistantStatus
												mode="reply"
												activityLabel={stage?.label}
												replyVariant={stage?.variant}
												thinkingText=""
												startedAt={view.turnStartedAt}
											/>
										</div>
									)}

									{/* Dedicated bottom block spacer: guarantees that when scrolled to the bottom,
                the latest message and status indicator are never blocked by the floating composer card */}
									<div
										style={{ height: Math.max(bottomPad, 180) }}
										className="pointer-events-none w-full flex-none select-none"
										aria-hidden="true"
									/>
									<div id="chat-stream-end" ref={endRef} />
								</>
							)}
						</div>
					</div>

					{/* One centered floating row above the composer, two behaviours:
          · with a pill up (the jobs pill, the subagents capsule, the dock
            pill, or several side by side), `width`/`margin` animate — the row
            grows to the right and the pills slide left to make room for the
            arrow, which fades in on the right (an opacity-only swap would leave a
            40px hole beside a centred pill);
          · with no pill, the arrow IS the row, so it keeps its own width and
            only fades, rising out of the composer's edge; a growing margin
            would make a lone button drift in from the right. */}
					<div
						style={{
							bottom: `${(composerH ?? (bottomPad ? bottomPad - 24 : 140)) + 12}px`,
						}}
						className={cn(
							`absolute left-1/2 z-30 flex -translate-x-1/2 items-center
							transition-opacity duration-200 ease-out select-none`,
							// The composer's command panel takes this space — the row fades out
							// rather than being painted through it.
							suppressPills && 'pointer-events-none opacity-0'
						)}
					>
						<PillIsland pills={pills} />
						<div
							className={cn(
								// No `overflow-hidden`: it would clip the round button's shadow.
								// The button fades out as the box collapses, so it never shows
								// outside the reserved space.
								`flex-none transition-[width,margin-left,transform,opacity]
								duration-200 ease-out motion-reduce:transition-none`,
								anyPill
									? // Beside the pill: the slot grows from zero, the pill yields
										// to the right edge it just opened up.
										hideScrollToBottom
										? 'pointer-events-none ml-0 w-0 opacity-0'
										: 'ml-2 w-8 opacity-100'
									: // Alone: the button keeps its width so the row's centre never
										// moves — it only fades, rising from the composer's edge.
										cn(
											'ml-0 w-8',
											hideScrollToBottom
												? 'pointer-events-none translate-y-2 opacity-0'
												: 'translate-y-0 opacity-100'
										)
							)}
						>
							<TooltipSimple content="回到底部" side="top">
								<button
									type="button"
									onClick={scrollToBottom}
									aria-label="回到底部"
									className={cn(
										`hover:text-text-primary flex h-8 w-8 cursor-pointer
										items-center justify-center rounded-full border
										border-[color-mix(in_srgb,var(--husk-n200)_90%,transparent)]
										shadow-[0_2px_8px_rgba(0,0,0,0.08)] transition-transform
										active:scale-95 dark:shadow-[0_2px_8px_rgba(0,0,0,0.35)]`,
										SURFACE_FROSTED,
										SURFACE_FROSTED_HOVER,
										INK_OVERLAY_SECONDARY
									)}
								>
									<ArrowDown className="h-4 w-4" />
								</button>
							</TooltipSimple>
						</div>
					</div>
				</div>
			</ContextMenuTrigger>
			<ContextMenuContent className="min-w-[160px]">
				<ContextMenuItem
					className="cursor-pointer gap-2 text-xs"
					disabled={!hasSelection}
					onClick={() => void copySelection()}
				>
					<Copy className="h-3.5 w-3.5" />
					复制
				</ContextMenuItem>
				<ContextMenuItem
					className="cursor-pointer gap-2 text-xs"
					disabled={!hasSelection}
					onClick={askAboutSelection}
				>
					<TextQuote className="h-3.5 w-3.5" />
					就选中内容提问
				</ContextMenuItem>
				<ContextMenuSeparator />
				<ContextMenuItem
					className="cursor-pointer gap-2 text-xs"
					onClick={() => void pasteToComposer()}
				>
					<FileArrowRight className="h-3.5 w-3.5" />
					粘贴到输入框
				</ContextMenuItem>
			</ContextMenuContent>
		</ContextMenu>
	);
}
