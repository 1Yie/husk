import { useState } from 'react';
import {
	Bell,
	DoubleCheck,
	ClipboardCheck,
	CircleCheck,
	CircleAlert,
	TriangleAlert,
	X,
} from '@keyline-icons/react';
import { TooltipSimple } from '@/components/ui/tooltip';
import { cn } from '@/lib/utils';
import {
	BORDER_OVERLAY_DIVIDER,
	INK_OVERLAY_SECONDARY,
	INK_OVERLAY_ERROR,
	INK_OVERLAY_WARNING,
	INK_OVERLAY_SUCCESS,
	SURFACE_OVERLAY_HOVER,
} from '@/lib/theme';
import {
	useNotifications,
	markAllRead,
	markRead,
	clearAll,
	removeNotification,
} from '@/lib/notifications';

/** Popover timestamp — clock time for today, day + time for anything older.
 *  A bare time on yesterday's row reads as "just now". */
function notifyStamp(ts: number): string {
	const d = new Date(ts);
	const time = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
	const day = (x: Date) => `${x.getFullYear()}-${x.getMonth()}-${x.getDate()}`;
	const today = new Date();
	if (day(d) === day(today)) return time;
	const yesterday = new Date(today);
	yesterday.setDate(today.getDate() - 1);
	if (day(d) === day(yesterday)) return `昨天 ${time}`;
	return `${d.getMonth() + 1}月${d.getDate()}日 ${time}`;
}

const status = {
	turn: [CircleCheck, INK_OVERLAY_SUCCESS],
	error: [TriangleAlert, INK_OVERLAY_ERROR],
	attention: [CircleAlert, INK_OVERLAY_WARNING],
} as const;

const empty = {
	全部: [Bell, '暂无通知'],
	未读: [DoubleCheck, '通知已全部读完'],
	待处理: [ClipboardCheck, '暂无待处理事项'],
} as const;

function EmptyNotifications({ filter }: { filter: keyof typeof empty }) {
	const [Icon, label] = empty[filter];
	return (
		<div
			role="status"
			className="flex flex-col items-center justify-center gap-2 py-6 text-xs
				text-neutral-600"
		>
			<div aria-hidden className="flex items-center gap-3 text-neutral-400">
				<span
					className="h-px w-9 bg-linear-to-r from-transparent to-neutral-400/40"
				/>
				<Icon className="size-5" />
				<span
					className="h-px w-9 bg-linear-to-l from-transparent to-neutral-400/40"
				/>
			</div>
			{label}
		</div>
	);
}

interface PanelProps {
	projects: readonly { root: string; name: string; office?: boolean }[];
	onOpen: (root: string, session: number) => void;
}

export function NotificationPanel(props: PanelProps) {
	const rows = useNotifications();
	if (!rows.length) return <EmptyNotifications filter="全部" />;
	return <NotificationList {...props} rows={rows} />;
}

function NotificationList({
	projects,
	onOpen,
	rows,
}: PanelProps & { rows: ReturnType<typeof useNotifications> }) {
	const [filter, setFilter] = useState<keyof typeof empty>('全部');
	const unread = rows.filter((n) => !n.read);
	const pending = rows.filter((n) => n.kind === 'attention');
	const shown =
		filter === '未读' ? unread : filter === '待处理' ? pending : rows;
	return (
		<div
			data-tauri-drag-region="false"
			className="flex
				max-h-[min(420px,var(--radix-popover-content-available-height))]
				flex-col"
		>
			<div className="flex items-center gap-3 px-3.5 pt-3 pb-2">
				<h2 className="mr-auto text-[13px] font-semibold">通知</h2>
				{unread.length > 0 && (
					<button
						type="button"
						className="cursor-pointer text-[11px] text-neutral-500
							hover:text-neutral-900"
						onClick={markAllRead}
					>
						全部已读
					</button>
				)}

				<button
					type="button"
					className="cursor-pointer text-[11px] text-neutral-500
						hover:text-red-500"
					onClick={clearAll}
				>
					清空
				</button>
			</div>

			<div
				className={cn(
					'flex items-center gap-1 border-b px-2.5 pb-2 text-[11px]',
					BORDER_OVERLAY_DIVIDER
				)}
			>
				{(
					[
						['全部', rows],
						['未读', unread],
						['待处理', pending],
					] as const
				).map(([name, list]) => (
					<button
						key={name}
						type="button"
						aria-pressed={filter === name}
						className={cn(
							'flex cursor-pointer items-center gap-1 rounded-md px-2 py-1',
							filter === name
								? 'bg-neutral-500/10 font-medium'
								: INK_OVERLAY_SECONDARY,
							SURFACE_OVERLAY_HOVER
						)}
						onClick={() => setFilter(name)}
					>
						{name}
						<span className="text-[10px] tabular-nums opacity-70">
							{list.length}
						</span>
					</button>
				))}
			</div>
			<div className="min-h-0 overflow-y-auto p-1" key={filter}>
				{!shown.length && <EmptyNotifications filter={filter} />}
				{shown.map((n) => {
					const [Icon, tone] = status[n.kind];
					const project = projects.find((p) => p.root === n.root);
					const source = project?.office
						? '工作'
						: project?.name || n.root?.split(/[\\/]/).pop();
					const label =
						n.sessionTitle || (n.session ? '会话 #' + n.session : '');
					return (
						<div
							key={n.id}
							className={cn('group relative rounded-lg', SURFACE_OVERLAY_HOVER)}
						>
							<button
								type="button"
								className="flex w-full cursor-pointer items-start gap-2.5
									rounded-lg py-2.5 pr-3 pl-2.5 text-left"
								onClick={() => {
									if (n.root === undefined || n.session === undefined)
										markRead(n.id);
									else onOpen(n.root, n.session);
								}}
							>
								<Icon
									aria-hidden
									className={cn('mt-px size-4 shrink-0', tone)}
								/>
								<span className="min-w-0 flex-1">
									<span className="flex items-center gap-1.5">
										<span
											className={cn('shrink-0 text-[11px] font-medium', tone)}
										>
											{n.title}
										</span>
										{!n.read && (
											<span
												aria-label="未读"
												role="img"
												className="size-1.5 shrink-0 rounded-full bg-blue-500"
											/>
										)}
										{source && (
											<span
												title={n.root}
												className="truncate text-[11px] text-neutral-500"
											>
												{source}
											</span>
										)}
										<time
											dateTime={new Date(n.ts).toISOString()}
											className="ml-auto shrink-0 text-[10.5px] text-neutral-500
												tabular-nums group-focus-within:invisible
												group-hover:invisible"
										>
											{notifyStamp(n.ts)}
										</time>
									</span>
									{label && (
										<TooltipSimple
											content={label}
											className="max-w-[min(320px,85vw)] break-all"
										>
											<span
												className={cn(
													`mt-0.5 line-clamp-2 text-[13px] leading-[18px]
													break-all`,
													n.read ? 'text-neutral-600' : 'font-medium'
												)}
											>
												{label}
											</span>
										</TooltipSimple>
									)}
									{n.body && (
										<span
											title={n.body}
											className="mt-0.5 line-clamp-2 break-all text-neutral-500"
										>
											{n.body}
										</span>
									)}
								</span>
							</button>
							<button
								type="button"
								aria-label={'移除通知 ' + (label || n.title)}
								onClick={() => removeNotification(n.id)}
								className="absolute top-1.5 right-2 flex size-6 cursor-pointer
									items-center justify-center rounded-md text-neutral-500
									opacity-0 group-focus-within:opacity-100
									group-hover:opacity-100 hover:bg-neutral-500/10
									focus-visible:opacity-100"
							>
								<X className="size-3.5" />
							</button>
						</div>
					);
				})}
			</div>
		</div>
	);
}
