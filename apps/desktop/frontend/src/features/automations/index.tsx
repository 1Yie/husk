import { ManagementLayout } from '@/app/layout/management-layout';
// Automations overlay — mirrors SettingsPage + McpPane/PluginsPane/SubagentPane
// layout, spacing, toolbar density and expandable ItemRow grammar.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
	CalendarClock,
	Clock,
	History,
	Hourglass,
	Play,
	Plus,
	RefreshCw,
	Shield,
	Square,
	SquarePen,
	X,
} from '@keyline-icons/react';
import { Collapsible, CollapsibleContent } from '@/components/ui/collapsible';
import { Button } from '@/components/ui/button';
import { DateField } from '@/components/ui/date-field';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonKvRows } from '@/components/ui/skeleton';
import { TooltipSimple } from '@/components/ui/tooltip';
import { DeleteButton } from '@/features/settings/components/delete-button';
import { FormDialog } from '@/features/settings/components/form-dialog';
import {
	Chip,
	ChipGroup,
	EmptyState,
	Field,
	ItemDetail,
	ItemIcon,
	ItemRow,
	PaneToolbar,
	ScopeTabs,
	SearchBox,
	SettingSelect,
	Tag,
	matchQuery,
} from '@/features/settings/components';
import {
	deleteAutomation,
	listAutomationRuns,
	listAutomations,
	runAutomationNow,
	saveAutomation,
	toggleAutomation,
	stopAutomation,
	type AutomationListResponse,
	type AutomationRun,
	type AutomationRunStatus,
	type AutomationTask,
	type MisfirePolicy,
	type SaveAutomationInput,
	type ScheduleKind,
} from '@/lib/agent-ipc/automations';
import { onCoreChange } from '@/lib/agent-ipc/events';
import { toast } from '@/lib/toast';
import { cn } from '@/lib/utils';

type Tab = 'tasks' | 'runs';
type TaskScope = 'all' | 'enabled' | 'paused';
type RunScope = 'all' | 'succeeded' | 'failed' | 'active';

const INTERVAL_PRESETS = [
	{ value: '300', label: '每 5 分钟' },
	{ value: '900', label: '每 15 分钟' },
	{ value: '1800', label: '每 30 分钟' },
	{ value: '3600', label: '每 1 小时' },
	{ value: '21600', label: '每 6 小时' },
	{ value: '43200', label: '每 12 小时' },
	{ value: '86400', label: '每天' },
];

const PERMISSION_OPTIONS = [
	{ value: 'dontAsk', label: '不询问（默认，仅只读）' },
	{ value: 'acceptEdits', label: '接受编辑（常规修改自动执行）' },
	{ value: 'auto', label: '自动（高风险仍需确认）' },
];

const MISFIRE_OPTIONS = [
	{ value: 'skip', label: '跳过过期触发（默认）' },
	{ value: 'run_latest', label: '补跑最近一次' },
];

function permissionLabel(mode: string): string {
	switch (mode) {
		case 'dontAsk':
			return '只读不询问';
		case 'acceptEdits':
			return '接受编辑';
		case 'auto':
			return '自动';
		default:
			return mode;
	}
}

function formatUnix(sec?: number | null): string {
	if (!sec) return '—';
	return new Intl.DateTimeFormat('zh-CN', {
		month: '2-digit',
		day: '2-digit',
		hour: '2-digit',
		minute: '2-digit',
		hour12: false,
	}).format(new Date(sec * 1000));
}

function formatDuration(
	start?: number | null,
	end?: number | null
): string | null {
	if (!start || !end || end < start) return null;
	const secs = end - start;
	if (secs < 60) return `${secs} 秒`;
	const mins = Math.floor(secs / 60);
	const rem = secs % 60;
	return rem ? `${mins} 分 ${rem} 秒` : `${mins} 分钟`;
}

function scheduleTag(schedule: ScheduleKind): { label: string; mono: boolean } {
	if (schedule.kind === 'cron') return { label: schedule.expr, mono: true };
	if (schedule.kind === 'at') {
		const d = new Date(schedule.run_at);
		return {
			label: Number.isNaN(d.getTime())
				? schedule.run_at
				: `单次 ${formatUnix(Math.floor(d.getTime() / 1000))}`,
			mono: false,
		};
	}
	if (schedule.interval_secs % 86400 === 0) {
		return { label: `每 ${schedule.interval_secs / 86400} 天`, mono: false };
	}
	if (schedule.interval_secs % 3600 === 0) {
		return { label: `每 ${schedule.interval_secs / 3600} 小时`, mono: false };
	}
	return {
		label: `每 ${Math.round(schedule.interval_secs / 60)} 分钟`,
		mono: false,
	};
}

function statusMeta(status?: AutomationRunStatus | null): {
	label: string;
	tone: 'neutral' | 'success' | 'warn' | 'danger';
	icon: 'idle' | 'success' | 'warn' | 'danger';
} {
	switch (status) {
		case 'succeeded':
			return { label: '成功', tone: 'success', icon: 'success' };
		case 'failed':
			return { label: '失败', tone: 'danger', icon: 'danger' };
		case 'running':
			return { label: '运行中', tone: 'warn', icon: 'warn' };
		case 'planned':
			return { label: '准备中', tone: 'neutral', icon: 'idle' };
		case 'waiting_approval':
			return { label: '待确认', tone: 'warn', icon: 'warn' };
		case 'cancelled':
			return { label: '已停止', tone: 'warn', icon: 'warn' };
		case 'interrupted':
			return { label: '已中断', tone: 'danger', icon: 'danger' };
		case 'skipped':
			return { label: '已跳过', tone: 'neutral', icon: 'idle' };
		default:
			return { label: '未运行', tone: 'neutral', icon: 'idle' };
	}
}

function toLocalDateTimeInput(iso?: string): string {
	const d = iso ? new Date(iso) : new Date(Date.now() + 3600_000);
	if (Number.isNaN(d.getTime())) return '';
	const pad = (n: number) => String(n).padStart(2, '0');
	return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function isFailedStatus(status: AutomationRunStatus): boolean {
	return status === 'failed' || status === 'interrupted';
}

function isActiveStatus(status: AutomationRunStatus): boolean {
	return (
		status === 'planned' ||
		status === 'running' ||
		status === 'waiting_approval'
	);
}

export function AutomationsPage({
	workspaces,
	defaultWorkspace,
	onClose,
	onOpenSession,
}: {
	workspaces: { root: string; name: string }[];
	defaultWorkspace?: string;
	onClose: () => void;
	onOpenSession: (root: string, id: number) => void;
}) {
	const [tab, setTab] = useState<Tab>('tasks');
	const [taskScope, setTaskScope] = useState<TaskScope>('all');
	const [runScope, setRunScope] = useState<RunScope>('all');
	const [runTaskFilter, setRunTaskFilter] = useState<string | null>(null);
	const [query, setQuery] = useState('');
	const [expandedTask, setExpandedTask] = useState<string | null>(null);
	const [expandedRun, setExpandedRun] = useState<string | null>(null);
	const [loading, setLoading] = useState(true);
	const [reloading, setReloading] = useState(false);
	const [supported, setSupported] = useState(true);
	const [loadError, setLoadError] = useState<string | null>(null);
	const [systemTz, setSystemTz] = useState('UTC');
	const [tasks, setTasks] = useState<AutomationTask[]>([]);
	const [active, setActive] = useState<AutomationListResponse['active_runs']>(
		{}
	);
	const latest = useRef(0);
	const [runningIds, setRunningIds] = useState<string[]>([]);
	const [runs, setRuns] = useState<AutomationRun[]>([]);
	const [editing, setEditing] = useState<AutomationTask | 'new' | null>(null);

	const refresh = useCallback(async (manual = false) => {
		const seq = ++latest.current;
		if (manual) setReloading(true);
		try {
			const [taskRes, runRes] = await Promise.all([
				listAutomations(),
				listAutomationRuns(undefined, 100),
			]);
			if (seq !== latest.current) return;

			setActive(taskRes.active_runs ?? {});
			setSupported(taskRes.supported);
			setTasks(taskRes.tasks);
			setRunningIds(taskRes.running_ids);
			setSystemTz(taskRes.system_timezone || 'UTC');
			setLoadError(taskRes.load_error ?? null);
			setRuns(runRes.runs);
		} catch (e) {
			toast.error('读取自动任务失败', { description: String(e) });
		} finally {
			setLoading(false);
			if (manual) setReloading(false);
		}
	}, []);

	useEffect(() => {
		void refresh();
		const stop = onCoreChange((change) => {
			if (change.control === 'automations') void refresh();
		});
		return () => {
			void stop.then((fn) => fn());
		};
	}, [refresh]);

	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			if (e.key === 'Escape' && !e.defaultPrevented && !editing) onClose();
		};
		window.addEventListener('keydown', onKey);
		return () => window.removeEventListener('keydown', onKey);
	}, [editing, onClose]);

	const taskCounts = useMemo(
		() => ({
			all: tasks.length,
			enabled: tasks.filter((t) => t.enabled).length,
			paused: tasks.filter((t) => !t.enabled).length,
		}),
		[tasks]
	);

	const scopedRuns = useMemo(
		() =>
			runTaskFilter ? runs.filter((r) => r.task_id === runTaskFilter) : runs,
		[runs, runTaskFilter]
	);

	const runCounts = useMemo(
		() => ({
			all: scopedRuns.length,
			succeeded: scopedRuns.filter((r) => r.status === 'succeeded').length,
			failed: scopedRuns.filter((r) => isFailedStatus(r.status)).length,
			active: scopedRuns.filter((r) => isActiveStatus(r.status)).length,
		}),
		[scopedRuns]
	);

	const filteredTasks = useMemo(
		() =>
			tasks.filter(
				(t) =>
					(taskScope === 'all' ||
						(taskScope === 'enabled' ? t.enabled : !t.enabled)) &&
					matchQuery(query, t.name, t.prompt, t.workspace)
			),
		[tasks, taskScope, query]
	);

	const filteredRuns = useMemo(
		() =>
			scopedRuns.filter(
				(r) =>
					(runScope === 'all' ||
						(runScope === 'succeeded'
							? r.status === 'succeeded'
							: runScope === 'failed'
								? isFailedStatus(r.status)
								: isActiveStatus(r.status))) &&
					matchQuery(query, r.task_name, r.workspace, r.error ?? '', r.run_id)
			),
		[scopedRuns, runScope, query]
	);

	const activeTaskFilterName = runTaskFilter
		? (tasks.find((t) => t.id === runTaskFilter)?.name ??
			runs.find((r) => r.task_id === runTaskFilter)?.task_name ??
			runTaskFilter)
		: null;

	const projectName = (root: string) =>
		workspaces.find((w) => w.root === root)?.name ??
		root.split(/[\\/]/).pop() ??
		root;

	const stopButton = (id: string, runId: string) => {
		const stopping = active[id]?.stopping;
		return (
			<Button
				size="sm"
				variant="outline"
				className="h-6 gap-1 px-2 text-xs"
				disabled={stopping}
				aria-label="停止本次运行"
				onClick={async () => {
					try {
						await stopAutomation(id, runId);
					} catch (e) {
						toast.error('停止失败', { description: String(e) });
					}
					await refresh();
				}}
			>
				<Square className="size-3 fill-current" />
				{stopping ? '停止中' : '停止'}
			</Button>
		);
	};
	const handleToggle = async (task: AutomationTask, enabled: boolean) => {
		try {
			await toggleAutomation(task.id, enabled);
			await refresh();
		} catch (e) {
			toast.error(enabled ? '启用失败' : '暂停失败', {
				description: String(e),
			});
		}
	};

	const handleRunNow = async (task: AutomationTask) => {
		try {
			await runAutomationNow(task.id);
			toast.success(`已触发「${task.name}」`);
			await refresh();
		} catch (e) {
			toast.error('运行失败', { description: String(e) });
		}
	};

	const handleDelete = async (task: AutomationTask) => {
		try {
			await deleteAutomation(task.id);
			toast.success('已删除任务');
			await refresh();
		} catch (e) {
			toast.error('删除失败', { description: String(e) });
		}
	};

	const canCreate = supported && workspaces.length > 0 && !loadError;

	const navItems: { key: Tab; label: string; icon: React.ReactNode }[] = [
		{
			key: 'tasks',
			label: '任务列表',
			icon: <CalendarClock className="h-4 w-4 shrink-0" />,
		},
		{
			key: 'runs',
			label: '运行记录',
			icon: <History className="h-4 w-4 shrink-0" />,
		},
	];

	return (
		<>
			<ManagementLayout
				title="自动任务"
				heading={tab === 'tasks' ? '自动任务' : '运行记录'}
				navItems={navItems}
				tab={tab}
				setTab={setTab}
				onClose={onClose}
			>
				{loadError && (
					<div
						role="alert"
						className="mb-4 rounded-lg border border-red-200 bg-red-500/10 px-3
							py-2 text-xs text-red-700 dark:border-red-900/60
							dark:text-red-300"
					>
						{loadError}
					</div>
				)}

				<div className="flex flex-col gap-3">
					<PaneToolbar>
						{tab === 'tasks' ? (
							<ScopeTabs
								value={taskScope}
								onChange={setTaskScope}
								options={[
									{
										value: 'all',
										label: '全部',
										count: loading ? undefined : taskCounts.all,
									},
									{
										value: 'enabled',
										label: '启用',
										count: loading ? undefined : taskCounts.enabled,
									},
									{
										value: 'paused',
										label: '已暂停',
										count: loading ? undefined : taskCounts.paused,
									},
								]}
							/>
						) : (
							<ScopeTabs
								value={runScope}
								onChange={setRunScope}
								options={[
									{
										value: 'all',
										label: '全部',
										count: loading ? undefined : runCounts.all,
									},
									{
										value: 'succeeded',
										label: '成功',
										count: loading ? undefined : runCounts.succeeded,
									},
									{
										value: 'failed',
										label: '失败',
										count: loading ? undefined : runCounts.failed,
									},
									{
										value: 'active',
										label: '进行中',
										count: loading ? undefined : runCounts.active,
									},
								]}
							/>
						)}
						<SearchBox
							value={query}
							onChange={setQuery}
							placeholder={
								tab === 'tasks' ? '搜索名称、指令或工作区' : '搜索任务或原因'
							}
						/>
						<Button
							size="sm"
							variant="outline"
							className="h-7 shrink-0 gap-1.5 text-xs"
							disabled={reloading}
							onClick={() => void refresh(true)}
						>
							<RefreshCw
								className={cn('h-3.5 w-3.5', reloading && 'animate-spin')}
								aria-hidden="true"
							/>
							刷新
						</Button>
						{tab === 'tasks' && (
							<Button
								size="sm"
								variant="outline"
								className="h-7 shrink-0 gap-1.5 text-xs"
								disabled={!canCreate}
								onClick={() => setEditing('new')}
							>
								<Plus className="h-3.5 w-3.5" aria-hidden="true" /> 添加
							</Button>
						)}
					</PaneToolbar>

					{tab === 'runs' && activeTaskFilterName && (
						<div className="flex items-center gap-2 text-xs text-neutral-500">
							<span>筛选任务：</span>
							<span
								className="border-hairline inline-flex items-center gap-1
									rounded-md border bg-[var(--husk-bg)] px-2 py-0.5
									text-neutral-700"
							>
								{activeTaskFilterName}
								<button
									type="button"
									aria-label="清除任务筛选"
									className="cursor-pointer text-neutral-400
										hover:text-neutral-700"
									onClick={() => setRunTaskFilter(null)}
								>
									<X className="h-3 w-3" />
								</button>
							</span>
						</div>
					)}

					<KvList>
						<KvListContent>
							{loading ? (
								<SkeletonKvRows rows={3} />
							) : tab === 'tasks' ? (
								filteredTasks.length ? (
									filteredTasks.map((task) => {
										const running = runningIds.includes(task.id);
										const current = active[task.id];
										const sched = scheduleTag(task.schedule);
										const meta = statusMeta(
											running ? 'running' : task.last_status
										);
										const latestError =
											!running &&
											task.last_status &&
											isFailedStatus(task.last_status)
												? runs.find(
														(r) =>
															r.task_id === task.id &&
															r.session_id === task.last_session_id
													)?.error
												: undefined;
										return (
											<Collapsible
												key={task.id}
												open={expandedTask === task.id}
												onOpenChange={(v) =>
													setExpandedTask(v ? task.id : null)
												}
											>
												<ItemRow
													wrapTags
													expanded={expandedTask === task.id}
													icon={
														<ItemIcon
															status={
																running
																	? 'warn'
																	: !task.enabled
																		? 'idle'
																		: meta.icon
															}
														>
															<Clock className="h-4 w-4" />
														</ItemIcon>
													}
													title={task.name}
													tags={
														<>
															<Tag mono={sched.mono}>{sched.label}</Tag>
															<Tag>{projectName(task.workspace)}</Tag>
															{running && (
																<Tag tone="warn">
																	{current?.stopping ? '停止中' : '运行中'}
																</Tag>
															)}
															{!task.enabled ? (
																<Tag>已暂停</Tag>
															) : !running && task.last_status ? (
																<Tag tone={meta.tone}>{meta.label}</Tag>
															) : null}
														</>
													}
													description={
														latestError ? (
															<span
																className="text-red-500"
																title={latestError}
															>
																{latestError}
															</span>
														) : task.enabled && task.next_run_at ? (
															`下次执行 ${formatUnix(task.next_run_at)}`
														) : task.last_run_at ? (
															`上次执行 ${formatUnix(task.last_run_at)}`
														) : undefined
													}
													meta={task.prompt}
													actions={
														<>
															{current ? (
																stopButton(task.id, current.run_id)
															) : (
																<TooltipSimple content="立即运行">
																	<Button
																		variant="ghost"
																		size="icon"
																		className="h-6 w-6"
																		aria-label="立即运行"
																		disabled={running || !!loadError}
																		onClick={() => void handleRunNow(task)}
																	>
																		<Play className="h-3.5 w-3.5" />
																	</Button>
																</TooltipSimple>
															)}
															<TooltipSimple content="编辑">
																<Button
																	variant="ghost"
																	size="icon"
																	className="h-6 w-6"
																	aria-label="编辑任务"
																	disabled={!!loadError}
																	onClick={() => setEditing(task)}
																>
																	<SquarePen className="h-3.5 w-3.5" />
																</Button>
															</TooltipSimple>
															<DeleteButton
																busy={running}
																confirmTitle="删除自动任务"
																confirmDescription={`确定删除「${task.name}」吗？已有会话记录不会删除。`}
																onConfirm={() => void handleDelete(task)}
															/>
															<div className="ml-1 flex items-center">
																<Switch
																	title={
																		task.enabled
																			? '暂停定时执行'
																			: '启用定时执行'
																	}
																	checked={task.enabled}
																	disabled={!!loadError}
																	aria-label={`启用 ${task.name}`}
																	onCheckedChange={(v) =>
																		void handleToggle(task, v)
																	}
																/>
															</div>
														</>
													}
												/>
												<CollapsibleContent>
													<ItemDetail>
														<ChipGroup label="策略">
															<Chip icon={<Shield className="h-3 w-3" />}>
																{permissionLabel(task.permission_mode)}
															</Chip>
															<Chip icon={<Clock className="h-3 w-3" />}>
																{task.timezone}
															</Chip>
															<Chip icon={<Hourglass className="h-3 w-3" />}>
																超时 {task.timeout_secs} 秒
															</Chip>
															<Chip>
																{task.misfire === 'skip'
																	? '跳过过期触发'
																	: '补跑最近一次'}
															</Chip>
															{task.consecutive_failures > 0 && (
																<Chip>
																	连续失败 {task.consecutive_failures}/
																	{task.max_failures}
																</Chip>
															)}
														</ChipGroup>
														<div
															className="border-hairline rounded-md border
																bg-[var(--husk-bg)] px-3 py-2 text-xs
																leading-relaxed whitespace-pre-wrap
																text-neutral-700"
														>
															{task.prompt}
														</div>
														<div className="flex flex-wrap items-center gap-2">
															{task.last_session_id && (
																<Button
																	size="sm"
																	variant="outline"
																	className="h-7 text-xs"
																	onClick={() => {
																		onClose();
																		onOpenSession(
																			task.workspace,
																			task.last_session_id!
																		);
																	}}
																>
																	查看上次会话
																</Button>
															)}
															<Button
																size="sm"
																variant="ghost"
																className="h-7 text-xs"
																onClick={() => {
																	setRunTaskFilter(task.id);
																	setRunScope('all');
																	setQuery('');
																	setTab('runs');
																}}
															>
																查看运行记录
															</Button>
														</div>
													</ItemDetail>
												</CollapsibleContent>
											</Collapsible>
										);
									})
								) : (
									<EmptyState
										icon={<CalendarClock className="h-4 w-4" />}
										title={
											query.trim() || taskScope !== 'all'
												? '没有匹配的自动任务'
												: workspaces.length === 0
													? '请先添加项目工作区'
													: '暂无自动任务'
										}
										description={
											query.trim() || taskScope !== 'all'
												? '调整搜索词或切换状态查看'
												: '按固定间隔、Cron 或指定时间在独立会话中执行任务'
										}
									/>
								)
							) : filteredRuns.length ? (
								filteredRuns.map((run) => {
									const meta = statusMeta(run.status);
									const duration = formatDuration(
										run.started_at,
										run.finished_at
									);
									return (
										<Collapsible
											key={run.run_id}
											open={expandedRun === run.run_id}
											onOpenChange={(v) =>
												setExpandedRun(v ? run.run_id : null)
											}
										>
											<ItemRow
												wrapTags
												expanded={expandedRun === run.run_id}
												icon={
													<ItemIcon status={meta.icon}>
														<History className="h-4 w-4" />
													</ItemIcon>
												}
												title={run.task_name}
												tags={
													<>
														<Tag tone={meta.tone}>{meta.label}</Tag>
														<Tag>
															{run.trigger === 'manual' ? '手动' : '定时'}
														</Tag>
														<Tag>{projectName(run.workspace)}</Tag>
														{duration && (
															<Tag className="tabular-nums">{duration}</Tag>
														)}
													</>
												}
												description={
													run.error ? (
														<span
															className={cn(
																isFailedStatus(run.status) && 'text-red-500'
															)}
															title={run.error}
														>
															{run.error}
														</span>
													) : undefined
												}
												meta={formatUnix(run.started_at ?? run.scheduled_for)}
												actions={
													<>
														{active[run.task_id]?.run_id === run.run_id &&
															stopButton(run.task_id, run.run_id)}
														{run.session_id ? (
															<Button
																size="sm"
																variant="outline"
																className="h-7 text-xs"
																onClick={() => {
																	onClose();
																	onOpenSession(run.workspace, run.session_id!);
																}}
															>
																查看会话
															</Button>
														) : undefined}
													</>
												}
											/>
											<CollapsibleContent>
												<ItemDetail>
													<ChipGroup label="详情">
														<Chip>{run.run_id}</Chip>
														<Chip>计划 {formatUnix(run.scheduled_for)}</Chip>
														{run.started_at && (
															<Chip>开始 {formatUnix(run.started_at)}</Chip>
														)}
														{run.finished_at && (
															<Chip>结束 {formatUnix(run.finished_at)}</Chip>
														)}
													</ChipGroup>
													<span
														className="font-mono text-[11px] break-all
															text-neutral-500"
													>
														{run.workspace}
													</span>
													{run.error && (
														<div
															className="border-hairline rounded-md border
																bg-[var(--husk-bg)] px-3 py-2 text-xs
																leading-relaxed whitespace-pre-wrap
																text-neutral-700"
														>
															{run.error}
														</div>
													)}
												</ItemDetail>
											</CollapsibleContent>
										</Collapsible>
									);
								})
							) : (
								<EmptyState
									icon={<History className="h-4 w-4" />}
									title={
										query.trim() || runScope !== 'all' || runTaskFilter
											? '没有匹配的运行记录'
											: '暂无运行记录'
									}
									description={
										query.trim() || runScope !== 'all' || runTaskFilter
											? '调整搜索词或清除筛选后查看'
											: '任务触发或手动运行后，记录会保留在这里'
									}
								/>
							)}
						</KvListContent>
					</KvList>
				</div>
			</ManagementLayout>
			{editing && (
				<AutomationFormDialog
					initial={editing === 'new' ? undefined : editing}
					workspaces={workspaces}
					defaultWorkspace={defaultWorkspace ?? workspaces[0]?.root ?? ''}
					systemTz={systemTz}
					onClose={() => setEditing(null)}
					onSaved={async () => {
						setEditing(null);
						await refresh();
					}}
				/>
			)}
		</>
	);
}

function AutomationFormDialog({
	initial,
	workspaces,
	defaultWorkspace,
	systemTz,
	onClose,
	onSaved,
}: {
	initial?: AutomationTask;
	workspaces: { root: string; name: string }[];
	defaultWorkspace: string;
	systemTz: string;
	onClose: () => void;
	onSaved: () => Promise<void>;
}) {
	const [name, setName] = useState(initial?.name ?? '');
	const [prompt, setPrompt] = useState(initial?.prompt ?? '');
	const [workspace, setWorkspace] = useState(
		initial?.workspace ?? defaultWorkspace
	);
	const [kind, setKind] = useState<ScheduleKind['kind']>(
		initial?.schedule.kind ?? 'every'
	);
	const [intervalSecs, setIntervalSecs] = useState(
		initial?.schedule.kind === 'every'
			? String(initial.schedule.interval_secs)
			: '3600'
	);
	const [cronExpr, setCronExpr] = useState(
		initial?.schedule.kind === 'cron' ? initial.schedule.expr : '0 9 * * 1-5'
	);
	const [runAt, setRunAt] = useState(
		initial?.schedule.kind === 'at'
			? toLocalDateTimeInput(initial.schedule.run_at)
			: toLocalDateTimeInput()
	);
	const [timezone, setTimezone] = useState(initial?.timezone ?? systemTz);
	const [permissionMode, setPermissionMode] = useState(
		initial?.permission_mode ?? 'dontAsk'
	);
	const [misfire, setMisfire] = useState<MisfirePolicy>(
		initial?.misfire ?? 'skip'
	);
	const [timeoutSecs, setTimeoutSecs] = useState(
		String(initial?.timeout_secs ?? 600)
	);
	const [saving, setSaving] = useState(false);

	const submit = async () => {
		let schedule: ScheduleKind;
		if (kind === 'every') {
			schedule = {
				kind: 'every',
				interval_secs: Number(intervalSecs) || 3600,
			};
		} else if (kind === 'cron') {
			schedule = { kind: 'cron', expr: cronExpr.trim() };
		} else {
			const parsed = new Date(runAt);
			if (Number.isNaN(parsed.getTime())) {
				toast.error('请选择有效的执行时间');
				return;
			}
			schedule = { kind: 'at', run_at: parsed.toISOString() };
		}
		const payload: SaveAutomationInput = {
			id: initial?.id,
			expected_enabled: initial?.enabled,
			name: name.trim(),
			prompt: prompt.trim(),
			workspace,
			schedule,
			timezone: timezone.trim() || systemTz,
			enabled: initial?.enabled ?? true,
			permission_mode: permissionMode,
			misfire,
			timeout_secs: Math.max(30, Math.min(3600, Number(timeoutSecs) || 600)),
		};
		setSaving(true);
		try {
			await saveAutomation(payload);
			toast.success(initial ? '已更新任务' : '已创建任务');
			await onSaved();
		} catch (e) {
			toast.error('保存失败', { description: String(e) });
		} finally {
			setSaving(false);
		}
	};

	return (
		<FormDialog
			open
			onOpenChange={(open) => {
				if (!open) onClose();
			}}
			title={initial ? '编辑自动任务' : '添加自动任务'}
			width="lg"
			busy={saving}
			disabled={!name.trim() || !prompt.trim() || !workspace}
			submitLabel={initial ? '保存' : '添加'}
			busyLabel={initial ? '保存中…' : '添加中…'}
			onSubmit={() => void submit()}
		>
			<div className="flex flex-col gap-3 py-1">
				<div className="grid grid-cols-1 gap-3 sm:grid-cols-[1fr_14rem]">
					<Field label="名称">
						<Input
							value={name}
							maxLength={80}
							onChange={(e) => setName(e.target.value)}
							placeholder="工作日晨间依赖检查"
							className="h-8 text-xs"
						/>
					</Field>
					<Field label="工作区">
						<SettingSelect
							value={workspace}
							onChange={setWorkspace}
							options={workspaces.map((w) => ({
								value: w.root,
								label: w.name,
							}))}
							ariaLabel="工作区"
						/>
					</Field>
				</div>
				<div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
					<Field label="触发方式">
						<SettingSelect
							value={kind}
							onChange={(v) => setKind(v as ScheduleKind['kind'])}
							options={[
								{ value: 'every', label: '固定间隔' },
								{ value: 'cron', label: 'Cron 表达式' },
								{ value: 'at', label: '单次时间' },
							]}
							ariaLabel="触发方式"
						/>
					</Field>
					{kind === 'every' ? (
						<Field label="执行间隔">
							<SettingSelect
								value={intervalSecs}
								onChange={setIntervalSecs}
								options={INTERVAL_PRESETS}
								ariaLabel="执行间隔"
							/>
						</Field>
					) : kind === 'cron' ? (
						<Field label="Cron（分 时 日 月 周）">
							<Input
								value={cronExpr}
								onChange={(e) => setCronExpr(e.target.value)}
								placeholder="0 9 * * 1-5"
								className="h-8 font-mono text-xs"
							/>
						</Field>
					) : (
						<Field label="执行时间">
							<DateField
								withTime
								range={false}
								disabled={saving}
								invalid={false}
								value={runAt}
								onChange={(date) => {
									if (date instanceof Date)
										setRunAt(toLocalDateTimeInput(date.toISOString()));
								}}
							/>
						</Field>
					)}
				</div>
				<div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
					<Field label="时区（IANA）">
						<Input
							value={timezone}
							onChange={(e) => setTimezone(e.target.value)}
							placeholder="Asia/Shanghai"
							className="h-8 font-mono text-xs"
						/>
					</Field>
					<Field label="错过触发">
						<SettingSelect
							value={misfire}
							onChange={(v) => setMisfire(v as MisfirePolicy)}
							options={MISFIRE_OPTIONS}
							ariaLabel="错过触发"
						/>
					</Field>
				</div>
				<div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
					<Field label="权限">
						<SettingSelect
							value={permissionMode}
							onChange={setPermissionMode}
							options={PERMISSION_OPTIONS}
							ariaLabel="权限"
						/>
					</Field>
					<Field label="超时（秒，30-3600）">
						<Input
							type="number"
							min={30}
							max={3600}
							value={timeoutSecs}
							onChange={(e) => setTimeoutSecs(e.target.value)}
							className="h-8 text-xs"
						/>
					</Field>
				</div>
				<Field label="执行指令">
					<Textarea
						rows={6}
						value={prompt}
						onChange={(e) => setPrompt(e.target.value)}
						placeholder="描述到期后要让 Husk 执行的任务…"
						className="max-h-[40vh] min-h-[120px] font-mono text-[12px]
							leading-relaxed"
					/>
				</Field>
			</div>
		</FormDialog>
	);
}
