import { memo, useEffect, useState, type ReactNode } from 'react';
import {
	Orb,
	type OrbVariant,
} from '@/features/chat/components/agent-orb/index';
import { Brain, Check, CircleAlert } from '@keyline-icons/react';
import { ActivityChevron } from '../activity-chevron';
import { Button } from '@/components/ui/button';
import {
	Collapsible,
	CollapsibleContent,
	CollapsibleTrigger,
} from '@/components/ui/collapsible';
import { cn } from '@/lib/utils';
import { ReasoningBody } from '@/features/chat/components/chat-stream/reasoning-body';

/** The live modes — i.e. the states the row is actively working in, as
 *  opposed to the settled "思考过程" recap. */
function liveMode(
	mode:
		| 'reply'
		| 'thought'
		| 'thinking'
		| 'tools'
		| 'tools_done'
		| 'compacting'
		| 'compacted'
		| null
): boolean {
	return (
		mode === 'reply' ||
		mode === 'tools' ||
		mode === 'thinking' ||
		mode === 'compacting'
	);
}

/** Duration label — bare seconds under a minute ("20s"), then `m:ss`, and
 *  `h:mm:ss` once an hour in (a stalled tool call can sit there a long while). */
export function formatElapsed(ms: number): string {
	const total = Math.max(0, Math.floor(ms / 1000));
	if (total < 60) return `${total}s`;
	const mins = Math.floor(total / 60);
	const secs = String(total % 60).padStart(2, '0');
	if (mins < 60) return `${mins}:${secs}`;
	return `${Math.floor(mins / 60)}:${String(mins % 60).padStart(2, '0')}:${secs}`;
}

/** How long a status row has spent in its live modes: `banked` totals the
 *  passes that already ended, `since` anchors the one in flight (`null` once
 *  the row settles).
 *
 *  Time is BANKED across passes rather than restarted on each mode flip: some
 *  backends emit reasoning deltas after answer text, which reopens the block
 *  (`applyEvent`) and flips "思考过程" back to "思考中" mid-turn. A clock
 *  anchored per-pass would blink to 0s every time that happens; this one keeps
 *  counting, so the figure only ever grows. */
interface Trace {
	banked: number;
	since: number | null;
}

/** The row's live time so far. */
function traceMs(trace: Trace, now: number): number {
	return trace.banked + (trace.since == null ? 0 : now - trace.since);
}

/** Move a row's clock onto a new mode. Entering a live mode opens a pass;
 *  leaving one banks it. Returns null for a row that was never live — a
 *  thinking block replayed into an already-settled view measured nothing, so
 *  it must render no duration rather than a fake "0s".
 *
 *  Every flip banks the pass it leaves FIRST, including a live → live one: a
 *  mid-turn compaction hands "正在回复" over to "正在压缩上下文", both live, and
 *  the elapsed part of the first must carry into the second. */
function advanceClock(
	prev: Trace | null,
	live: boolean,
	now: number
): Trace | null {
	if (!prev) return live ? { banked: 0, since: now } : null;
	const banked = prev.banked + (prev.since == null ? 0 : now - prev.since);
	if (live) return { banked, since: now };
	if (prev.since == null) return prev;
	return { banked, since: null };
}

/** The ticking `20s` suffix. Owns the 1s re-render so the header's orbs and
 *  label row don't re-render every second. The value is read straight off the
 *  wall clock — a throttled interval in a background webview then can't leave
 *  a drifted figure behind on wake. `live` false = settled row: the duration
 *  stays put and no timer is kept alive. */
const ElapsedLabel = memo(function ElapsedLabel({
	trace,
	live,
}: {
	trace: Trace;
	live: boolean;
}) {
	const [, tick] = useState(0);
	useEffect(() => {
		if (!live) return;
		const id = setInterval(() => tick((n) => n + 1), 1000);
		return () => clearInterval(id);
	}, [live]);
	const ms = traceMs(trace, Date.now());
	// Nothing worth showing during the first second.
	if (ms < 1000) return null;
	return (
		<span
			className="shrink-0 text-xs font-normal whitespace-nowrap text-neutral-400
				tabular-nums"
		>
			{formatElapsed(ms)}
		</span>
	);
});

/** Reasoning body. `memo`'d because the parent re-renders on every stream
 *  event (ChatStream re-renders per delta), and without it every such render
 *  would re-run the whole markdown pipeline over a multi-thousand-char chain
 *  whose text had not changed. Radix passes open/closed state through context,
 *  which bypasses memo, so the collapse animation still works.
 *
 *  Rendered through the same Streamdown pipeline as the answer — reasoning is
 *  markdown too (fenced code, inline code, lists, emphasis); it used to be
 *  `whitespace-pre-wrap` plain text, so those fences showed up literally. */
const ThinkingBody = memo(function ThinkingBody({
	text,
	animating,
}: {
	text: string;
	animating?: boolean;
}) {
	// Keep the same container throughout a stream. Switching from Radix to a
	// plain div at 16k chars remounted the whole markdown tree mid-thought.
	// Radix measures on open/close, not on every delta; disable its height
	// animation for a growing or large body without replacing the subtree.
	const skipAnimation = animating || text.length > HUGE_TRACE_CHARS;
	return (
		<CollapsibleContent
			className={cn(
				skipAnimation &&
					'data-[state=closed]:animate-none data-[state=open]:animate-none'
			)}
		>
			<ReasoningBody text={text} animating={animating} />
		</CollapsibleContent>
	);
});

/** Large settled traces also skip the height animation when expanded. */
const HUGE_TRACE_CHARS = 16_000;

function thinkingPreview(text: string): string {
	const trimmed = text.trimEnd();
	const line = trimmed.slice(trimmed.lastIndexOf('\n') + 1).trim();
	const prefix = line
		.slice(0, 512)
		.replace(/^\s*(?:[#>*+-]+|\d+[.)、])\s*/, '')
		.replace(/[`*_]+/g, '');
	return line.length > 512 ? prefix + '…' : prefix;
}

export function AssistantStatus({
	mode,
	thinkingText,
	startedAt,
	elapsedMs,
	doneLabel,
	activityLabel,
	replyVariant,
	failed,
	nested,
	preview,
	children,
	open: controlledOpen,
	onOpenChange,
}: {
	mode:
		| 'reply'
		| 'thought'
		| 'thinking'
		| 'tools'
		| 'tools_done'
		| 'compacting'
		| 'compacted'
		| null;
	thinkingText: string;
	/** Epoch ms when this phase ACTUALLY began — the thinking/tool item's own
	 *  start stamp (or the turn's for the reply-wait row). Anchoring the clock
	 *  here rather than on mount means a session switch / remount keeps the
	 *  elapsed figure instead of restarting it at 0. Falls back to mount time
	 *  when the caller has no stamp (e.g. a replayed item). */
	startedAt?: number;
	/** Settled span for a replayed row — `trace` stays null for a row that was
	 *  never live this session, so the persisted `20s` renders statically. */
	elapsedMs?: number;
	/** Settled-mode label override — the tools row becomes "N 次工具调用"
	 *  (count from the caller), exactly like "思考过程" carries the thinking
	 *  phase's name. */
	doneLabel?: string;
	activityLabel?: string;
	replyVariant?: OrbVariant;
	failed?: boolean;
	nested?: boolean;
	/** Current operation shown on the collapsed row; thinking defaults to its
	 *  latest non-empty line. */
	preview?: string;
	/** Collapsible body for non-thinking rows — the tools row mounts its chip
	 *  list here so the status row IS the collapse toggle, one-to-one with
	 *  the thinking row's expand-to-trace pattern. */
	children?: ReactNode;
	open?: boolean;
	onOpenChange?: (open: boolean) => void;
}) {
	// Collapsed by default in EVERY mode — the header row alone carries the
	// state; reasoning body expands on explicit click. Previously the body
	// auto-opened while streaming, which pushed the answer down the viewport.
	const [localOpen, setLocalOpen] = useState(false);
	const open = controlledOpen ?? localOpen;
	// Live time for the row's header. A row that MOUNTS settled (a thinking
	// block replayed from history, or one already finished when the turn
	// scrolled into view) starts with no clock at all — nothing was measured,
	// so nothing is shown.
	const [trace, setTrace] = useState<Trace | null>(() =>
		liveMode(mode) ? { banked: 0, since: startedAt ?? Date.now() } : null
	);
	const [seenMode, setSeenMode] = useState(mode);
	if (mode !== seenMode) {
		setSeenMode(mode);
		// Read the clock OUT of the updater: React may invoke it twice
		// (StrictMode), and both passes must agree on the timestamp.
		const now = Date.now();
		setTrace((prev) => advanceClock(prev, liveMode(mode), now));
	}

	// Hooks must stay above the null-mode bail-out, so the mode-derived flag is
	// computed here rather than next to the label below.
	const live = liveMode(mode);
	if (!mode) return null;
	if (mode === 'compacted' && children == null) {
		return (
			<div
				role="status"
				className="text-text-secondary my-1 flex h-7 items-center gap-1.5 px-1.5
					text-xs font-medium"
			>
				<span className="flex h-5 w-5 shrink-0 items-center justify-center">
					<Check aria-hidden="true" className="h-3.5 w-3.5" />
				</span>
				上下文已压缩
			</div>
		);
	}

	const label =
		activityLabel ??
		(mode === 'compacted'
			? '上下文已压缩'
			: mode === 'reply'
				? '正在回复'
				: mode === 'tools'
					? '正在调用工具'
					: mode === 'compacting'
						? '正在压缩上下文'
						: mode === 'thinking'
							? '思考中'
							: mode === 'tools_done'
								? (doneLabel ?? '工具调用')
								: '思考过程');
	const canToggle = Boolean(thinkingText) || children != null;
	const previewText = (
		mode === 'thinking'
			? thinkingPreview(preview ?? thinkingText)
			: (preview ?? thinkingPreview(thinkingText))
	)
		.replace(/\s+/g, ' ')
		.trim();
	const showPreview =
		(!open || (live && !nested) || failed) && Boolean(previewText);
	/** Pinned while expanded — see the capsule note below. */
	const pinned = open && canToggle && !nested;

	return (
		<Collapsible
			open={open}
			onOpenChange={canToggle ? (onOpenChange ?? setLocalOpen) : undefined}
			className={cn('w-full min-w-0 select-none', !nested && 'my-1')}
		>
			<div
				className={cn(
					'max-w-full min-w-0',
					pinned && 'sticky top-0 z-10 w-fit'
				)}
			>
				<CollapsibleTrigger asChild>
					<Button
						variant="ghost"
						size="sm"
						aria-expanded={canToggle ? open : undefined}
						className={cn(
							`h-7 w-fit max-w-full min-w-0 justify-start gap-2 px-1.5
							text-[13px] font-normal text-neutral-500 hover:bg-transparent
							hover:text-neutral-700 disabled:opacity-100`,
							pinned && [
								`rounded-full
								bg-[color-mix(in_srgb,var(--husk-white)_96%,transparent)]
								shadow-[0_1px_3px_rgba(0,0,0,0.08),0_4px_12px_-2px_rgba(0,0,0,0.14)]
								ring-1 ring-[var(--husk-subtle-border)]
								hover:bg-[var(--husk-white)]
								dark:bg-[color-mix(in_srgb,var(--husk-hover)_96%,transparent)]
								dark:shadow-[0_1px_3px_rgba(0,0,0,0.3),0_4px_12px_-2px_rgba(0,0,0,0.45)]
								dark:hover:bg-[var(--husk-active)]`,
							],
							live && canToggle && 'text-neutral-700',
							mode === 'compacted' && 'text-text-secondary text-xs font-medium'
						)}
						disabled={!canToggle}
					>
						<span
							aria-hidden={!live}
							className="flex size-4 shrink-0 items-center justify-center"
						>
							{live ? (
								<Orb
									label={label}
									variant={
										mode === 'reply'
											? (replyVariant ?? 'B3')
											: mode === 'thinking'
												? 'S1'
												: mode === 'tools'
													? 'C1'
													: 'S2'
									}
									size={14}
									className="text-neutral-700"
								/>
							) : failed ? (
								<CircleAlert
									className="size-3.5 text-amber-600 dark:text-amber-400"
								/>
							) : mode === 'thought' ? (
								<Brain className="size-3.5" strokeWidth={1.6} />
							) : (
								<Check className="size-3.5" />
							)}
						</span>
						<span aria-hidden={live} className="max-w-full shrink-0 truncate">
							{label}
						</span>
						{showPreview && (
							<span
								className={cn(
									'min-w-0 truncate text-left text-neutral-500',
									failed && 'text-amber-700 dark:text-amber-400'
								)}
							>
								{previewText}
							</span>
						)}
						{(!live || !canToggle) &&
							(trace ? (
								<ElapsedLabel trace={trace} live={live} />
							) : elapsedMs != null && elapsedMs >= 1000 ? (
								<span
									className="shrink-0 text-xs whitespace-nowrap text-neutral-400
										tabular-nums"
								>
									{formatElapsed(elapsedMs)}
								</span>
							) : null)}
						{canToggle && <ActivityChevron open={open} />}
					</Button>
				</CollapsibleTrigger>
			</div>
			{thinkingText ? (
				// `thinking` = the reasoning is still arriving → the streaming
				// highlighter, same as the answer text uses.
				<ThinkingBody text={thinkingText} animating={mode === 'thinking'} />
			) : /* Non-thinking body (the tools row's chip list) — same Radix
			 *  collapsible animation as the thinking trace: the content measures
			 *  once and plays `animate-collapsible-*`, and unmounts when closed. */
			children != null ? (
				<CollapsibleContent>
					<div className="ml-1 flex min-w-0 flex-col gap-1 pt-1">
						{children}
					</div>
				</CollapsibleContent>
			) : null}
		</Collapsible>
	);
}
