import { useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import {
	Activity,
	ArrowRight,
	ChevronDown,
	EyeOff,
	Inbox,
	ListCheck,
	Terminal,
} from '@keyline-icons/react';
import { AnimatedHeight } from '@/components/ui/animated-height';
import { Card } from '@/components/ui/card';
import { useLayoutStore } from '@/app/layout/layout-store';
import {
	Popover,
	PopoverContent,
	PopoverTrigger,
} from '@/components/ui/popover';
import { useScrollEdges } from '@/components/ui/scroll-edges';
import { TooltipSimple } from '@/components/ui/tooltip';
import { TruncatedText } from '@/components/ui/truncated-text';
import { Orb } from '@/features/chat/components/agent-orb';
import { useDockStore } from '@/features/chat/components/dock/state';
import {
	TodoProgress,
	TodoRows,
	TodoStatusMark,
	type parseTodos,
} from '@/features/chat/components/todo-view';
import type { BgJob } from '@/features/chat/hooks/stream-view';
import { jobStateLabel, jobTone } from '@/lib/bg-jobs';
import {
	BORDER_OVERLAY_DIVIDER,
	FOCUS_RING,
	INK_OVERLAY_ERROR,
	INK_OVERLAY_SUCCESS,
	INK_OVERLAY_WARNING,
	OVERLAY_DIVIDER,
} from '@/lib/theme';
import { cn } from '@/lib/utils';
import { useStatPopover } from './stat-popover';

type SlotKind = 'closed' | 'empty' | 'open';
/**
 * Wide-sidebar visibility preference:
 * - `'auto'` (default): hidden when there is no activity, auto-expands as soon
 *   as todos or background jobs arrive, and auto-collapses when they clear.
 * - `'open'`: user manually opened the panel while empty; stays visible even
 *   after the last activity clears.
 * - `'closed'`: user manually collapsed the panel; stays hidden while activity
 *   updates until toggled open again.
 */
type WidePreference = 'auto' | 'open' | 'closed';

const EMPTY_WIDTH_REM = 10;
const SLOT_GAP_REM = 1;
const EMPTY_CARD = { width: `${EMPTY_WIDTH_REM}rem` };

const SLOT_STYLE: Record<SlotKind, { width: string; opacity: string }> = {
	closed: { width: '0px', opacity: '0' },
	empty: { width: `calc(${EMPTY_WIDTH_REM + SLOT_GAP_REM}rem)`, opacity: '1' },
	open: {
		width: `calc(var(--activity-width) + ${SLOT_GAP_REM}rem)`,
		opacity: '1',
	},
};

function rootFontSize(): number {
	const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
	return Number.isFinite(rem) && rem > 0 ? rem : 16;
}

function measureWide(host: HTMLDivElement): boolean {
	// Allow 37rem of text, 4rem of gutters and a 16rem card with a 1rem margin.
	return host.clientWidth >= 58 * rootFontSize();
}

function slotWidthPx(kind: SlotKind, host: HTMLDivElement): number {
	if (kind === 'closed') return 0;
	const rem = rootFontSize();
	if (kind === 'empty') return (EMPTY_WIDTH_REM + SLOT_GAP_REM) * rem;
	const cardPx = Math.min(23 * rem, Math.max(16 * rem, host.clientWidth * 0.25));
	return cardPx + SLOT_GAP_REM * rem;
}

function DetailsScrollRegion({ children }: { children: ReactNode }) {
	const ref = useRef<HTMLDivElement>(null);
	useScrollEdges(ref);
	return (
		<div className="relative flex min-h-0 flex-1 flex-col">
			<div
				ref={ref}
				role="region"
				aria-label="活动详情"
				tabIndex={0}
				className="min-h-0 flex-auto overflow-y-auto overscroll-contain
					focus-visible:outline-none"
			>
				<div className="flex flex-col gap-2.5 px-3 py-2.5">{children}</div>
			</div>
		</div>
	);
}

interface ActivityPanelProps {
	todos: ReturnType<typeof parseTodos> | null;
	jobs: readonly BgJob[];
	showList: boolean;
	showBackground: boolean;
	details: boolean;
	onToggleDetails: () => void;
	onOpenJobs: () => void;
}

function ActivityPanel({
	todos,
	jobs,
	showList,
	showBackground,
	details,
	onToggleDetails,
	onOpenJobs,
}: ActivityPanelProps) {
	const summaryId = useId();
	const showTodos = Boolean(showList && todos);
	const showJobs = Boolean(showBackground && jobs.length > 0);
	const hasContent = showTodos || showJobs;
	const anyEnabled = showList || showBackground;
	const EmptyIcon = anyEnabled ? Inbox : EyeOff;

	const current =
		showTodos && todos
			? (todos.items.find((task) => task.status === 'in_progress') ??
				todos.items.find((task) => task.status === 'pending'))
			: undefined;
	const running = jobs.filter((job) => job.state.kind === 'running').length;
	const paused = jobs.filter((job) => job.state.kind === 'paused').length;
	const failed = jobs.filter((job) => jobTone(job) === 'failed').length;

	const jobSummary = showJobs && (
		<span
			className={cn(
				'flex w-full items-center gap-2 px-3 text-xs leading-5 text-text-secondary',
				showTodos ? 'bg-[var(--husk-subtle-surface)] py-2' : 'pb-2.5 pt-0.5'
			)}
		>
			<span
				className="flex size-4 shrink-0 items-center justify-center"
				aria-hidden
			>
				{running ? (
					<Orb
						variant="B2"
						size={15}
						className="text-sky-700 dark:text-sky-300"
					/>
				) : (
					<Terminal className="size-3.5 text-text-muted" />
				)}
			</span>
			{showTodos && <span className="shrink-0 text-text-muted">后台任务</span>}
			<span
				className={cn(
					`flex min-w-0 gap-2 whitespace-nowrap font-mono text-[11.5px]
					tabular-nums`,
					running > 0 && paused > 0 && failed > 0 && 'gap-1.5',
					showTodos && 'ml-auto justify-end'
				)}
			>
				{running > 0 && (
					<TruncatedText
						text={`${running} 运行中`}
						className="truncate text-text-primary"
					/>
				)}
				{paused > 0 && (
					<TruncatedText
						text={`${paused} 已暂停`}
						className={cn('truncate', INK_OVERLAY_WARNING)}
					/>
				)}
				{failed > 0 && (
					<span className={cn('shrink-0', INK_OVERLAY_ERROR)}>
						{failed} 失败
					</span>
				)}
				{!running && !paused && !failed && (
					<span className="text-text-muted">{jobs.length} 已结束</span>
				)}
			</span>
		</span>
	);

	const openJobsButton = (
		<button
			type="button"
			onClick={onOpenJobs}
			className={cn(
				`ml-auto inline-flex h-6 cursor-pointer items-center gap-1 rounded-sm
				px-1.5 text-[11.5px] text-text-secondary transition-colors
				hover:bg-[var(--husk-subtle-surface-hover)] hover:text-text-primary
				motion-reduce:transition-none`,
				FOCUS_RING
			)}
		>
			打开后台 <ArrowRight className="size-3" aria-hidden />
		</button>
	);

	return (
		<AnimatedHeight className="min-h-0">
			{hasContent ? (
				<div className="flex max-h-[var(--activity-height)] flex-col">
					<button
						type="button"
						aria-label={details ? '返回活动概况' : '查看活动详情'}
						aria-expanded={details}
						aria-describedby={details ? undefined : summaryId}
						onClick={onToggleDetails}
						className="group/activity flex w-full shrink-0 cursor-pointer
							flex-col text-left transition-colors
							hover:bg-[var(--husk-subtle-surface)]
							focus-visible:outline-none focus-visible:ring-2
							focus-visible:ring-inset
							focus-visible:ring-[color-mix(in_srgb,var(--husk-accent)_55%,transparent)]
							motion-reduce:transition-none"
					>
						<span className="flex w-full items-center gap-2 px-3 py-2.5 text-xs leading-none">
							{showTodos ? (
								<ListCheck
									className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
									aria-hidden
								/>
							) : (
								<Terminal
									className="size-3.5 shrink-0 text-text-muted"
									aria-hidden
								/>
							)}
							<span className="text-[12px] font-medium text-text-primary">
								{showTodos ? '任务清单' : '后台任务'}
							</span>
							<span
								className="ml-auto rounded-sm bg-[var(--husk-n100)] px-1.5
									py-0.5 font-mono text-[11px] leading-none font-medium
									tabular-nums text-text-secondary dark:bg-[var(--husk-hover)]"
							>
								{showTodos && todos
									? `${todos.doneCount}/${todos.totalCount}`
									: jobs.length}
							</span>
							<span
								aria-hidden
								className="flex size-5 shrink-0 items-center justify-center
									rounded-sm text-text-muted transition-colors
									group-hover/activity:text-text-primary
									motion-reduce:transition-none"
							>
								<ChevronDown
									className={cn(
										`size-3.5 transition-transform duration-200 ease-out
										motion-reduce:transition-none`,
										details && 'rotate-180'
									)}
								/>
							</span>
						</span>
						{showTodos && todos && (
							<span className="w-full px-3 pb-2.5">
								<TodoProgress
									done={todos.doneCount}
									total={todos.totalCount}
									className="h-1 w-full"
								/>
							</span>
						)}
						{!details && (
							<span id={summaryId} className="flex w-full min-w-0 flex-col">
								{showTodos && (
									<span
										className="flex items-start gap-2 px-3 pb-2.5 text-[12.5px]
											font-medium leading-5 text-text-primary"
									>
										<span
											className="flex h-5 w-4 shrink-0 items-center
												justify-center"
										>
											{current && (
												<span className="sr-only">
													{current.status === 'in_progress'
														? '进行中'
														: '待处理'}
												</span>
											)}
											<TodoStatusMark status={current?.status ?? 'completed'} />
										</span>
										<TruncatedText
											wrapTooltip
											className="min-w-0 truncate"
											text={current?.text ?? '全部完成'}
										/>
									</span>
								)}
								{showTodos && showJobs && (
									<span className={cn('h-px w-full', OVERLAY_DIVIDER)} />
								)}
								{jobSummary}
							</span>
						)}
					</button>
					{!details && !showTodos && showJobs && (
						<div
							className={cn(
								'flex items-center border-t px-1.5 py-1',
								BORDER_OVERLAY_DIVIDER
							)}
						>
							<button
								type="button"
								onClick={onOpenJobs}
								className={cn(
									`flex h-6 w-full cursor-pointer items-center justify-between
									rounded-sm px-1.5 text-[11.5px] text-text-secondary
									transition-colors hover:bg-[var(--husk-subtle-surface-hover)]
									hover:text-text-primary motion-reduce:transition-none`,
									FOCUS_RING
								)}
							>
								<span>打开后台</span>
								<ArrowRight className="size-3" aria-hidden />
							</button>
						</div>
					)}
					{details && (
						<>
							<div className={cn('h-px w-full shrink-0', OVERLAY_DIVIDER)} />
							<DetailsScrollRegion>
								{showTodos && todos && (
									<section aria-label="任务清单">
										<TodoRows items={todos.items} compact />
									</section>
								)}
								{showTodos && showJobs && (
									<div className={cn('h-px shrink-0', OVERLAY_DIVIDER)} />
								)}
								{showJobs && (
									<section aria-label="后台任务" className="flex flex-col gap-1">
										{showTodos && (
											<div className="flex items-center gap-2 pb-0.5">
												<h3
													className="flex items-center gap-1.5 text-[11.5px]
														font-medium text-text-muted"
												>
													<Terminal className="size-3.5 shrink-0" aria-hidden />
													后台任务
												</h3>
												{openJobsButton}
											</div>
										)}
										<ul className="flex flex-col gap-0.5">
											{jobs.map((job) => {
												const tone = jobTone(job);
												return (
													<li
														key={job.id}
														className="-mx-1.5 flex min-w-0 items-baseline gap-2
															rounded-sm px-1.5 py-1 leading-5 transition-colors
															hover:bg-[var(--husk-subtle-surface)]"
													>
														<TruncatedText
															wrapTooltip
															className="min-w-0 flex-1 select-text truncate
																font-mono text-[11.5px] text-text-primary"
															text={job.command}
														/>
														<TruncatedText
															wrapTooltip
															text={jobStateLabel(job)}
															className={cn(
																'max-w-[45%] shrink-0 truncate text-right text-[11px]',
																{
																	[INK_OVERLAY_ERROR]: tone === 'failed',
																	[INK_OVERLAY_SUCCESS]: tone === 'ok',
																	[INK_OVERLAY_WARNING]: tone === 'paused',
																	'text-text-muted': tone === 'stopped',
																}
															)}
														/>
													</li>
												);
											})}
										</ul>
										{!showTodos && (
											<div
												className={cn(
													'mt-1 flex border-t pt-1.5',
													BORDER_OVERLAY_DIVIDER
												)}
											>
												{openJobsButton}
											</div>
										)}
									</section>
								)}
							</DetailsScrollRegion>
						</>
					)}
				</div>
			) : (
				<p
					className="flex items-center justify-center gap-2 px-3.5 py-3 text-xs
						text-text-muted"
				>
					<EmptyIcon aria-hidden className="size-3.5 shrink-0" />
					{anyEnabled ? '暂无会话活动' : '已隐藏所有活动'}
				</p>
			)}
		</AnimatedHeight>
	);
}

export function SessionActivity({
	host,
	todos,
	jobs,
}: {
	host: HTMLDivElement;
	todos: ReturnType<typeof parseTodos> | null;
	jobs: readonly BgJob[];
}) {
	const { open, setOpen } = useStatPopover();
	const showList = useLayoutStore((state) => state.activityTodos);
	const showBackground = useLayoutStore((state) => state.activityJobs);
	const [wide, setWide] = useState(() => measureWide(host));
	const [details, setDetails] = useState(false);
	const [pref, setPref] = useState<WidePreference>('auto');

	const showTodos = Boolean(showList && todos);
	const showJobs = Boolean(showBackground && jobs.length > 0);
	const hasContent = showTodos || showJobs;
	const anyEnabled = showList || showBackground;
	const expanded = pref === 'open' || (pref === 'auto' && hasContent);
	const shown = wide && expanded;

	const slotRef = useRef<HTMLDivElement>(null);
	const slotKind: SlotKind = !shown ? 'closed' : hasContent ? 'open' : 'empty';
	const target = SLOT_STYLE[slotKind];
	const prevKindRef = useRef<SlotKind | null>(null);
	const interruptedRef = useRef<{ widthPx: number; opacity: string } | null>(
		null
	);

	const active =
		Boolean(showTodos && todos && todos.doneCount < todos.totalCount) ||
		Boolean(showJobs && jobs.some((job) => job.state.kind === 'running'));
	const hasFailed =
		showJobs && jobs.some((job) => jobTone(job) === 'failed');
	const TriggerIcon = anyEnabled ? Activity : EyeOff;
	const triggerActive = wide ? expanded : open;
	const dotClass = active ? 'bg-accent' : hasFailed ? 'bg-error' : null;

	useLayoutEffect(() => {
		const measure = () => setWide(measureWide(host));
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(host);
		return () => observer.disconnect();
	}, [host]);

	useLayoutEffect(() => {
		if (wide && open) {
			setOpen(false);
			setPref((prev) =>
				prev === 'closed' ? (hasContent ? 'auto' : 'open') : prev
			);
		}
	}, [wide, open, setOpen, hasContent]);

	useLayoutEffect(() => {
		if (!showTodos && !showJobs) setDetails(false);
	}, [showTodos, showJobs]);

	// WebKit skips CSS transitions during live window resizing and snaps across
	// calc(clamp(..., cqi, ...)) keyframes. Animate resolved pixel widths on the
	// flex slot so the chat receives exactly the space released, then rest on CSS.
	useLayoutEffect(() => {
		const slot = slotRef.current;
		const prevKind = prevKindRef.current;
		prevKindRef.current = slotKind;
		// Skip animating on initial mount so opening a session never flashes.
		if (prevKind === null || !slot?.animate || prevKind === slotKind) return;
		const motion = window.matchMedia('(prefers-reduced-motion: reduce)');
		if (motion.matches) return;

		const from = interruptedRef.current ?? {
			widthPx: slotWidthPx(prevKind, host),
			opacity: SLOT_STYLE[prevKind].opacity,
		};
		interruptedRef.current = null;
		const toWidthPx = slotWidthPx(slotKind, host);
		const toOpacity = target.opacity;

		const animation = slot.animate(
			[
				{
					width: `${from.widthPx}px`,
					opacity: from.opacity,
					visibility: 'visible',
				},
				{
					width: `${toWidthPx}px`,
					opacity: toOpacity,
					visibility: 'visible',
				},
			],
			{ duration: 240, easing: 'cubic-bezier(0.16, 1, 0.3, 1)' }
		);
		const stop = () => animation.cancel();
		motion.addEventListener('change', stop, { once: true });
		return () => {
			if (animation.playState === 'running') {
				const style = getComputedStyle(slot);
				const currentWidth = parseFloat(style.width);
				interruptedRef.current = {
					widthPx: Number.isFinite(currentWidth) ? currentWidth : toWidthPx,
					opacity: style.opacity || toOpacity,
				};
			}
			motion.removeEventListener('change', stop);
			animation.cancel();
		};
	}, [slotKind, target.opacity, host]);

	function toggleWide() {
		setPref(expanded ? 'closed' : hasContent ? 'auto' : 'open');
	}

	function openBackgroundDock() {
		const dock = useDockStore.getState();
		dock.setTab('jobs');
		dock.setOpen(true);
		setOpen(false);
		// Avoid showing duplicate background job panels side by side when the card
		// has no todo checklist of its own.
		if (wide && !showTodos) {
			setPref('closed');
		}
	}

	const panelProps: ActivityPanelProps = {
		todos,
		jobs,
		showList,
		showBackground,
		details,
		onToggleDetails: () => setDetails((prev) => !prev),
		onOpenJobs: openBackgroundDock,
	};

	const trigger = (
		<button
			type="button"
			aria-label="会话活动"
			data-active={triggerActive || undefined}
			{...(wide && {
				'aria-expanded': expanded,
				onClick: toggleWide,
			})}
			data-nodrag
			data-tauri-drag-region="false"
			className={cn(
				`relative flex h-7 w-7 flex-none cursor-pointer items-center
				justify-center rounded-sm border border-transparent text-text-secondary
				transition-colors hover:bg-[var(--husk-hover)] hover:text-text-primary
				data-[active]:bg-[var(--husk-hover)] data-[active]:text-text-primary
				motion-reduce:transition-none`,
				FOCUS_RING
			)}
		>
			<TriggerIcon className="h-4 w-4" aria-hidden="true" />
			{dotClass && (
				<span
					aria-hidden="true"
					className={cn(
						'absolute right-1 top-1 h-1.5 w-1.5 rounded-full',
						dotClass
					)}
				/>
			)}
		</button>
	);

	return (
		<>
			{createPortal(
				<div
					ref={slotRef}
					style={target}
					className={cn(
						// The portal can mount before the chat when leaving the welcome page.
						'order-last h-full flex-none overflow-hidden',
						!shown && 'invisible'
					)}
					aria-hidden={!shown}
					inert={!shown}
				>
					{!open && (
						<aside
							aria-label="会话活动"
							style={hasContent ? undefined : EMPTY_CARD}
							className="my-4 w-[var(--activity-width)]
								[--activity-height:calc(100cqh-2rem-2px)]"
						>
							<Card
								className="overflow-hidden rounded-lg border-hairline bg-card
									text-xs text-text-primary shadow-none"
							>
								<ActivityPanel {...panelProps} />
							</Card>
						</aside>
					)}
				</div>,
				host
			)}
			{wide ? (
				<TooltipSimple
					content={expanded ? '收起会话活动' : '展开会话活动'}
					side="bottom"
				>
					{trigger}
				</TooltipSimple>
			) : (
				<Popover open={open} onOpenChange={setOpen}>
					<TooltipSimple content="会话活动" side="bottom" disabled={open}>
						<PopoverTrigger asChild>{trigger}</PopoverTrigger>
					</TooltipSimple>
					<PopoverContent
						aria-label="会话活动"
						style={hasContent ? undefined : EMPTY_CARD}
						align="end"
						sideOffset={6}
						collisionPadding={12}
						className="flex
							max-h-[min(32rem,var(--radix-popover-content-available-height))]
							w-80 max-w-[var(--radix-popover-content-available-width)]
							flex-col overflow-hidden rounded-lg p-0 text-xs text-text-primary
							[--activity-height:min(30rem,calc(var(--radix-popover-content-available-height)-2px))]"
					>
						<ActivityPanel {...panelProps} />
					</PopoverContent>
				</Popover>
			)}
		</>
	);
}
