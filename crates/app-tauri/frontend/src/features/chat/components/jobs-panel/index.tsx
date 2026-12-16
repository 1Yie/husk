// JobsList — the 后台 tab body of the session dock: the session's background
// jobs (`bg_run`), newest first, with their controls and an on-demand log tail.
// Fed by `SessionView.bgJobs` (`husk:bg_jobs` snapshots); logs and controls go
// straight to the host (`bg_logs` / `bg_control`), outside the command pump, so
// a kill lands while a turn is running. The dock owns the frame.

import { useEffect, useState } from 'react';
import {
	ChevronDown,
	ChevronRight,
	CircleCheck,
	CirclePause,
	CircleX,
	Pause,
	Play,
	Square,
	SquareTerminal,
	X,
} from 'lucide-react';
import { toast } from 'sonner';
import { cn } from '@/lib/utils';
import { TooltipSimple } from '@/components/ui/tooltip';
import { Orb } from '@/features/chat/components/agent-orb';
import { Skeleton } from '@/components/ui/skeleton';
import {
	DOCK_CHEVRON_LANE,
	DOCK_GLYPH_LANE,
	DOCK_ICON_BUTTON,
	DOCK_INSET,
	DOCK_ROW,
	DOCK_TEXT_ACTION,
	DockChip,
	DockEmpty,
	DockSummary,
	DockToolbar,
	type DockChipTone,
} from '@/features/chat/components/dock/panel-ui';
import type { BgJob } from '@/features/chat/hooks/stream-view';
import {
	bgJobLogs,
	controlBgJob,
	type BgJobAction,
} from '@/lib/agent-ipc/sessions';
import {
	formatElapsed,
	jobElapsedMs,
	jobStateLabel,
	jobTone,
	type JobTone,
} from '@/lib/bg-jobs';

/** How often an expanded running job's log tail is re-read. */
const LOG_POLL_MS = 2000;

function ToneIcon({ tone }: { tone: JobTone }) {
	const cls = 'h-3.5 w-3.5 flex-none';
	switch (tone) {
		case 'running':
			// B4 in the row, B2 in the pill: the panel shows one job at a time and
			// gets the denser glyph; the pill speaks for the whole session.
			return (
				<Orb
					variant="B4"
					size={14}
					className="flex-none text-sky-600 dark:text-sky-400"
				/>
			);
		case 'paused':
			return <CirclePause className={cn(cls, 'text-neutral-400')} />;
		case 'ok':
			// One step below the other state glyphs, for the same reason as the
			// pill's check: the filled circle reads heavier at an equal size.
			return (
				<CircleCheck className="h-3 w-3 flex-none text-emerald-600 dark:text-emerald-400" />
			);
		case 'failed':
			return (
				<CircleX className={cn(cls, 'text-rose-600 dark:text-rose-400')} />
			);
		default:
			return (
				<Square className={cn(cls, 'text-amber-600 dark:text-amber-400')} />
			);
	}
}

/** One second of wall clock, while anything is running — the rows tick their
 *  clocks from the snapshot instead of asking the host every second. */
function useNow(active: boolean): number {
	const [now, setNow] = useState(() => Date.now());
	useEffect(() => {
		if (!active) return;
		setNow(Date.now());
		const t = setInterval(() => setNow(Date.now()), 1000);
		return () => clearInterval(t);
	}, [active]);
	return now;
}

/** The job's log tail while the row is open — re-read on a timer only while
 *  the job still runs; a finished log does not change. */
function useLogTail(root: string, session: number, job: BgJob, open: boolean) {
	const [tail, setTail] = useState<string | null>(null);
	const [error, setError] = useState<string | null>(null);
	const running = job.state.kind === 'running';
	// A job that just finished gets one last read: its final lines are the ones
	// that say why.
	const settled = job.state.kind === 'done' ? job.state.label : '';
	useEffect(() => {
		if (!open) return;
		let live = true;
		const read = () =>
			void bgJobLogs(root, session, job.id)
				.then((t) => {
					if (!live) return;
					setTail(t);
					setError(null);
				})
				.catch((e) => live && setError(String(e)));
		read();
		const t = running ? setInterval(read, LOG_POLL_MS) : null;
		return () => {
			live = false;
			if (t) clearInterval(t);
		};
	}, [root, session, job.id, open, running, settled]);
	return { tail, error };
}

function ActionButton({
	label,
	onClick,
	disabled,
	children,
}: {
	label: string;
	onClick: () => void;
	disabled?: boolean;
	children: React.ReactNode;
}) {
	return (
		<TooltipSimple content={label} side="top">
			<button
				type="button"
				aria-label={label}
				disabled={disabled}
				onClick={(e) => {
					e.stopPropagation();
					onClick();
				}}
				className={cn(DOCK_ICON_BUTTON, 'h-5 w-5')}
			>
				{children}
			</button>
		</TooltipSimple>
	);
}

const CHIP_TONE: Record<JobTone, DockChipTone> = {
	running: 'sky',
	paused: 'neutral',
	ok: 'emerald',
	failed: 'rose',
	stopped: 'amber',
};

function JobRow({
	job,
	root,
	session,
	now,
	snapshotAt,
	open,
	onToggle,
	onJobs,
}: {
	job: BgJob;
	root: string;
	session: number;
	now: number;
	snapshotAt: number;
	open: boolean;
	onToggle: () => void;
	onJobs: (jobs: BgJob[]) => void;
}) {
	const tone = jobTone(job);
	// A restored row is a record, not a run: the host kept the list, not the
	// process. It still reads, but nothing here can be acted on or tailed.
	const restored = job.restored === true;
	const [busy, setBusy] = useState(false);
	const { tail, error } = useLogTail(root, session, job, open && !restored);
	const act = (action: BgJobAction) => {
		setBusy(true);
		void controlBgJob(root, session, job.id, action)
			.then((r) => onJobs(r.jobs))
			.catch((e) => toast.error(`操作失败：${e}`))
			.finally(() => setBusy(false));
	};
	const live = job.state.kind !== 'done';
	return (
		<div className="w-full">
			<div
				role="button"
				tabIndex={0}
				aria-expanded={open}
				aria-label={`${job.id} ${jobStateLabel(job)}`}
				onClick={onToggle}
				onKeyDown={(e) => {
					if (e.key === 'Enter' || e.key === ' ') {
						e.preventDefault();
						onToggle();
					}
				}}
				className={DOCK_ROW}
			>
				<span className={DOCK_CHEVRON_LANE}>
					{open ? (
						<ChevronDown className="h-3 w-3" />
					) : (
						<ChevronRight className="h-3 w-3" />
					)}
				</span>
				<span className={DOCK_GLYPH_LANE}>
					<ToneIcon tone={tone} />
				</span>
				<span
					className="min-w-0 flex-1 truncate font-mono text-[11px]
						text-text-primary"
					title={job.command}
				>
					{job.command}
				</span>
				{!job.has_own_sink && <DockChip>子代理</DockChip>}
				{/* Controls replace the clock on hover, so the row keeps one width. */}
				<span
					className="flex flex-none items-center gap-0.5
						group-focus-within:hidden group-hover:hidden"
				>
					<span
						className={cn(
							'font-mono text-[10.5px] tabular-nums',
							tone === 'failed'
								? 'text-rose-600 dark:text-rose-400'
								: 'text-text-muted'
						)}
					>
						{live
							? formatElapsed(jobElapsedMs(job, snapshotAt, now))
							: jobStateLabel(job)}
					</span>
				</span>
				<span
					className="hidden flex-none items-center gap-0.5
						group-focus-within:flex group-hover:flex"
				>
					{restored ? (
						// The record has no process behind it — the only thing to do with
						// it is drop it from the list.
						<ActionButton
							label="移除记录"
							disabled={busy}
							onClick={() => act('remove')}
						>
							<X className="h-3 w-3" />
						</ActionButton>
					) : (
						<>
							{job.state.kind === 'running' && (
								<ActionButton
									label="暂停"
									disabled={busy}
									onClick={() => act('pause')}
								>
									<Pause className="h-3 w-3" />
								</ActionButton>
							)}
							{job.state.kind === 'paused' && (
								<ActionButton
									label="继续"
									disabled={busy}
									onClick={() => act('resume')}
								>
									<Play className="h-3 w-3" />
								</ActionButton>
							)}
							{live ? (
								<ActionButton
									label="终止"
									disabled={busy}
									onClick={() => act('kill')}
								>
									<Square className="h-3 w-3" />
								</ActionButton>
							) : (
								<ActionButton
									label="移除"
									disabled={busy}
									onClick={() => act('remove')}
								>
									<X className="h-3 w-3" />
								</ActionButton>
							)}
						</>
					)}
				</span>
			</div>
			{open && (
				<div className="mb-2 ml-6 mr-0.5">
					<div className="mb-1.5 flex flex-wrap items-center gap-1.5">
						<span className="font-mono text-[10.5px] text-text-muted">
							{job.id}
						</span>
						<DockChip tone={CHIP_TONE[tone]}>{jobStateLabel(job)}</DockChip>
						<span
							className="font-mono text-[10.5px] tabular-nums text-text-muted"
						>
							{formatElapsed(jobElapsedMs(job, snapshotAt, now))}
						</span>
					</div>
					{!restored && !error && tail === null ? (
						<div
							className={cn(DOCK_INSET, 'max-h-64 overflow-hidden px-2.5 py-2')}
							role="status"
							aria-label="正在读取后台日志"
							aria-busy="true"
						>
							<div
								className="animate-pulse space-y-2 motion-reduce:animate-none"
								aria-hidden="true"
							>
								<Skeleton className="h-2.5 w-4/5 rounded-sm" />
								<Skeleton className="h-2.5 w-3/5 rounded-sm" />
								<Skeleton className="h-2.5 w-2/3 rounded-sm" />
							</div>
						</div>
					) : (
						<pre
							className={cn(
								DOCK_INSET,
								`max-h-64 select-text overflow-auto whitespace-pre-wrap
									break-words px-2.5 py-2 font-mono text-[10.5px] leading-[1.5]`
							)}
						>
							{restored
								? job.log_tail?.trim() || '（未保存输出）'
								: error
									? `读取日志失败：${error}`
									: tail?.trim() || '（暂无输出）'}
						</pre>
					)}
				</div>
			)}
		</div>
	);
}

/** The 后台 view's body. `onJobs` takes the list a control call returned, so
 *  the row updates before the next snapshot arrives. */
export function JobsList({
	jobs,
	snapshotAt,
	root,
	session,
	onJobs,
}: {
	jobs: BgJob[];
	snapshotAt: number;
	root: string;
	session: number;
	onJobs: (jobs: BgJob[]) => void;
}) {
	const [opened, setOpened] = useState<Set<string>>(new Set());
	const now = useNow(jobs.some((j) => j.state.kind === 'running'));
	const running = jobs.filter((j) => j.state.kind === 'running').length;
	// Newest first: the job that just started is the one being asked about.
	const ordered = [...jobs].reverse();
	// A restored record is finished too, and the host can drop it from the file
	// — so "清除已结束" covers both kinds of ended row.
	const finished = jobs.filter((j) => j.state.kind === 'done');
	const clearFinished = () => {
		void Promise.allSettled(
			finished.map((j) => controlBgJob(root, session, j.id, 'remove'))
		).then((results) => {
			const last = results.reverse().find((r) => r.status === 'fulfilled');
			if (last && last.status === 'fulfilled') onJobs(last.value.jobs);
			if (results.some((r) => r.status === 'rejected'))
				toast.error('部分任务未能移除');
		});
	};
	const toggle = (id: string) =>
		setOpened((prev) => {
			const next = new Set(prev);
			if (next.has(id)) next.delete(id);
			else next.add(id);
			return next;
		});

	return (
		<div className="flex min-h-0 w-full flex-1 flex-col">
			<DockToolbar>
				<DockSummary count={jobs.length} unit="个任务">
					{running > 0 && (
						<span className="text-text-muted">{running} 运行中</span>
					)}
					{finished.length > 0 && (
						<span className="text-text-muted">{finished.length} 已结束</span>
					)}
				</DockSummary>
				{finished.length > 0 && (
					<button
						type="button"
						onClick={clearFinished}
						className={cn(DOCK_TEXT_ACTION, 'ml-auto')}
					>
						清除已结束
					</button>
				)}
			</DockToolbar>
			<div
				data-dock-scroll=""
				className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden"
			>
				<div className="flex w-full flex-col gap-0.5 px-2 pb-3 pt-1.5">
					{jobs.length === 0 ? (
						<DockEmpty
							icon={SquareTerminal}
							title="还没有后台任务"
							hint="用 bg_run 启动的任务会在这里列出"
						/>
					) : (
						ordered.map((job) => (
							<JobRow
								key={job.id}
								job={job}
								root={root}
								session={session}
								now={now}
								snapshotAt={snapshotAt}
								open={opened.has(job.id)}
								onToggle={() => toggle(job.id)}
								onJobs={onJobs}
							/>
						))
					)}
				</div>
			</div>
		</div>
	);
}
