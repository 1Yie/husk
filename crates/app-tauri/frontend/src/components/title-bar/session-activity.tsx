import { useId, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import {
	ArrowRight,
	ChevronDown,
	EyeOff,
	Inbox,
	ListCheck,
	Terminal,
} from '@keyline-icons/react';
import { AnimatedHeight } from '@/components/ui/animated-height';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { useLayoutStore } from '@/app/layout/layout-store';
import {
	Popover,
	PopoverContent,
	PopoverTrigger,
} from '@/components/ui/popover';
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
	INK_OVERLAY_ERROR,
	INK_OVERLAY_SUCCESS,
	INK_OVERLAY_WARNING,
	OVERLAY_DIVIDER,
	SURFACE_OVERLAY_OPEN,
} from '@/lib/theme';
import { cn } from '@/lib/utils';
import { useStatPopover } from './stat-popover';

const OPEN_SLOT = { width: 'calc(var(--activity-width) + 1rem)', opacity: '1' };
const EMPTY_CARD = { width: '10rem' };
const EMPTY_SLOT = { width: `calc(${EMPTY_CARD.width} + 1rem)`, opacity: '1' };
const CLOSED_SLOT = { width: '0px', opacity: '0' };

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
	const summaryId = useId();
	const showList = useLayoutStore((state) => state.activityTodos);
	const showBackground = useLayoutStore((state) => state.activityJobs);
	const [wide, setWide] = useState(false);
	const [details, setDetails] = useState(false);
	const [expanded, setExpanded] = useState(true);
	const showTodos = showList && todos;
	const showJobs = showBackground && jobs.length > 0;
	const hasContent = Boolean(showTodos || showJobs);
	const EmptyIcon = showList || showBackground ? Inbox : EyeOff;
	const ActivityIcon = showTodos ? ListCheck : showJobs ? Terminal : EmptyIcon;
	const shown = wide && expanded;
	const slotRef = useRef<HTMLDivElement>(null);
	const target = !shown ? CLOSED_SLOT : hasContent ? OPEN_SLOT : EMPTY_SLOT;
	const previous = useRef(CLOSED_SLOT);
	const active =
		(showTodos && todos.doneCount < todos.totalCount) ||
		(showJobs && jobs.some((job) => job.state.kind === 'running'));

	useLayoutEffect(() => {
		// Allow 37rem of text, 4rem of gutters and a 16rem card with a 1rem margin.
		const measure = () => {
			const rem = parseFloat(
				getComputedStyle(document.documentElement).fontSize
			);
			setWide(host.clientWidth >= 58 * rem);
		};
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(host);
		return () => observer.disconnect();
	}, [host]);

	useLayoutEffect(() => {
		if (wide && open) setOpen(false);
	}, [wide, open, setOpen]);

	useLayoutEffect(() => {
		if (!showTodos && !showJobs) setDetails(false);
	}, [showTodos, showJobs]);

	// WebKit skips CSS transitions during live window resizing. Animate the
	// flex item's width so the chat receives exactly the space it releases.
	useLayoutEffect(() => {
		const slot = slotRef.current;
		const from = previous.current;
		previous.current = target;
		if (!slot?.animate || from === target) return;
		const motion = window.matchMedia('(prefers-reduced-motion: reduce)');
		if (motion.matches) return;

		const animation = slot.animate(
			[
				{ ...from, visibility: 'visible' },
				{ ...target, visibility: 'visible' },
			],
			{ duration: 300, easing: 'cubic-bezier(0, 0, 0.2, 1)' }
		);
		const stop = () => animation.cancel();
		motion.addEventListener('change', stop, { once: true });
		return () => {
			if (animation.playState === 'running') {
				const { width, opacity } = getComputedStyle(slot);
				previous.current = { width, opacity };
			}
			motion.removeEventListener('change', stop);
			animation.cancel();
		};
	}, [target]);

	function showDetails() {
		const dock = useDockStore.getState();
		dock.setTab('jobs');
		dock.setOpen(true);
		setOpen(false);
	}

	const trigger = (
		<Button
			type="button"
			variant="ghost"
			size="icon-sm"
			aria-label="会话活动"
			{...(wide && {
				'aria-expanded': expanded,
				'data-state': expanded ? 'open' : 'closed',
				onClick: () => setExpanded(!expanded),
			})}
			data-nodrag
			data-tauri-drag-region="false"
			className={cn(
				'relative flex-none text-neutral-600',
				SURFACE_OVERLAY_OPEN
			)}
		>
			<ActivityIcon aria-hidden />
			{active && (
				<span
					aria-hidden
					className="absolute right-1 top-1 h-1.5 w-1.5 rounded-full bg-accent"
				/>
			)}
		</Button>
	);

	const current = showTodos
		? (todos.items.find((task) => task.status === 'in_progress') ??
			todos.items.find((task) => task.status === 'pending'))
		: undefined;
	const running = jobs.filter((job) => job.state.kind === 'running').length;
	const paused = jobs.filter((job) => job.state.kind === 'paused').length;
	const failed = jobs.filter((job) => jobTone(job) === 'failed').length;
	const jobSummary = showJobs && (
		<span
			className={cn(
				'flex w-full items-center gap-2 text-xs leading-5 text-text-secondary',
				showTodos && !open && 'bg-panel px-3.5 py-2',
				showTodos && open && 'pt-2.5'
			)}
		>
			<span
				className="flex size-4 shrink-0 items-center justify-center"
				aria-hidden
			>
				{running ? (
					<Orb
						variant="B2"
						size={16}
						className="text-sky-700 dark:text-sky-300"
					/>
				) : (
					<Terminal className="size-3.5" />
				)}
			</span>
			{showTodos && <span className="shrink-0">后台任务</span>}
			<span
				className={cn(
					'flex min-w-0 gap-2.5 whitespace-nowrap tabular-nums',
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
					<TruncatedText text={`${paused} 已暂停`} className="truncate" />
				)}
				{failed > 0 && (
					<span className={cn('shrink-0', INK_OVERLAY_ERROR)}>
						{failed} 失败
					</span>
				)}
				{!running && !paused && !failed && <span>{jobs.length} 已结束</span>}
			</span>
		</span>
	);

	const openJobs = (
		<Button
			type="button"
			variant="ghost"
			size="sm"
			onClick={showDetails}
			className="ml-auto gap-1 text-text-secondary"
		>
			打开后台 <ArrowRight className="size-3.5" aria-hidden />
		</Button>
	);

	const content = (
		<AnimatedHeight className="min-h-0">
			{hasContent ? (
				<div className="flex max-h-[var(--activity-height)] flex-col">
					<button
						type="button"
						aria-label={details ? '返回活动概况' : '查看活动详情'}
						aria-expanded={details}
						aria-describedby={details ? undefined : summaryId}
						onClick={() => setDetails(!details)}
						className="group/activity flex w-full shrink-0 cursor-pointer
							flex-col text-left focus-visible:outline-none"
					>
						<span
							className={cn(
								'flex w-full flex-col gap-2.5',
								!open && 'px-3.5 pt-3',
								!open && details && 'pb-2'
							)}
						>
							<span className="flex items-center gap-2 text-xs leading-5">
								<ActivityIcon
									className={cn(
										'size-4 shrink-0',
										showTodos
											? 'text-emerald-600 dark:text-emerald-400'
											: 'text-text-secondary'
									)}
									aria-hidden
								/>
								<span className="font-medium text-text-secondary">
									{showTodos ? '任务清单' : '后台任务'}
								</span>
								<span
									className="ml-auto font-mono text-[11px] tabular-nums
										text-text-secondary"
								>
									{showTodos
										? `${todos.doneCount}/${todos.totalCount}`
										: jobs.length}
								</span>
								<span
									aria-hidden
									className={cn(
										`flex size-6 shrink-0 items-center justify-center rounded-md
											text-text-secondary transition-colors
											group-hover/activity:bg-[var(--husk-overlay-highlight)]
											group-hover/activity:text-text-primary
											group-focus-visible/activity:ring-2
											group-focus-visible/activity:ring-accent
											motion-reduce:transition-none`,
										open ? 'group-focus-visible/activity:ring-inset' : '-my-0.5'
									)}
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
							{showTodos && (
								<TodoProgress
									done={todos.doneCount}
									total={todos.totalCount}
									className="h-1 w-full"
								/>
							)}
						</span>
						{!details && (
							<span
								id={summaryId}
								className={cn(
									'flex w-full min-w-0 flex-col',
									!showTodos && (open ? 'pt-2.5' : 'px-3.5 pb-3 pt-2')
								)}
							>
								{showTodos && (
									<span
										className={cn(
											`flex items-start gap-2 py-3 text-[13px] font-medium
												leading-5 text-text-primary`,
											!open && 'px-3.5',
											open && !showJobs && 'pb-0'
										)}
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
					{details && (
						<div
							className={cn(
								`flex min-h-0 flex-col gap-2.5 overflow-y-auto
									overscroll-contain`,
								open ? 'pt-2' : 'px-3.5 pb-3'
							)}
							role="region"
							aria-label="活动详情"
							tabIndex={0}
						>
							{showTodos && (
								<section aria-label="任务清单">
									<TodoRows items={todos.items} compact />
								</section>
							)}
							{showTodos && showJobs && (
								<div className={cn('h-px shrink-0', OVERLAY_DIVIDER)} />
							)}
							{showJobs && (
								<section aria-label="后台任务">
									{showTodos && (
										<div className="flex items-center gap-2">
											<h3
												className="flex items-center gap-2 font-medium
													text-text-secondary"
											>
												<Terminal className="size-4 shrink-0" aria-hidden />
												后台任务
											</h3>
											{openJobs}
										</div>
									)}
									<ul>
										{jobs.map((job) => {
											const tone = jobTone(job);
											return (
												<li
													key={job.id}
													className="flex min-w-0 items-baseline gap-2 py-1.5
														leading-5"
												>
													<TruncatedText
														wrapTooltip
														className="min-w-0 flex-1 select-text truncate
															font-mono text-[11.5px]"
														text={job.command}
													/>
													<TruncatedText
														wrapTooltip
														text={jobStateLabel(job)}
														className={cn('max-w-[45%] truncate text-right', {
															[INK_OVERLAY_ERROR]: tone === 'failed',
															[INK_OVERLAY_SUCCESS]: tone === 'ok',
															[INK_OVERLAY_WARNING]: tone === 'paused',
															'text-text-secondary': tone === 'stopped',
														})}
													/>
												</li>
											);
										})}
									</ul>
									{!showTodos && <div className="mt-1 flex">{openJobs}</div>}
								</section>
							)}
						</div>
					)}
				</div>
			) : (
				<p
					className={cn(
						'flex items-center justify-center gap-2 text-text-secondary',
						!open && 'p-4'
					)}
				>
					<EmptyIcon aria-hidden className="size-4 shrink-0" />
					{showList || showBackground ? '暂无会话活动' : '已隐藏所有活动'}
				</p>
			)}
		</AnimatedHeight>
	);

	return (
		<>
			{createPortal(
				<div
					ref={slotRef}
					style={target}
					className={cn(
						'h-full flex-none overflow-hidden',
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
							<Card className="overflow-hidden text-xs shadow-none">
								{content}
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
					<TooltipSimple content="会话活动" side="bottom">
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
							w-[23rem] max-w-[var(--radix-popover-content-available-width)]
							flex-col text-xs text-neutral-800
							[--activity-height:min(29rem,calc(var(--radix-popover-content-available-height)-2.25rem))]"
					>
						{content}
					</PopoverContent>
				</Popover>
			)}
		</>
	);
}
