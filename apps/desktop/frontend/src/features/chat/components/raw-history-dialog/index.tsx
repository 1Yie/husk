// Raw history viewer — opens from the title-bar chart icon. A run inspector:
// segmented view switch, search, page summary, interactive timeline strip, and
// round-grouped or flat event rows with lazy JSON syntax highlighting.
import {
	memo,
	useCallback,
	useEffect,
	useMemo,
	useRef,
	useState,
} from 'react';
import {
	Dialog,
	DialogContent,
	DialogHeader,
	DialogTitle,
} from '@/components/ui/dialog';
import {
	Check,
	ChevronLeft,
	ChevronRight,
	ChevronsDownUp,
	ChevronsUpDown,
	Copy,
	RefreshCw,
	Search,
	TriangleAlert,
	X,
} from '@keyline-icons/react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { ScrollBody } from '@/components/ui/scroll-edges';
import { Input } from '@/components/ui/input';
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { TooltipSimple } from '@/components/ui/tooltip';
import { Skeleton } from '@/components/ui/skeleton';
import { highlightCodeToHtml } from '@/lib/syntax-highlight';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';
import { opensUserTurn } from '@/features/chat/hooks/view-from-history';
import type { ChatMessage } from '@/types';
import { toast } from '@/lib/toast';
import { readRawHistoryJson, useRawHistory } from './use-raw-history';

type View = 'time' | 'round' | 'tool';

/** Role → the coloured tag and the lane it draws on the timeline. */
const ROLE = {
	system: {
		label: '上下文',
		tag: 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300',
		bar: 'bg-emerald-500',
	},
	user: {
		label: '用户',
		tag: 'bg-sky-500/15 text-sky-700 dark:text-sky-300',
		bar: 'bg-sky-500',
	},
	assistant: {
		label: '助手',
		tag: 'bg-violet-500/15 text-violet-700 dark:text-violet-300',
		bar: 'bg-violet-500',
	},
	tool: {
		label: '工具',
		tag: 'bg-amber-500/15 text-amber-700 dark:text-amber-300',
		bar: 'bg-amber-500',
	},
} as const;

type Role = keyof typeof ROLE;

const NOTICE_LABEL: Partial<Record<NonNullable<ChatMessage['notice']>, string>> =
	{
		error: '错误',
		compacted: '压缩',
		compacted_memory: '压缩摘要',
		steer: '插话',
		plan: '方案',
		host: '宿主',
		hidden: '隐藏',
	};

const roleOf = (m: ChatMessage): Role =>
	m.role in ROLE ? (m.role as Role) : 'system';

export interface IndexedMessage {
	m: ChatMessage;
	at: number;
}

/** One conversation round: opens at a user message, holds the rest until the
 * next one. Messages before the first user turn form round 0 (initial context). */
export interface Round {
	index: number;
	items: IndexedMessage[];
}

export function groupRounds(
	messages: ChatMessage[],
	start: number,
	turnOffset: number
): Round[] {
	const rounds: Round[] = [{ index: turnOffset, items: [] }];
	let turn = turnOffset;
	messages.forEach((m, at) => {
		// Match the store's turn index: hidden rows and steers do not start a turn.
		if (opensUserTurn(m)) {
			turn += 1;
			if (rounds[rounds.length - 1].items.length > 0)
				rounds.push({ index: turn, items: [] });
			else rounds[rounds.length - 1].index = turn;
		}
		rounds[rounds.length - 1].items.push({ m, at: start + at });
	});
	return rounds.filter((r) => r.items.length > 0);
}

function preview(m: ChatMessage): string {
	if (m.tool_calls?.length) {
		let text = '';
		for (const call of m.tool_calls) {
			text += `${call.function.name} ${call.function.arguments.slice(0, 280)}  `;
			if (text.length >= 280) break;
		}
		return text.trim().slice(0, 280);
	}
	const body = (m.content ?? '')
		.slice(0, 560)
		.replace(/\s+/g, ' ')
		.trim();
	if (body) return body.slice(0, 280);
	if (m.reasoning) {
		return m.reasoning.slice(0, 560).replace(/\s+/g, ' ').trim().slice(0, 280);
	}
	return '';
}

function fmtDuration(ms?: number | null): string {
	if (!ms || ms <= 0) return '';
	if (ms < 1000) return `${Math.round(ms)}ms`;
	if (ms < 60_000) return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)}s`;
	const mins = Math.floor(ms / 60_000);
	const secs = Math.round((ms % 60_000) / 1000);
	return secs > 0 ? `${mins}m ${secs}s` : `${mins}m`;
}

function matchesQuery(
	m: ChatMessage,
	q: string,
	toolName?: string
): boolean {
	if (!q) return true;
	if (toolName && toolName.toLowerCase().includes(q)) return true;
	if (m.tool_call_id?.toLowerCase().includes(q)) return true;
	if (m.notice?.toLowerCase().includes(q)) return true;
	if ((m.content ?? '').toLowerCase().includes(q)) return true;
	if (m.reasoning?.toLowerCase().includes(q)) return true;
	if (
		m.tool_calls?.some(
			(c) =>
				c.function.name.toLowerCase().includes(q) ||
				c.function.arguments.toLowerCase().includes(q) ||
				c.id.toLowerCase().includes(q)
		)
	) {
		return true;
	}
	return preview(m).toLowerCase().includes(q);
}

const LANES: { role: Role; name: string }[] = [
	{ role: 'system', name: ROLE.system.label },
	{ role: 'user', name: ROLE.user.label },
	{ role: 'assistant', name: ROLE.assistant.label },
	{ role: 'tool', name: ROLE.tool.label },
];

function Timeline({
	items,
	toolNames,
	onSelect,
}: {
	items: IndexedMessage[];
	toolNames: Map<string, string>;
	onSelect: (at: number) => void;
}) {
	const stamped = items.filter((item) => item.m.ts && item.m.ts > 0);
	const t0 = stamped.length
		? Math.min(...stamped.map((item) => item.m.ts!))
		: 0;
	const t1 = stamped.length
		? Math.max(
				...stamped.map(
					(item) => item.m.ts! + Math.max(0, item.m.duration_ms ?? 0)
				)
			)
		: 0;
	const realSpan = t1 - t0;
	const hasTimeAxis = stamped.length >= 2 && realSpan > 0;
	const n = items.length || 1;

	const blocks: Record<
		Role,
		{
			at: number;
			m: ChatMessage;
			left: number;
			width: number;
			toolName?: string;
		}[]
	> = {
		system: [],
		user: [],
		assistant: [],
		tool: [],
	};

	let lastKnownLeft = 0;
	items.forEach(({ m, at }, idx) => {
		let left: number;
		let rawWidth: number;
		if (hasTimeAxis) {
			if (m.ts && m.ts > 0) {
				left = ((m.ts - t0) / realSpan) * 100;
				lastKnownLeft = left;
			} else {
				left = lastKnownLeft;
			}
			const dur = Math.max(0, m.duration_ms ?? 0);
			rawWidth = dur > 0 ? (dur / realSpan) * 100 : 0.9;
		} else {
			left = (idx / n) * 100;
			rawWidth = Math.max(100 / n - 0.5, 1.2);
		}
		const clampedLeft = Math.min(Math.max(0, left), 99);
		const clampedWidth = Math.min(
			Math.max(rawWidth, 0.9),
			Math.max(0.9, 100 - clampedLeft)
		);
		const toolName = m.tool_call_id ? toolNames.get(m.tool_call_id) : undefined;
		blocks[roleOf(m)].push({
			at,
			m,
			left: clampedLeft,
			width: clampedWidth,
			toolName,
		});
	});

	const ticks = [0, 25, 50, 75, 100];
	return (
		<div
			className="border-hairline flex-none border-b bg-[var(--husk-n50)] px-4
				pt-2.5 pb-3 dark:bg-[var(--husk-subtle-surface)]"
		>
			{/* Time axis */}
			<div
				className="text-text-muted ml-16 flex justify-between pb-1.5 font-mono
					text-[10px] tabular-nums"
			>
				{ticks.map((t) => (
					<span key={t}>
						{hasTimeAxis
							? t === 0
								? '0'
								: fmtDuration((realSpan * t) / 100) || '0'
							: `${t}%`}
					</span>
				))}
			</div>
			<div className="flex flex-col gap-1.5">
				{LANES.map(({ role, name }) => (
					<div key={role} className="flex items-center gap-2">
						<span className="text-text-muted w-14 flex-none text-right text-[11px]">
							{name}
						</span>
						<div
							className="relative h-4 min-w-0 flex-1 overflow-hidden rounded-sm
								bg-[color-mix(in_srgb,var(--husk-fg)_6%,transparent)]"
						>
							{ticks.slice(1, -1).map((t) => (
								<span
									key={t}
									className="pointer-events-none absolute top-0 h-full w-px
										bg-[color-mix(in_srgb,var(--husk-fg)_8%,transparent)]"
									style={{ left: `${t}%` }}
								/>
							))}
							{blocks[role].map((b) => {
								const isErr = Boolean(b.m.is_error || b.m.notice === 'error');
								return (
									<TooltipSimple
										key={b.at}
										content={
											<span className="flex flex-col gap-0.5">
												<span className="font-medium">
													#{b.at} · {ROLE[role].label}
													{b.toolName ? ` · ${b.toolName}` : ''}
													{isErr ? ' · 失败' : ''}
													{fmtDuration(b.m.duration_ms) &&
														` · ${fmtDuration(b.m.duration_ms)}`}
												</span>
												<span className="max-w-[260px] truncate opacity-80">
													{preview(b.m) || '（无内容）'}
												</span>
											</span>
										}
									>
										<button
											type="button"
											aria-label={`定位到第 ${b.at} 条 ${ROLE[role].label}`}
											onClick={() => onSelect(b.at)}
											className={cn(
												`absolute top-0.5 bottom-0.5 cursor-pointer rounded-[3px]
												transition-opacity hover:opacity-100 focus-visible:opacity-100
												focus-visible:outline-none`,
												isErr ? 'bg-error opacity-95' : cn(ROLE[role].bar, 'opacity-80')
											)}
											style={{ left: `${b.left}%`, width: `${b.width}%` }}
										/>
									</TooltipSimple>
								);
							})}
						</div>
					</div>
				))}
			</div>
		</div>
	);
}

/** The first page's rows stand in as placeholders with `EventRow`'s own
 *  geometry — index lane, role badge, one-line preview, trailing slot — so the
 *  real rows land where the blocks were instead of the list jumping, and the
 *  reader sees the shape of what is coming rather than a lone sentence. */
function TraceSkeleton({ rows = 8 }: { rows?: number }) {
	const previews = [
		'w-3/5',
		'w-4/5',
		'w-2/5',
		'w-3/4',
		'w-1/2',
		'w-2/3',
		'w-5/6',
		'w-1/3',
	];
	return (
		<div aria-hidden="true" className="animate-pulse">
			{Array.from({ length: rows }, (_, i) => (
				<div
					key={i}
					className="border-hairline flex min-h-9 items-center gap-3 border-b
						px-4 py-1.5 last:border-b-0"
				>
					<Skeleton className="h-2.5 w-5 flex-none" />
					<Skeleton className="h-5 w-12 flex-none rounded-sm" />
					<span className="flex min-w-0 flex-1">
						<Skeleton className={cn('h-3', previews[i % previews.length])} />
					</span>
					<Skeleton className="h-2.5 w-6 flex-none" />
				</div>
			))}
		</div>
	);
}

const EventRow = memo(function EventRow({
	m,
	at,
	open,
	highlighted,
	toolName,
	durationShare,
	onToggle,
}: {
	m: ChatMessage;
	at: number;
	open: boolean;
	highlighted?: boolean;
	toolName?: string;
	durationShare?: number;
	onToggle: () => void;
}) {
	const role = roleOf(m);
	const [copied, setCopied] = useState(false);
	const copyTimer = useRef<number | undefined>(undefined);
	useEffect(
		() => () => {
			if (copyTimer.current !== undefined) window.clearTimeout(copyTimer.current);
		},
		[]
	);

	// Stringify only when expanded — keeps the initial list cheap.
	const json = useMemo(
		() => (open ? JSON.stringify(m, null, 2) : ''),
		[open, m]
	);
	const html = useMemo(
		() => (open ? highlightCodeToHtml(json, 'json') : ''),
		[open, json]
	);

	const copyOne = async () => {
		try {
			await navigator.clipboard.writeText(JSON.stringify(m, null, 2));
			setCopied(true);
			if (copyTimer.current !== undefined) window.clearTimeout(copyTimer.current);
			copyTimer.current = window.setTimeout(() => setCopied(false), 1200);
		} catch {
			toast.error('复制失败');
		}
	};

	const dur = fmtDuration(m.duration_ms);
	const isError = Boolean(m.is_error || m.notice === 'error');
	const noticeTag =
		m.notice && m.notice !== 'error' ? NOTICE_LABEL[m.notice] : undefined;
	const callCount = m.tool_calls?.length ?? 0;
	const singleCallName =
		callCount === 1 ? m.tool_calls![0].function.name : undefined;

	return (
		<div
			data-trace-row={at}
			className={cn(
				'border-hairline border-b transition-colors last:border-b-0',
				highlighted && 'bg-[color-mix(in_srgb,var(--husk-accent)_8%,transparent)]'
			)}
		>
			<div
				className="group flex min-h-9 w-full items-center gap-1.5 px-4 py-1
					transition-colors
					hover:bg-[color-mix(in_srgb,var(--husk-hover)_60%,transparent)]"
			>
				<button
					type="button"
					aria-expanded={open}
					onClick={onToggle}
					className={cn(
						`flex min-h-7 min-w-0 flex-1 cursor-pointer items-center gap-2.5
						rounded-sm text-left`,
						FOCUS_RING
					)}
				>
					<span
						className="text-text-muted w-7 flex-none text-right font-mono
							text-[10.5px] tabular-nums"
					>
						{at}
					</span>
					<Badge
						variant="secondary"
						className={cn(
							`h-5 w-12 flex-none justify-center rounded-sm px-0 text-[11px]
							font-medium`,
							ROLE[role].tag
						)}
					>
						{ROLE[role].label}
					</Badge>
					{isError && (
						<span
							className="text-error inline-flex flex-none items-center gap-0.5
								rounded-sm bg-red-500/10 px-1.5 py-0.5 text-[10.5px]
								leading-none font-medium"
						>
							<TriangleAlert className="h-3 w-3" aria-hidden="true" />
							失败
						</span>
					)}
					{toolName && (
						<span
							className="border-hairline text-text-secondary max-w-[120px]
								flex-none truncate rounded-sm border bg-[var(--husk-n100)]
								px-1.5 py-0.5 font-mono text-[10.5px] leading-none
								dark:bg-[var(--husk-card)]"
							title={toolName}
						>
							{toolName}
						</span>
					)}
					{!toolName && callCount > 0 && (
						<span
							className="border-hairline text-text-secondary max-w-[120px]
								flex-none truncate rounded-sm border bg-[var(--husk-n100)]
								px-1.5 py-0.5 font-mono text-[10.5px] leading-none
								dark:bg-[var(--husk-card)]"
						>
							{singleCallName ?? `${callCount} 个调用`}
						</span>
					)}
					{noticeTag && (
						<span
							className="text-text-muted flex-none rounded-sm
								bg-[var(--husk-n100)] px-1.5 py-0.5 text-[10.5px] leading-none
								dark:bg-[var(--husk-card)]"
						>
							{noticeTag}
						</span>
					)}
					{m.reasoning && (
						<span
							className="text-text-muted flex-none rounded-sm
								bg-[var(--husk-n100)] px-1.5 py-0.5 text-[10.5px] leading-none
								dark:bg-[var(--husk-card)]"
						>
							思考
						</span>
					)}
					<span
						className="text-text-primary min-w-0 flex-1 truncate font-mono
							text-[12px]"
					>
						{preview(m) || (
							<span className="text-text-muted italic">（无文本内容）</span>
						)}
					</span>
					{dur && (
						<span className="flex flex-none items-center gap-1.5">
							{durationShare !== undefined && durationShare > 0 && (
								<span
									aria-hidden="true"
									className="hidden h-1.5 w-14 overflow-hidden rounded-full
										bg-[color-mix(in_srgb,var(--husk-fg)_10%,transparent)]
										sm:block"
								>
									<span
										className={cn(
											'block h-full rounded-full',
											isError ? 'bg-error' : ROLE[role].bar
										)}
										style={{ width: `${Math.max(6, Math.round(durationShare * 100))}%` }}
									/>
								</span>
							)}
							<span
								className="text-text-muted min-w-[3.2rem] text-right font-mono
									text-[11px] tabular-nums"
							>
								{dur}
							</span>
						</span>
					)}
					<ChevronRight
						className={cn(
							'text-text-muted h-3.5 w-3.5 flex-none transition-transform',
							open && 'rotate-90'
						)}
						aria-hidden="true"
					/>
				</button>
				<Button
					variant="ghost"
					size="icon-sm"
					onClick={() => void copyOne()}
					aria-label="复制此条 JSON"
					title="复制此条 JSON"
					className={cn(
						`h-6 w-6 flex-none transition-opacity
						group-focus-within:opacity-100 group-hover:opacity-100
						[@media(hover:none)]:opacity-100`,
						copied ? 'opacity-100' : 'opacity-0'
					)}
				>
					{copied ? (
						<Check className="h-3 w-3 text-emerald-500" />
					) : (
						<Copy className="h-3 w-3" />
					)}
				</Button>
			</div>
			{open && (
				<div
					className="border-hairline mx-4 mb-2.5 max-h-[360px] overflow-auto
						rounded-md border bg-[var(--husk-n50)]
						dark:bg-[var(--husk-subtle-surface)]"
				>
					<pre
						className="text-text-primary p-3 font-mono text-[11.5px]
							leading-relaxed whitespace-pre select-text"
						dangerouslySetInnerHTML={{ __html: html }}
					/>
				</div>
			)}
		</div>
	);
});

export function RawHistoryDialog({
	open,
	onOpenChange,
	sessionId,
	workspaceRoot,
}: {
	open: boolean;
	onOpenChange: (v: boolean) => void;
	sessionId: number | null;
	workspaceRoot: string;
}) {
	const raw = useRawHistory(open, sessionId, workspaceRoot);
	const { page, loading, error } = raw;
	const messages = page?.history ?? null;
	const [copying, setCopying] = useState(false);
	const [copyProgress, setCopyProgress] = useState('');
	const copyAbort = useRef<AbortController | null>(null);
	const copiedAllTimer = useRef<number | undefined>(undefined);
	const bodyHostRef = useRef<HTMLDivElement>(null);
	const highlightTimer = useRef<number | undefined>(undefined);

	const [view, setView] = useState<View>('round');
	const [query, setQuery] = useState('');
	const [expanded, setExpanded] = useState<Set<number>>(() => new Set());
	const [highlighted, setHighlighted] = useState<number | null>(null);
	const [copiedAll, setCopiedAll] = useState(false);

	// Cancel in-flight full copy and reset per-session UI state on session switch.
	useEffect(() => {
		copyAbort.current?.abort();
		copyAbort.current = null;
		setExpanded(new Set());
		setHighlighted(null);
	}, [sessionId, workspaceRoot]);

	useEffect(
		() => () => {
			copyAbort.current?.abort();
			if (copiedAllTimer.current !== undefined)
				window.clearTimeout(copiedAllTimer.current);
			if (highlightTimer.current !== undefined)
				window.clearTimeout(highlightTimer.current);
		},
		[]
	);

	// Scroll list back to top whenever changing page or switching view.
	useEffect(() => {
		const scroller = bodyHostRef.current?.querySelector<HTMLElement>(
			'.overflow-y-auto'
		);
		if (scroller) scroller.scrollTop = 0;
	}, [page?.history_start, page?.history_end, view]);

	const handleOpenChange = (next: boolean) => {
		if (!next) {
			copyAbort.current?.abort();
			copyAbort.current = null;
			setView('round');
			setQuery('');
			setExpanded(new Set());
			setHighlighted(null);
			setCopiedAll(false);
		}
		onOpenChange(next);
	};

	const copyAll = async () => {
		if (sessionId === null || copying) return;
		const ctrl = new AbortController();
		copyAbort.current = ctrl;
		setCopying(true);
		try {
			const json = await readRawHistoryJson(
				sessionId,
				workspaceRoot,
				ctrl.signal,
				(read, total) => setCopyProgress(`${read}/${total}`)
			);
			if (ctrl.signal.aborted) return;
			await navigator.clipboard.writeText(json);
			setCopiedAll(true);
			if (copiedAllTimer.current !== undefined)
				window.clearTimeout(copiedAllTimer.current);
			copiedAllTimer.current = window.setTimeout(
				() => setCopiedAll(false),
				1500
			);
		} catch (e) {
			if (!ctrl.signal.aborted) toast.error(String(e));
		} finally {
			if (copyAbort.current === ctrl) copyAbort.current = null;
			setCopying(false);
			setCopyProgress('');
		}
	};

	const start = page?.history_start ?? 0;

	const indexed = useMemo<IndexedMessage[]>(
		() => (messages ? messages.map((m, i) => ({ m, at: start + i })) : []),
		[messages, start]
	);

	// Map `tool_call_id` → function name within this page so `tool` result rows
	// display which tool produced them without expanding JSON.
	const toolNames = useMemo(() => {
		const map = new Map<string, string>();
		for (const { m } of indexed) {
			for (const call of m.tool_calls ?? []) {
				if (call.id && call.function?.name) {
					map.set(call.id, call.function.name);
				}
			}
		}
		return map;
	}, [indexed]);

	const rounds = useMemo(
		() =>
			messages
				? groupRounds(messages, start, page?.turn_offset ?? 0)
				: [],
		[messages, start, page?.turn_offset]
	);

	const q = query.trim().toLowerCase();

	const filterItems = useCallback(
		(items: IndexedMessage[]) =>
			items.filter(({ m }) => {
				if (view === 'tool' && m.role !== 'tool' && !m.tool_calls?.length) {
					return false;
				}
				const toolName = m.tool_call_id
					? toolNames.get(m.tool_call_id)
					: undefined;
				return matchesQuery(m, q, toolName);
			}),
		[view, q, toolNames]
	);

	const visibleFlat = useMemo(() => filterItems(indexed), [filterItems, indexed]);
	const visibleRounds = useMemo(
		() =>
			rounds
				.map((r) => ({ ...r, items: filterItems(r.items) }))
				.filter((r) => r.items.length > 0),
		[rounds, filterItems]
	);

	const pageStats = useMemo(() => {
		let calls = 0;
		let failed = 0;
		let maxDuration = 0;
		let totalDuration = 0;
		for (const { m } of indexed) {
			calls += m.tool_calls?.length ?? 0;
			if (m.is_error || m.notice === 'error') failed += 1;
			if (m.duration_ms && m.duration_ms > 0) {
				totalDuration += m.duration_ms;
				if (m.duration_ms > maxDuration) maxDuration = m.duration_ms;
			}
		}
		return { calls, failed, maxDuration, totalDuration };
	}, [indexed]);

	const toggle = useCallback(
		(at: number) =>
			setExpanded((s) => {
				const next = new Set(s);
				if (next.has(at)) next.delete(at);
				else next.add(at);
				return next;
			}),
		[]
	);

	const jumpToRow = useCallback((at: number) => {
		setExpanded((s) => {
			if (s.has(at)) return s;
			const next = new Set(s);
			next.add(at);
			return next;
		});
		setHighlighted(at);
		if (highlightTimer.current !== undefined)
			window.clearTimeout(highlightTimer.current);
		highlightTimer.current = window.setTimeout(() => setHighlighted(null), 1600);
		requestAnimationFrame(() => {
			bodyHostRef.current
				?.querySelector<HTMLElement>(`[data-trace-row="${at}"]`)
				?.scrollIntoView({ block: 'center', behavior: 'smooth' });
		});
	}, []);

	const allVisibleExpanded =
		visibleFlat.length > 0 && visibleFlat.every(({ at }) => expanded.has(at));

	const toggleAllVisible = () => {
		setExpanded((prev) => {
			const next = new Set(prev);
			if (allVisibleExpanded) {
				for (const { at } of visibleFlat) next.delete(at);
			} else {
				for (const { at } of visibleFlat) next.add(at);
			}
			return next;
		});
	};

	const segments: { value: View; label: string }[] = [
		{ value: 'round', label: '轮次' },
		{ value: 'time', label: '时长' },
		{ value: 'tool', label: '调用' },
	];

	const rangeLabel = page
		? page.history_total === 0
			? '0 / 0'
			: `${page.history_start + 1}–${page.history_end} / ${page.history_total}`
		: null;

	return (
		<Dialog open={open} onOpenChange={handleOpenChange}>
			<DialogContent
				className="flex h-[82vh] max-w-4xl flex-col gap-0 overflow-hidden p-0"
			>
				<DialogHeader className="border-hairline flex-none border-b px-4 pt-3.5 pb-3">
					<div className="flex items-center justify-between gap-3 pr-8">
						<div className="flex min-w-0 items-center gap-2">
							<DialogTitle className="text-text-primary flex-none text-[13.5px] font-semibold">
								执行轨迹
							</DialogTitle>
							{rangeLabel && (
								<Badge
									variant="secondary"
									className="text-text-secondary h-5 flex-none rounded-sm px-1.5
										font-mono text-[11px] leading-none font-normal tabular-nums"
								>
									{rangeLabel}
								</Badge>
							)}
							{page && (
								<span className="text-text-muted flex flex-none items-center gap-0.5">
									<TooltipSimple content="更早一页">
										<Button
											variant="ghost"
											size="icon-sm"
											aria-label="更早一页"
											className="h-6 w-6 rounded-sm"
											onClick={raw.older}
											disabled={loading || page.history_start === 0}
										>
											<ChevronLeft className="h-3.5 w-3.5" />
										</Button>
									</TooltipSimple>
									<TooltipSimple content="更新一页">
										<Button
											variant="ghost"
											size="icon-sm"
											aria-label="更新一页"
											className="h-6 w-6 rounded-sm"
											onClick={raw.newer}
											disabled={
												loading || page.history_end >= page.history_total
											}
										>
											<ChevronRight className="h-3.5 w-3.5" />
										</Button>
									</TooltipSimple>
									<TooltipSimple content="刷新到最新">
										<Button
											variant="ghost"
											size="icon-sm"
											aria-label="刷新到最新"
											className="h-6 w-6 rounded-sm"
											onClick={raw.latest}
											disabled={loading}
										>
											<RefreshCw className="h-3.5 w-3.5" />
										</Button>
									</TooltipSimple>
								</span>
							)}
						</div>
						<Button
							variant="ghost"
							size="sm"
							onClick={() => void copyAll()}
							disabled={sessionId === null || copying}
							className="text-text-secondary hover:text-text-primary h-7
								flex-none gap-1.5 rounded-sm px-2 text-[11.5px] font-normal"
						>
							{copying ? (
								<>
									<RefreshCw className="h-3.5 w-3.5 animate-spin" />
									复制中 {copyProgress}
								</>
							) : copiedAll ? (
								<>
									<Check className="h-3.5 w-3.5 text-emerald-500" />
									已复制
								</>
							) : (
								<>
									<Copy className="h-3.5 w-3.5" />
									复制全部 JSON
								</>
							)}
						</Button>
					</div>

					<div className="mt-2.5 flex flex-wrap items-center gap-2.5">
						<Tabs value={view} onValueChange={(v) => setView(v as View)}>
							<TabsList className="h-8">
								{segments.map((s) => (
									<TabsTrigger
										key={s.value}
										value={s.value}
										className="px-3 text-[12px]"
									>
										{s.label}
									</TabsTrigger>
								))}
							</TabsList>
						</Tabs>

						{messages && messages.length > 0 && (
							<div
								className="text-text-muted hidden items-center gap-2 font-mono
									text-[11px] tabular-nums sm:flex"
							>
								<span>{pageStats.calls} 次调用</span>
								{pageStats.failed > 0 && (
									<span className="text-error font-medium">
										· {pageStats.failed} 失败
									</span>
								)}
								{pageStats.totalDuration > 0 && (
									<span>· 累计 {fmtDuration(pageStats.totalDuration)}</span>
								)}
							</div>
						)}

						<div className="ml-auto flex items-center gap-1.5">
							{visibleFlat.length > 0 && (
								<TooltipSimple
									content={allVisibleExpanded ? '全部收起' : '全部展开'}
								>
									<Button
										variant="ghost"
										size="icon-sm"
										aria-label={allVisibleExpanded ? '全部收起' : '全部展开'}
										onClick={toggleAllVisible}
										className="text-text-muted hover:text-text-primary h-8 w-8
											rounded-sm"
									>
										{allVisibleExpanded ? (
											<ChevronsDownUp className="h-3.5 w-3.5" />
										) : (
											<ChevronsUpDown className="h-3.5 w-3.5" />
										)}
									</Button>
								</TooltipSimple>
							)}
							<div className="relative w-56">
								<Search
									className="text-text-muted pointer-events-none absolute
										top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2"
									aria-hidden="true"
								/>
								<Input
									value={query}
									onChange={(e) => setQuery(e.target.value)}
									onKeyDown={(e) => {
										if (
											e.key === 'Escape' &&
											query &&
											!e.nativeEvent.isComposing &&
											e.nativeEvent.keyCode !== 229
										) {
											e.preventDefault();
											e.stopPropagation();
											setQuery('');
										}
									}}
									aria-label="搜索当前页"
									placeholder="搜索当前页"
									className={cn('h-8 pl-8 text-[12px]', query && 'pr-7')}
								/>
								{query && (
									<button
										type="button"
										aria-label="清空搜索"
										onClick={() => setQuery('')}
										className="text-text-muted hover:text-text-primary absolute
											top-1/2 right-2 flex h-4 w-4 -translate-y-1/2
											cursor-pointer items-center justify-center rounded-sm
											transition-colors"
									>
										<X className="h-3 w-3" aria-hidden="true" />
									</button>
								)}
							</div>
						</div>
					</div>
					{q && messages && messages.length > 0 && (
						<p className="text-text-muted mt-1.5 text-[11px] tabular-nums">
							当前页命中 {visibleFlat.length} / {messages.length} 条
						</p>
					)}
				</DialogHeader>

				{visibleFlat.length > 0 && view === 'time' && (
					<Timeline
						items={visibleFlat}
						toolNames={toolNames}
						onSelect={jumpToRow}
					/>
				)}

				<div ref={bodyHostRef} className="flex min-h-0 flex-1 flex-col">
					<ScrollBody
						className="flex-1"
						contentClassName={
							loading ||
							error ||
							!messages?.length ||
							visibleFlat.length === 0
								? 'h-full'
								: undefined
						}
					>
						{!open ? (
							// Closing: Radix keeps the tree mounted through the exit animation —
							// unmount the row list now so the zoom-out animates an empty shell.
							<div className="h-full" />
						) : loading ? (
							// A fetch, so the placeholders are the honest state: `status` carries
							// the words for a screen reader, the blocks carry the shape.
							<div role="status" aria-live="polite" className="h-full">
								<span className="sr-only">正在读取执行轨迹</span>
								<TraceSkeleton />
							</div>
						) : error ? (
							<div
								className="text-text-secondary flex h-full flex-col items-center
									justify-center gap-2 text-[12px]"
							>
								<span>{error}</span>
								<Button variant="outline" size="sm" onClick={raw.retry}>
									重试
								</Button>
							</div>
						) : !messages || messages.length === 0 ? (
							<div
								className="text-text-muted flex h-full items-center
									justify-center text-[12px]"
							>
								暂无记录
							</div>
						) : visibleFlat.length === 0 ? (
							<div
								className="text-text-muted flex h-full flex-col items-center
									justify-center gap-2 text-[12px]"
							>
								<span>
									{q
										? `未找到包含「${query.trim()}」的记录`
										: '当前页没有工具调用记录'}
								</span>
								{q && (
									<Button
										variant="outline"
										size="sm"
										onClick={() => setQuery('')}
									>
										清空搜索
									</Button>
								)}
							</div>
						) : view === 'round' ? (
							visibleRounds.map((r) => (
								<section key={r.index}>
									<div
										className="border-hairline sticky top-0 z-10 flex h-8
											items-center gap-2 border-b
											bg-[color-mix(in_srgb,var(--husk-card)_94%,transparent)]
											px-4 py-1.5 backdrop-blur-sm"
									>
										<Badge
											variant="outline"
											className="h-5 rounded-sm px-1.5 font-mono text-[10.5px]
												leading-none font-normal"
										>
											{r.index === 0 ? '初始上下文' : `第 ${r.index} 轮`}
										</Badge>
										<span
											className="text-text-muted text-[11px] leading-none
												tabular-nums"
										>
											{r.items.length} 条
										</span>
									</div>
									{r.items.map(({ m, at }) => (
										<EventRow
											key={at}
											m={m}
											at={at}
											open={expanded.has(at)}
											highlighted={highlighted === at}
											toolName={
												m.tool_call_id
													? toolNames.get(m.tool_call_id)
													: undefined
											}
											onToggle={() => toggle(at)}
										/>
									))}
								</section>
							))
						) : (
							visibleFlat.map(({ m, at }) => (
								<EventRow
									key={at}
									m={m}
									at={at}
									open={expanded.has(at)}
									highlighted={highlighted === at}
									toolName={
										m.tool_call_id ? toolNames.get(m.tool_call_id) : undefined
									}
									durationShare={
										view === 'time' &&
										pageStats.maxDuration > 0 &&
										m.duration_ms &&
										m.duration_ms > 0
											? m.duration_ms / pageStats.maxDuration
											: undefined
									}
									onToggle={() => toggle(at)}
								/>
							))
						)}
					</ScrollBody>
				</div>
			</DialogContent>
		</Dialog>
	);
}
