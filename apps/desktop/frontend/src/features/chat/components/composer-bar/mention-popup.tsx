/** The mention popup — absolutely positioned above the composer frame, driven by
 * the `mention`/`mentionIndex` state the parent keeps in sync with the
 * caret. Rows arrive in one flat list; the section headers are drawn here, so
 * the keyboard index stays flat too. Mouse-down (not click) so the textarea
 * keeps focus. */

import { Fragment, useLayoutEffect, useRef } from 'react';
import {
	CursorSparkles,
	Globe,
	CornerDownLeft,
	Plug,
	Sparkles,
	Terminal,
} from '@keyline-icons/react';
import { WorkspaceFileIcon } from '@/features/workspace-files/components/file-icon';
import { Skeleton } from '@/components/ui/skeleton';
import { cn } from '@/lib/utils';
import {
	BORDER_OVERLAY_DIVIDER,
	INK_OVERLAY_SECONDARY,
	SURFACE_OVERLAY_SELECTED,
} from '@/lib/theme';

export type MentionGroup = 'command' | 'skill' | 'plugin' | 'file';

/** One selectable row — the composer builds the list, this file renders it. */
export interface MentionRow {
	key: string;
	label: string;
	hint: string;
	icon: 'file' | 'cmd' | 'computer' | 'browser' | 'skill' | 'plugin';
	/** What the pick writes into the composer. Absent on local rows: they run an
	 *  action and never leave text behind. */
	insert?: string;
	group: MentionGroup;
	/** Argument placeholder for commands that take one. */
	args?: string;
	/** Handled by the composer UI — the row says so instead of pretending to
	 *  insert a command. */
	local?: boolean;
	/** Bare command name, for rows backed by the builtin catalog. */
	command?: string;
}

const GROUP_LABEL: Record<MentionGroup, string> = {
	command: '命令',
	skill: '技能',
	plugin: '插件',
	file: '文件',
};

const panel =
	'@container bg-card border-hairline absolute -inset-x-px bottom-full z-50 mb-2 overflow-hidden rounded-[18px] border';
const keycap =
	'border-hairline bg-[var(--husk-n50)] inline-flex h-4 min-w-4 items-center justify-center rounded-sm border px-1 text-[10px] leading-none [font-family:inherit]';

function RowIcon({ icon, label }: Pick<MentionRow, 'icon' | 'label'>) {
	if (icon === 'file') return <WorkspaceFileIcon name={label} />;
	if (icon === 'browser') return <Globe className="h-3.5 w-3.5" />;
	if (icon === 'computer') return <CursorSparkles className="h-3.5 w-3.5" />;
	if (icon === 'skill') return <Sparkles className="h-3.5 w-3.5" />;
	if (icon === 'plugin') return <Plug className="h-3.5 w-3.5" />;
	return <Terminal className="h-3.5 w-3.5" />;
}

export function MentionPopup({
	id,
	rows,
	status,
	active,
	onHighlight,
	onPick,
}: {
	id: string;
	rows: MentionRow[];
	status?: 'loading' | 'error';
	active: number;
	onHighlight: (index: number) => void;
	onPick: (row: MentionRow) => void;
}) {
	const listRef = useRef<HTMLDivElement | null>(null);
	// Scroll only the options viewport, leaving the shortcut bar in normal flow.
	useLayoutEffect(() => {
		const list = listRef.current;
		const row = list?.querySelector<HTMLElement>('[aria-selected="true"]');
		if (!list || !row) return;
		const viewport = list.getBoundingClientRect();
		const bounds = row.getBoundingClientRect();
		const gutter = Math.min(
			parseFloat(getComputedStyle(list).paddingTop),
			Math.max(0, (viewport.height - bounds.height) / 2)
		);
		if (active === 0 && row.offsetTop + row.offsetHeight <= list.clientHeight)
			list.scrollTop = 0;
		else if (bounds.top < viewport.top + gutter) {
			list.scrollTop -= Math.ceil(viewport.top + gutter - bounds.top);
		} else if (bounds.bottom > viewport.bottom - gutter) {
			list.scrollTop += Math.ceil(bounds.bottom - viewport.bottom + gutter);
		}
	}, [active, rows]);

	if (rows.length === 0) {
		return (
			<div
				className={panel}
				id={id}
				role="status"
				aria-busy={status === 'loading'}
			>
				{status === 'loading' ? (
					<div aria-hidden="true" className="p-1.5 motion-safe:animate-pulse">
						{['w-24', 'w-32', 'w-20'].map((width) => (
							<div key={width} className="flex items-center gap-2 px-2.5 py-2">
								<Skeleton className="mx-0.5 size-4 shrink-0" />
								<div
									className="flex min-w-0 flex-1 flex-col gap-1.5
										@[22rem]:flex-row @[22rem]:items-center @[22rem]:gap-3"
								>
									<Skeleton className={cn('h-3.5 max-w-full', width)} />
									<Skeleton className="h-3 w-2/5" />
								</div>
							</div>
						))}
					</div>
				) : (
					<div className={cn('px-3 py-2.5 text-xs', INK_OVERLAY_SECONDARY)}>
						{status === 'error' ? '文件加载失败' : '无匹配项'}
					</div>
				)}
			</div>
		);
	}
	return (
		<div
			className={cn(panel, 'mention-popup flex flex-col')}
			role="listbox"
			id={id}
			aria-label="输入建议"
		>
			<div
				ref={listRef}
				className="no-scrollbar relative max-h-[min(20rem,48vh)] min-h-10
					overflow-y-auto overscroll-contain p-1.5"
			>
				{rows.map((r, i) => (
					<Fragment key={r.key}>
						{i === 0 || rows[i - 1].group !== r.group ? (
							<div
								className={cn(
									'text-text-muted px-2.5 pb-1.5 text-[11px] font-medium',
									i === 0 ? 'pt-1' : 'pt-2'
								)}
							>
								{GROUP_LABEL[r.group]}
							</div>
						) : null}
						<button
							type="button"
							role="option"
							id={`${id}-${i}`}
							tabIndex={-1}
							aria-selected={i === active}
							data-mention-row
							onMouseMove={(e) => {
								if (i !== active && (e.movementX || e.movementY))
									onHighlight(i);
							}}
							onMouseDown={(e) => {
								e.preventDefault();
								if (e.button === 0) onPick(r);
							}}
							className={cn(
								`flex w-full items-center gap-2.5 rounded-xl px-2.5 py-2
								text-left text-[13px] transition-colors`,
								i === active && SURFACE_OVERLAY_SELECTED
							)}
						>
							<span
								className={cn(
									'flex size-5 shrink-0 items-center justify-center',
									INK_OVERLAY_SECONDARY
								)}
							>
								<RowIcon icon={r.icon} label={r.label} />
							</span>
							<span
								className="flex min-w-0 flex-1 flex-col gap-0.5
									@[22rem]:flex-row @[22rem]:items-center @[22rem]:gap-3"
							>
								<span
									className={cn(
										`flex min-w-0 items-baseline gap-1.5 @[22rem]:max-w-[55%]
										@[22rem]:shrink-0`,
										r.group === 'command' && '@[22rem]:w-32'
									)}
								>
									<span className="truncate font-medium text-neutral-800">
										{r.label}
									</span>
									{r.args && (
										<span
											className={cn('shrink-0 text-xs', INK_OVERLAY_SECONDARY)}
										>
											{r.args}
										</span>
									)}
								</span>
								{r.hint && (
									<span
										className={cn(
											'text-text-muted min-w-0 truncate text-xs',
											r.group === 'file' && '@[22rem]:ml-auto'
										)}
									>
										{r.hint}
									</span>
								)}
							</span>
							{r.local ? (
								<span
									className={cn('shrink-0 text-[11px]', INK_OVERLAY_SECONDARY)}
								>
									打开
								</span>
							) : null}
							{!r.local && (
								<CornerDownLeft
									aria-hidden="true"
									className={cn(
										'text-text-muted size-3.5 shrink-0',
										i !== active && 'invisible'
									)}
								/>
							)}
						</button>
					</Fragment>
				))}
			</div>
			<div
				className={cn(
					`bg-card text-text-muted hidden h-8 min-h-[22px] items-center gap-1
					border-t px-4 text-[11px] @[16rem]:flex`,
					BORDER_OVERLAY_DIVIDER
				)}
			>
				<kbd className={keycap}>↑</kbd>
				<kbd className={keycap}>↓</kbd>选择
				<span className="ml-2 flex items-center gap-1">
					<kbd className={keycap}>Enter</kbd>确认
				</span>
				<span className="ml-auto flex items-center gap-1">
					<kbd className={keycap}>Esc</kbd>关闭
				</span>
			</div>
		</div>
	);
}
