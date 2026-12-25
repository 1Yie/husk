import {
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type ComponentProps,
	type ReactNode,
} from 'react';
import { WindowControls } from '@/components/window-controls';
import {
	LeftSidebarToggle,
	RightSidebarToggle,
} from '@/components/layout-controls';
import { useCurrencySymbol } from '@/lib/appearance';
import { framedShell, isMac } from '@/lib/platform';
import { cn } from '@/lib/utils';
import { INK_OVERLAY_ERROR, INK_OVERLAY_WARNING } from '@/lib/theme';
import { formatCacheRate } from '@/lib/cache-rate';
import {
	Bot,
	GitBranch,
	ListCheck,
	Zap,
	BarChartHorizontalStart,
	Database,
	Receipt,
} from '@keyline-icons/react';
import { extractLatestTodos } from '@/features/chat/components/todo-view';
import { SessionActivity } from './session-activity';
import { extractRunningChildren } from '@/features/chat/hooks/running-children';
import {
	CardBody,
	CardDivider,
	CardHeader,
	CardRow,
	StatPopover,
	StatPopoverGroup,
} from './stat-popover';
import { StatusStrip } from './strip';
import { StripPreview } from './strip-preview';
import { useStatusStrip } from './use-strip-layout';
import { TooltipSimple } from '@/components/ui/tooltip';
import { StreamHealth } from '@/features/chat/components/stream-health';
import type {
	ContextBreakdown,
	SessionView,
} from '@/features/chat/hooks/stream-view';
import type { GitInfo, ModelItem } from '@/lib/agent-ipc/index';

const fallbackReasons = {
	office: '工作模式使用 ReAct，未启用 Code Mode。',
	runtime_unavailable: 'Code Mode 运行时不可用，已切换到 ReAct。',
	runtime_path_conflict:
		'Code Mode 的隔离目录与工作区或关联目录重叠，已切换到 ReAct。',
};

interface TitleBarProps {
	preview?: Pick<
		ComponentProps<typeof StripPreview>,
		'order' | 'hidden' | 'onCommit' | 'onToggle' | 'onReset'
	>;
	title?: string;
	view?: SessionView;
	activityHost?: HTMLDivElement | null;
	gitInfo?: GitInfo | null;
	/** Active model's context window — used as the meter denominator before
	 * the first `Usage` event arrives. */
	contextWindowHint?: number;
	/** Active model's $/1M-token pricing — the cost chip renders only when
	 * the model carries a `cost` block. */
	modelCost?: ModelItem['cost'];
	/** Opens the raw-JSON history viewer for the active session. */
	onShowRaw?: () => void;
	/** Runs a manual `/compact` pass on the active session. */
	onCompact?: () => void;
	/** No workspace open — hide title, raw button and the stats cluster. */
	noWorkspace?: boolean;
	/** No ACTIVE session (workspace open, zero sessions) — git stays, the
	 *  session-scoped stats (ctx/tokens/cost/rate, raw-JSON) would only show
	 *  config defaults, so they hide. */
	noSession?: boolean;
}

function fmtRate(n: number) {
	return n >= 100 ? `${Math.round(n)}` : n.toFixed(1);
}

/** Thousands-separated exact count — the cards' detail figures. */
function fmtNum(n: number) {
	return n.toLocaleString('en-US');
}

/** Compact magnitude for chips: 912 · 12.4K · 161M. */
function fmtCompact(n: number) {
	if (n >= 1e6) return `${(n / 1e6).toFixed(n >= 1e7 ? 0 : 1)}M`;
	if (n >= 1e3) return `${(n / 1e3).toFixed(n >= 1e4 ? 0 : 1)}K`;
	return `${n}`;
}

// Centred by the chip's flex row, like every other glyph in it: no per-icon
// nudges, so a change to the text size or the row height cannot leave one
// behind.
const CHIP_ICON = 'block h-3 w-3 flex-none';

/** Context card categories, in draw order; empty ones are dropped. */
const CONTEXT_CATEGORIES: {
	key: keyof Omit<ContextBreakdown, 'sources' | 'changed_sources'>;
	label: string;
	swatch: string;
}[] = [
	{ key: 'system', label: '系统提示词', swatch: 'bg-neutral-400' },
	{ key: 'tools', label: '工具定义', swatch: 'bg-violet-400' },
	{ key: 'memory', label: '记忆召回', swatch: 'bg-pink-400' },
	{ key: 'user', label: '用户消息', swatch: 'bg-lime-500' },
	{ key: 'assistant', label: '模型回复', swatch: 'bg-accent' },
	{ key: 'reasoning', label: '思考过程', swatch: 'bg-cyan-400' },
	{ key: 'tool_calls', label: '工具调用', swatch: 'bg-amber-500' },
	{ key: 'tool_results', label: '工具结果', swatch: 'bg-emerald-500' },
	{ key: 'other', label: '其它', swatch: 'bg-stone-400' },
];

/** Split the reported prompt total by the backend's estimated shares.
 * Without a breakdown (reopened session, before the first live round) the
 * card falls back to the cache split, which the wire reports exactly. */
function contextComposition(
	breakdown: ContextBreakdown | undefined,
	prompt: number,
	cached: number,
	cacheWrite: number,
	uncached: number
): { key: string; label: string; swatch: string; tokens: number }[] {
	const est = breakdown
		? CONTEXT_CATEGORIES.reduce((n, c) => n + (breakdown[c.key] ?? 0), 0)
		: 0;
	if (!breakdown || est === 0) {
		return [
			{
				key: 'cached',
				label: '缓存前缀',
				swatch: 'bg-emerald-500',
				tokens: cached,
			},
			{
				key: 'write',
				label: '新写入缓存',
				swatch: 'bg-amber-500',
				tokens: cacheWrite,
			},
			{
				key: 'uncached',
				label: '未缓存',
				swatch: 'bg-neutral-400',
				tokens: uncached,
			},
		].filter((c) => c.tokens > 0 || c.key === 'uncached');
	}
	const scale = prompt > 0 ? prompt / est : 1;
	return CONTEXT_CATEGORIES.map((c) => ({
		...c,
		tokens: Math.round((breakdown[c.key] ?? 0) * scale),
	})).filter((c) => c.tokens > 0);
}

const SOURCE_GROUPS = [
	{
		label: '指令与环境',
		swatch: 'bg-neutral-400',
		labels: {
			contract: '固定契约',
			system: '其他系统消息',
			user_instructions: '用户指令',
			project_instructions: '项目指令',
			rules: '规则',
			runtime: '实时状态',
		},
	},
	{
		label: '工作区与能力',
		swatch: 'bg-violet-400',
		labels: {
			workspace: '工作区与模块',
			git: 'Git 开场摘要',
			skills: '技能索引',
			subagents: '子代理索引',
			deferred: '按需查询提示',
			budget_limited: '预算裁剪提示',
			schemas: '工具定义',
		},
	},
	{
		label: '记忆与对话',
		swatch: 'bg-emerald-500',
		labels: {
			memory: '记忆召回',
			compaction: '压缩摘要',
			conversation: '对话',
			events: '宿主事件',
			reasoning: '思考过程',
			calls: '工具调用',
			tool_results: '工具结果',
		},
	},
];

const disclosure =
	'flex h-6 cursor-pointer list-none items-center gap-1.5 rounded px-1 hover:bg-hover transition-colors [&::-webkit-details-marker]:hidden [details[open]>&>i]:rotate-45';
const arrow = (
	<i
		aria-hidden
		className="mr-0.5 size-1.5 -rotate-45 border-r border-b border-current
			transition-transform duration-150 ease-out motion-reduce:transition-none"
	/>
);

function ContextSources({ breakdown }: { breakdown: ContextBreakdown }) {
	const { sources, changed_sources: changed = [] } = breakdown;
	if (!sources) return null;
	const groups = SOURCE_GROUPS.map(({ label, swatch, labels }) => {
		const rows = Object.entries(labels).filter(
			([key]) => sources[key] !== undefined || changed.includes(key)
		);
		const tokens = rows.reduce((sum, [key]) => sum + (sources[key] ?? 0), 0);
		return { label, swatch, rows, tokens };
	}).filter((group) => group.rows.length);
	if (!groups.length) return null;
	const total = groups.reduce((sum, group) => sum + group.tokens, 0);
	return (
		<details className="text-text-secondary mx-2 mb-2 text-[11.5px]">
			<summary
				className={cn(disclosure, 'text-text-primary text-xs font-medium')}
			>
				<span className="mr-auto">来源明细</span>
				{changed.length > 0 && (
					<span
						title="相较上次请求"
						className="text-text-muted flex items-center gap-1 text-[11px]"
					>
						<span className="bg-accent size-[5px] rounded-full" />
						{changed.length} 项变化
					</span>
				)}
				{arrow}
			</summary>
			<div className="mx-1 my-1.5">
				<div className="text-text-muted flex justify-between text-[11px]">
					<span>发送前估算</span>
					<span className="font-mono tabular-nums">{fmtNum(total)} tokens</span>
				</div>
				{total > 0 && (
					<div
						aria-hidden
						className="mt-1 flex h-1 overflow-hidden rounded-full"
					>
						{groups.map(({ label, swatch, tokens }) => (
							<span key={label} className={swatch} style={{ flex: tokens }} />
						))}
					</div>
				)}
			</div>
			{groups.map(({ label, swatch, rows, tokens }) => (
				<details key={label} open={rows.some(([key]) => changed.includes(key))}>
					<summary className={cn(disclosure, 'font-medium')}>
						{arrow}
						<span className={cn('size-1.5 rounded-sm', swatch)} />
						<span>{label}</span>
						<span className="text-text-primary ml-auto font-mono tabular-nums">
							{fmtNum(tokens)}
						</span>
					</summary>
					{rows.map(([key, name]) => (
						<div
							key={key}
							className="text-text-muted flex min-h-[22px] items-center gap-1.5
								pr-1 pl-[18px]"
							title={changed.includes(key) ? '相较上次请求已变化' : undefined}
						>
							<span
								className={cn(
									'size-[5px] rounded-full',
									changed.includes(key) && 'bg-accent'
								)}
							>
								{changed.includes(key) && (
									<span className="sr-only">已变化</span>
								)}
							</span>
							<span>{name}</span>
							{sources[key] === undefined ? (
								<span className="ml-auto text-[11px]">已移除</span>
							) : (
								<span
									className="text-text-secondary ml-auto font-mono tabular-nums"
								>
									{fmtNum(sources[key])}
								</span>
							)}
						</div>
					))}
				</details>
			))}
		</details>
	);
}

/** Context-fill ring — the chip's at-a-glance meter. */
function ContextRing({ pct }: { pct: number }) {
	const r = 5.5;
	const c = 2 * Math.PI * r;
	const fill = Math.min(100, Math.max(0, pct));
	const stroke =
		pct >= 80
			? 'stroke-red-500'
			: pct >= 50
				? 'stroke-amber-500'
				: 'stroke-accent';
	return (
		<svg
			viewBox="0 0 14 14"
			className="block h-[13px] w-[13px] flex-none -rotate-90"
			aria-hidden
		>
			<circle
				cx="7"
				cy="7"
				r={r}
				fill="none"
				strokeWidth="2"
				className="stroke-[color-mix(in_srgb,var(--husk-fg)_15%,transparent)]"
			/>
			<circle
				cx="7"
				cy="7"
				r={r}
				fill="none"
				strokeWidth="2"
				strokeLinecap="round"
				strokeDasharray={`${(fill / 100) * c} ${c}`}
				className={`${stroke} transition-[stroke-dasharray] duration-500`}
			/>
		</svg>
	);
}

/** Stacked horizontal bar; the unfilled remainder is the track. */
function SegmentBar({
	total,
	segments,
}: {
	total: number;
	segments: { value: number; className: string }[];
}) {
	return (
		<div
			className="mx-3 mt-2 mb-1 flex h-1.5 gap-px overflow-hidden rounded-full
				bg-[color-mix(in_srgb,var(--husk-fg)_12%,transparent)]"
		>
			{segments.map((s, i) =>
				s.value > 0 ? (
					<div
						key={i}
						className={`${s.className} h-full transition-[width] duration-500`}
						style={{
							width: `${Math.min(100, (s.value / Math.max(1, total)) * 100)}%`,
						}}
					/>
				) : null
			)}
		</div>
	);
}

/** Sub-dollar precision: 4 decimals under a cent, 3 under a dollar. */
function fmtCost(n: number, sym: string) {
	if (n === 0) return `${sym}0.00`;
	if (n < 0.01) return `${sym}${n.toFixed(4)}`;
	if (n < 1) return `${sym}${n.toFixed(3)}`;
	return `${sym}${n.toFixed(2)}`;
}

/** Running $ for the displayed usage — fresh prompt at `input`, cache hits
 * at `cache_read`, cache writes at `cache_write`, completion at `output`.
 * Prices are $/1M tokens. Anthropic reports writes separately; OpenAI-style
 * wires leave `cacheWriteTokens` at 0. */
function turnCost(
	prompt: number,
	cached: number,
	cacheWrite: number,
	completion: number,
	cost: ModelItem['cost']
): number | null {
	if (!cost) return null;
	const input = cost.input ?? 0;
	const cacheRead = cost.cache_read ?? input;
	const cacheWritePrice = cost.cache_write ?? input;
	const output = cost.output ?? 0;
	return (
		(Math.max(0, prompt - cached - cacheWrite) * input +
			cached * cacheRead +
			cacheWrite * cacheWritePrice +
			completion * output) /
		1e6
	);
}

export function TitleBar({
	title = '新会话',
	view,
	activityHost,
	gitInfo,
	contextWindowHint,
	modelCost,
	onShowRaw,
	onCompact,
	noWorkspace = false,
	noSession = false,
	preview,
}: TitleBarProps) {
	const isPreview = preview !== undefined;
	const prompt = view?.usage.prompt ?? 0;
	const completion = view?.usage.completion ?? 0;
	const cached = view?.usage.cachedTokens ?? 0;
	const cacheWrite = view?.usage.cacheWriteTokens ?? 0;
	const uncached = Math.max(0, prompt - cached - cacheWrite);
	// Share of this request's prompt served from the provider cache. Kept as a
	// truncated decimal string: 99.9x% must not round up to 100%.
	const cacheRate = formatCacheRate(cached, prompt);
	// The hint (active model's window) wins over the turn-level usage: usage
	// remembers whatever model produced the LAST turn, so after a mid-session
	// model switch it would keep showing the old window until the next turn.
	// Switching down past current usage just reads ">100%" and goes red.
	const ctxWin = contextWindowHint || view?.usage.contextWindow || 256000;
	const pct = Math.round((prompt / ctxWin) * 100);
	const toks = view?.toksPerSec ?? 0;
	const cost = turnCost(prompt, cached, cacheWrite, completion, modelCost);
	const sym = useCurrencySymbol();
	const ctxColor =
		pct >= 80 ? INK_OVERLAY_ERROR : pct >= 50 ? INK_OVERLAY_WARNING : undefined;

	// Collapse threshold — below this the chips drop their text and keep
	// only icon + meter, so the window controls on the right are never
	// clipped. We flip on the bar's own width, not the chips', so a long
	// title can't hold it open and still starve the controls.
	const barRef = useRef<HTMLDivElement>(null);
	const [narrow, setNarrow] = useState(false);
	useLayoutEffect(() => {
		if (isPreview) return;
		const el = barRef.current;
		if (!el) return;
		const ro = new ResizeObserver(() => {
			setNarrow(el.clientWidth < 880);
		});
		ro.observe(el);
		return () => ro.disconnect();
	}, [isPreview]);

	// Turn / tool-step tallies for the activity card. Tools count the loaded
	// slice only — older pages are summarised by the turn total.
	const items = view?.items ?? [];
	let toolSteps = 0;
	let toolFailed = 0;
	let userTurns = 0;
	let assistantRuns = 0;
	for (const it of items) {
		if (it.kind === 'tool') {
			toolSteps += 1;
			if (it.ok === false) toolFailed += 1;
		} else if (it.kind === 'user') {
			// A steer joins the running turn; it is not a turn of its own.
			if (!it.steer) userTurns += 1;
		} else if (it.kind === 'assistant') assistantRuns += 1;
	}
	// Real execution counts, not "user sent a prompt": one prompt can run the
	// model/tool loop many times. Old snapshots have no totals; fall back to the
	// loaded slice rather than the user-turn count.
	//
	// The vocabulary follows the lifecycle the kernel implements: a **turn** is
	// one accepted prompt drained to completion, a **step** is one model request
	// plus the tool calls it triggered, and a **call** is one of those tool
	// executions (several per step is the normal case).
	const turns = view?.turnTotal ?? userTurns;
	// The totals are authoritative (persisted, then advanced by live events and
	// re-based by `husk:session_counts`), so they can go DOWN after /clear or
	// compaction. Only snapshots older than the counts fall back to the slice.
	const runs = view?.runTotal ?? assistantRuns;
	const tasks = view?.taskTotal ?? toolSteps;
	const breakdown = view?.contextBreakdown;
	const composition = contextComposition(
		breakdown,
		prompt,
		cached,
		cacheWrite,
		uncached
	);
	const totalTokens = prompt + completion;
	// A manual `/compact` can't start mid-turn, and a running pass blocks another.
	const busy = view?.streaming ?? false;
	const compacting = view?.state === 'Compacting';
	const todos = useMemo(
		() => (view ? extractLatestTodos(view.items) : null),
		[view?.items]
	);
	const children = useMemo(
		() => (view ? extractRunningChildren(view) : []),
		[view]
	);
	const waitingChildren = children.filter((c) => c.waiting != null).length;
	const strip = useStatusStrip(!isPreview);
	const [activePopover, setActivePopover] = useState<string | null>(null);
	const popoverGroup = useMemo(
		() => ({ active: activePopover, setActive: setActivePopover }),
		[activePopover]
	);

	// One node per status module, keyed by the id `strip.tsx` orders them by.
	// `compact` drops the text and keeps icon + glyph, so a narrow bar still has
	// every card one hover away.
	const stripNodes = (compact: boolean): Record<string, ReactNode> => ({
		'stream-health': noSession ? null : (
			<StreamHealth preview={isPreview} generating={busy} compact={compact} />
		),
		// The branch is workspace identity, not news: it stays up whether the tree
		// is clean or dirty, and the uncommitted count stays detail in the card.
		git: gitInfo?.branch && (
			<StatPopover
				label={`Git 分支 ${gitInfo.branch}`}
				className="w-60"
				trigger={
					<>
						<GitBranch className={CHIP_ICON} />
						{!compact && (
							<span className="max-w-[140px] truncate">{gitInfo.branch}</span>
						)}
						{gitInfo.dirty > 0 && (
							<span
								className="h-1.5 w-1.5 rounded-full bg-amber-500"
								aria-hidden
							/>
						)}
					</>
				}
			>
				<CardHeader icon={<GitBranch className="h-3.5 w-3.5" />} title="Git" />
				<CardDivider />
				<CardBody>
					<CardRow
						label="分支"
						value={<span className="font-mono">{gitInfo.branch}</span>}
					/>
					<CardRow
						label="未提交修改"
						value={gitInfo.dirty > 0 ? `${gitInfo.dirty} 处` : '无'}
						muted={gitInfo.dirty === 0}
					/>
				</CardBody>
			</StatPopover>
		),
		activity: noSession ? null : (
			<StatPopover
				label="生成活动"
				trigger={
					<>
						<Zap className={CHIP_ICON} />
						{!compact && (
							<span>
								{runs} 步 · {tasks} 调用
								<span className="text-text-dim mx-1">·</span>
								<span className="text-text-muted">{fmtRate(toks)} tok/s</span>
							</span>
						)}
					</>
				}
			>
				<CardHeader
					icon={<Zap className="h-3.5 w-3.5" />}
					title="生成活动"
					value={`${fmtRate(toks)} tok/s`}
				/>
				<CardDivider />
				<CardBody>
					<CardRow label="用户轮次" value={turns} />
					<CardRow label="模型步数" value={runs} />
					<CardRow label="工具调用" value={tasks} />
					{toolFailed > 0 && (
						<CardRow
							label="工具失败"
							value={<span className={INK_OVERLAY_ERROR}>{toolFailed}</span>}
						/>
					)}
					<CardRow label="本轮生成" value={`${fmtNum(completion)} tok`} />
				</CardBody>
			</StatPopover>
		),
		tokens: (
			<StatPopover
				label="Token 用量"
				className="w-64"
				trigger={
					<>
						<Database className={CHIP_ICON} />
						{!compact && <span>{fmtCompact(totalTokens)} tok</span>}
						{!compact && cacheRate !== null && (
							<span className="text-text-muted">缓存 {cacheRate}</span>
						)}
						{!compact && cost !== null && (
							<span className="text-text-muted">{fmtCost(cost, sym)}</span>
						)}
					</>
				}
			>
				<CardHeader
					icon={<Database className="h-3.5 w-3.5" />}
					title="Token 用量"
					value={`${fmtNum(totalTokens)} tok`}
				/>
				<CardDivider />
				<CardBody>
					<CardRow label="缓存命中" value={cacheRate ?? '—'} />
					<CardRow
						label="缓存读取"
						value={`${fmtNum(cached)} tok`}
						swatch="bg-emerald-500"
					/>
					{cacheWrite > 0 && (
						<CardRow
							label="缓存写入"
							value={`${fmtNum(cacheWrite)} tok`}
							swatch="bg-amber-500"
						/>
					)}
					<CardRow
						label="未缓存输入"
						value={`${fmtNum(uncached)} tok`}
						swatch="bg-neutral-400"
					/>
					<CardRow
						label="输出"
						value={`${fmtNum(completion)} tok`}
						swatch="bg-accent"
					/>
				</CardBody>
				{cost !== null && (
					<>
						<CardDivider />
						<CardBody>
							<CardRow label="本轮花费" value={fmtCost(cost, sym)} />
							<CardRow
								label="单价 / M"
								muted
								value={
									`入 ${sym}${modelCost?.input ?? 0}` +
									(modelCost?.cache_read != null
										? ` · 读 ${sym}${modelCost.cache_read}`
										: '') +
									` · 出 ${sym}${modelCost?.output ?? 0}`
								}
							/>
						</CardBody>
					</>
				)}
				<p className="text-text-muted px-3 pb-2.5 text-[11px]">
					按最近一次请求统计
				</p>
			</StatPopover>
		),
		context: (
			<StatPopover
				label="上下文窗口"
				className="max-h-[var(--radix-popover-content-available-height)] w-68
					overflow-y-auto"
				trigger={
					<>
						<ContextRing pct={pct} />
						{!compact && <span className={ctxColor}>{pct}%</span>}
					</>
				}
			>
				<div className="flex items-center gap-1.5 px-3 pt-2.5">
					<span className="text-text-primary text-[12px] font-medium">
						上下文已用
					</span>
					<span
						className={cn(
							'font-mono text-[11.5px] font-medium tabular-nums',
							ctxColor ?? 'text-text-primary'
						)}
					>
						{pct}%
					</span>
					<span
						className="text-text-secondary ml-auto rounded-sm
							bg-[var(--husk-n100)] px-1.5 py-0.5 font-mono text-[11px]
							leading-none tabular-nums dark:bg-[var(--husk-hover)]"
					>
						~{fmtCompact(prompt)} / {fmtCompact(ctxWin)}
					</span>
				</div>
				<SegmentBar
					total={ctxWin}
					segments={composition.map((c) => ({
						value: c.tokens,
						className: c.swatch,
					}))}
				/>
				{view?.codeMode && (
					<>
						<CardBody>
							<CardRow
								label="当前执行策略"
								value={
									view.codeMode.execution_strategy === 'code_mode'
										? 'Code Mode'
										: 'ReAct'
								}
							/>
							{view.codeMode.fallback_reason && (
								<p className="text-text-muted px-3 py-1 text-xs leading-relaxed">
									{fallbackReasons[view.codeMode.fallback_reason]}
								</p>
							)}
						</CardBody>
						<CardDivider />
					</>
				)}
				<CardBody>
					{composition.map((c) => (
						<CardRow
							key={c.key}
							label={c.label}
							value={`~${fmtCompact(c.tokens)}`}
							swatch={c.swatch}
						/>
					))}
					<CardRow
						label="剩余空间"
						value={`~${fmtCompact(Math.max(0, ctxWin - prompt))}`}
						swatch="bg-[color-mix(in_srgb,var(--husk-fg)_15%,transparent)]"
						muted
					/>
				</CardBody>
				<CardDivider />
				<CardBody>
					<CardRow
						label="缓存命中"
						value={
							cacheRate !== null ? `${cacheRate} · ~${fmtCompact(cached)}` : '—'
						}
						muted
					/>
				</CardBody>
				{breakdown && <ContextSources breakdown={breakdown} />}
				{onCompact && (
					<>
						<CardDivider />
						<div className="px-3 py-2">
							<button
								type="button"
								data-tauri-drag-region="false"
								onClick={onCompact}
								disabled={compacting || busy}
								title={
									busy && !compacting ? '回复进行中，结束后可压缩' : undefined
								}
								className="border-hairline text-text-primary hover:bg-hover flex
									h-7 w-full cursor-pointer items-center justify-center
									rounded-sm border bg-[var(--husk-n100)] text-[11.5px]
									font-medium transition-colors disabled:cursor-default
									disabled:opacity-50 dark:bg-[var(--husk-card)]"
							>
								{compacting ? '正在压缩…' : '压缩上下文'}
							</button>
						</div>
					</>
				)}
			</StatPopover>
		),
		// Only where there is something to say: no list → no chip, no empty slot.
		todos:
			todos && todos.totalCount > 0 ? (
				<StatPopover
					label={`任务清单 ${todos.doneCount}/${todos.totalCount}`}
					className="w-64"
					trigger={
						<>
							<ListCheck className={CHIP_ICON} />
							{!compact && (
								<span>
									{todos.doneCount}/{todos.totalCount}
								</span>
							)}
							{todos.items.some((t) => t.status === 'in_progress') && (
								<span
									className="h-1.5 w-1.5 rounded-full bg-amber-500"
									aria-hidden
								/>
							)}
						</>
					}
				>
					<CardHeader
						icon={<ListCheck className="h-3.5 w-3.5" />}
						title="任务清单"
						value={`${todos.doneCount}/${todos.totalCount}`}
					/>
					<CardDivider />
					<CardBody>
						{todos.items.slice(0, 8).map((t) => (
							<CardRow
								key={t.label}
								label={`#${t.label}`}
								value={t.note ? `${t.text} — ${t.note}` : t.text}
								muted={t.status === 'completed'}
							/>
						))}
					</CardBody>
				</StatPopover>
			) : null,
		subagents:
			children.length > 0 ? (
				<StatPopover
					label={`子代理 ${children.length} 个${waitingChildren > 0 ? `，${waitingChildren} 个等待中` : ''}`}
					className="w-64"
					trigger={
						<>
							<Bot className={CHIP_ICON} />
							{!compact && <span>{children.length}</span>}
							{waitingChildren > 0 && (
								<span
									className="h-1.5 w-1.5 rounded-full bg-amber-500"
									aria-hidden
								/>
							)}
						</>
					}
				>
					<CardHeader
						icon={<Bot className="h-3.5 w-3.5" />}
						title="子代理"
						value={children.length}
					/>
					<CardDivider />
					<CardBody>
						{children.slice(0, 8).map((c) => (
							<CardRow
								key={c.childId}
								label={c.name}
								value={c.waiting ? `${c.task} · 等待回答` : c.task}
								muted={c.waiting != null}
							/>
						))}
					</CardBody>
				</StatPopover>
			) : null,
		cost:
			cost !== null ? (
				<StatPopover
					label={`本轮成本 ${fmtCost(cost, sym)}`}
					className="w-64"
					trigger={
						<>
							<Receipt aria-hidden="true" className={CHIP_ICON} />
							{!compact && <span>{fmtCost(cost, sym)}</span>}
						</>
					}
				>
					<CardHeader
						icon={<Receipt aria-hidden="true" className="h-3.5 w-3.5" />}
						title="本轮成本"
						value={fmtCost(cost, sym)}
					/>
					<CardDivider />
					<CardBody>
						<CardRow label="本轮花费" value={fmtCost(cost, sym)} />
						<CardRow
							label="单价 / M"
							muted
							value={
								`入 ${sym}${modelCost?.input ?? 0}` +
								(modelCost?.cache_read != null
									? ` · 读 ${sym}${modelCost.cache_read}`
									: '') +
								` · 出 ${sym}${modelCost?.output ?? 0}`
							}
						/>
					</CardBody>
				</StatPopover>
			) : null,
	});

	const renderBar = (editableStrip?: ReactNode) => (
		<div
			ref={barRef}
			data-tauri-drag-region={isPreview ? undefined : 'deep'}
			className={cn(
				'flex h-9 flex-none items-center justify-between pl-0.5 select-none',
				isMac || isPreview ? 'pr-0.5' : 'pr-3',
				framedShell || isPreview
					? 'bg-transparent'
					: `border-b
						border-[color-mix(in_srgb,var(--husk-n200)_80%,transparent)]
						bg-white`
			)}
		>
			{isPreview ? (
				<span inert aria-hidden>
					<LeftSidebarToggle />
				</span>
			) : (
				<LeftSidebarToggle />
			)}
			{!noWorkspace && !isPreview && (
				<div className="flex max-w-[500px] min-w-0 items-center">
					<TooltipSimple content={title} side="bottom">
						<span
							className="cursor-default truncate text-[13px] leading-5
								font-medium text-neutral-800"
						>
							{title}
						</span>
					</TooltipSimple>
					{onShowRaw && !noSession && (
						<TooltipSimple content="执行轨迹" side="bottom">
							<button
								type="button"
								data-tauri-drag-region="false"
								onClick={onShowRaw}
								className="text-text-muted hover:text-text-primary ml-1 flex h-7
									w-7 flex-none cursor-pointer items-center justify-center
									rounded-sm transition-colors hover:bg-[var(--husk-hover)]"
								aria-label="执行轨迹"
							>
								<BarChartHorizontalStart className="h-3.5 w-3.5" />
							</button>
						</TooltipSimple>
					)}
				</div>
			)}

			<div className="h-full flex-1" />

			{/* Session stats — always rendered (zeroed before the first turn) so
			 * the meter cluster doesn't pop in mid-conversation. Each chip opens
			 * its detail card on hover; a click pins it. Below the collapse
			 * threshold the chips shrink to icon + meter. */}
			{!noWorkspace && (
				<div className="mr-1 flex min-w-0 flex-none items-center gap-0.5">
					{editableStrip ?? (
						<StatusStrip order={strip.order} nodes={stripNodes(narrow)} />
					)}
				</div>
			)}

			{activityHost && view && !isPreview && !noWorkspace && !noSession && (
				<SessionActivity host={activityHost} todos={todos} jobs={view.bgJobs} />
			)}
			{isPreview ? (
				<span inert aria-hidden>
					<RightSidebarToggle />
				</span>
			) : (
				<RightSidebarToggle />
			)}
			{!isPreview && <WindowControls />}
		</div>
	);
	return (
		<StatPopoverGroup value={popoverGroup}>
			{preview ? (
				<StripPreview
					{...preview}
					nodes={stripNodes(false)}
					renderBar={renderBar}
				/>
			) : (
				renderBar()
			)}
		</StatPopoverGroup>
	);
}
