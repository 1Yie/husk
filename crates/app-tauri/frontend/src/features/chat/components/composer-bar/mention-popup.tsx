/** The mention popup — absolutely positioned above the textarea, driven by
 * the `mention`/`mentionIndex` state the parent keeps in sync with the
 * caret. Rows arrive in one flat list; the section headers are drawn here, so
 * the keyboard index stays flat too. Mouse-down (not click) so the textarea
 * keeps focus. */

import { Fragment, useEffect, useRef } from 'react';
import {
	CursorSparkles,
	Globe,
	FileCode,
	Plug,
	Sparkles,
	Terminal,
} from '@keyline-icons/react';
import { cn } from '@/lib/utils';
import {
	BORDER_OVERLAY_DIVIDER,
	INK_OVERLAY_SECONDARY,
	OVERLAY_HEADING,
	SURFACE_OVERLAY,
	SURFACE_OVERLAY_HOVER,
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

function RowIcon({ icon }: { icon: MentionRow['icon'] }) {
	if (icon === 'file') return <FileCode className="h-3.5 w-3.5" />;
	if (icon === 'browser') return <Globe className="h-3.5 w-3.5" />;
	if (icon === 'computer') return <CursorSparkles className="h-3.5 w-3.5" />;
	if (icon === 'skill') return <Sparkles className="h-3.5 w-3.5" />;
	if (icon === 'plugin') return <Plug className="h-3.5 w-3.5" />;
	return <Terminal className="h-3.5 w-3.5" />;
}

export function MentionPopup({
	id,
	rows,
	active,
	onPick,
}: {
	id: string;
	rows: MentionRow[];
	active: number;
	onPick: (row: MentionRow) => void;
}) {
	const listRef = useRef<HTMLDivElement | null>(null);
	// Keep the active row visible on ↑/↓ — done manually instead of
	// scrollIntoView so ancestor scrollers (the chat stream) never move. The
	// headers shift the DOM index, so the rows are looked up by their own mark.
	useEffect(() => {
		const list = listRef.current;
		const row =
			list?.querySelectorAll<HTMLElement>('[data-mention-row]')[active];
		if (!list || !row) return;
		if (row.offsetTop < list.scrollTop) {
			list.scrollTop = row.offsetTop;
		} else if (
			row.offsetTop + row.offsetHeight >
			list.scrollTop + list.clientHeight
		) {
			list.scrollTop = row.offsetTop + row.offsetHeight - list.clientHeight;
		}
	}, [active, rows]);

	if (rows.length === 0) {
		return (
			<div
				className={cn(
					`@container absolute right-0 bottom-full left-0 z-50 mb-5
					overflow-hidden`,
					SURFACE_OVERLAY
				)}
				id={id}
				role="status"
			>
				<div className={cn('px-3 py-2.5 text-xs', INK_OVERLAY_SECONDARY)}>
					无匹配项
				</div>
			</div>
		);
	}
	return (
		<div
			className={cn(
				`@container absolute right-0 bottom-full left-0 z-50 mb-5
				overflow-hidden`,
				SURFACE_OVERLAY
			)}
			role="listbox"
			id={id}
			aria-label="输入建议"
		>
			<div
				ref={listRef}
				className="relative max-h-[min(20rem,48vh)] overflow-y-auto
					overscroll-contain p-1"
			>
				{rows.map((r, i) => (
					<Fragment key={r.key}>
						{i === 0 || rows[i - 1].group !== r.group ? (
							<div
								className={cn(
									'px-2.5 pb-1 text-xs',
									OVERLAY_HEADING,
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
							title={r.label + ' · ' + r.hint}
							onMouseDown={(e) => {
								e.preventDefault();
								if (e.button === 0) onPick(r);
							}}
							className={cn(
								`flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left
								text-[13px] transition-colors`,
								i === active ? SURFACE_OVERLAY_SELECTED : SURFACE_OVERLAY_HOVER
							)}
						>
							<span
								className={cn(
									'flex size-5 shrink-0 items-center justify-center',
									INK_OVERLAY_SECONDARY
								)}
							>
								<RowIcon icon={r.icon} />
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
								<span
									className={cn(
										'min-w-0 truncate text-xs',
										INK_OVERLAY_SECONDARY
									)}
								>
									{r.hint}
								</span>
							</span>
							{r.local ? (
								<span
									className={cn('shrink-0 text-[11px]', INK_OVERLAY_SECONDARY)}
								>
									打开
								</span>
							) : null}
						</button>
					</Fragment>
				))}
			</div>
			<div
				className={cn(
					`hidden items-center gap-1 border-t px-3 py-2 text-[11px]
					@[16rem]:flex`,
					BORDER_OVERLAY_DIVIDER,
					INK_OVERLAY_SECONDARY
				)}
			>
				↑↓ 选择 · Enter 确认 · Esc 关闭
			</div>
		</div>
	);
}
