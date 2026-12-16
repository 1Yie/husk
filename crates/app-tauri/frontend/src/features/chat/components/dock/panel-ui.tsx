// Shared visual grammar for the dock's tab bodies: one toolbar, one row, one
// chip, one inset surface and one empty state. The frame and tab strip live in
// `dock/index.tsx` / `dock-tabs.tsx`; every panel composed here reads as the
// same sidebar whatever list it draws.

import type { ReactNode } from 'react';
import type { LucideIcon } from 'lucide-react';
import { cn } from '@/lib/utils';

/** One clickable row in a dock list — hover surface, focus ring and matching
 *  icon lanes so names line up across every tab. */
export const DOCK_ROW = `group flex h-8 w-full min-w-0 cursor-pointer items-center gap-2
	rounded-md px-2 text-left text-[12px] text-text-primary transition-colors
	hover:bg-hover focus-visible:outline-none focus-visible:ring-1
	focus-visible:ring-inset focus-visible:ring-focus motion-reduce:transition-none`;

/** Compact disclosure row inside a card (工作过程 / 报告). */
export const DOCK_DISCLOSURE = `flex h-7 w-full min-w-0 items-center gap-1.5 rounded-md
	px-1.5 text-left text-[11px] text-text-secondary transition-colors
	hover:bg-hover hover:text-text-primary focus-visible:outline-none
	focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-focus
	motion-reduce:transition-none`;

/** Quiet text action in a toolbar (clear, expand all). */
export const DOCK_TEXT_ACTION = `flex h-6 flex-none items-center gap-1 rounded-md px-2
	text-[11px] text-text-secondary transition-colors hover:bg-hover
	hover:text-text-primary focus-visible:outline-none focus-visible:ring-1
	focus-visible:ring-focus disabled:pointer-events-none disabled:opacity-50
	motion-reduce:transition-none`;

/** Icon-only action inside a row, a toolbar or a hover capsule. */
export const DOCK_ICON_BUTTON = `flex h-6 w-6 flex-none items-center justify-center
	rounded-md text-text-muted transition-colors
	hover:bg-[color-mix(in_srgb,var(--husk-n300)_55%,transparent)]
	hover:text-text-primary focus-visible:outline-none focus-visible:ring-1
	focus-visible:ring-focus disabled:pointer-events-none disabled:opacity-40
	motion-reduce:transition-none`;

/** Fixed lanes so every tab's names start on the same column. */
export const DOCK_CHEVRON_LANE =
	'flex h-5 w-3.5 flex-none items-center justify-center text-text-muted';
export const DOCK_GLYPH_LANE =
	'flex h-5 w-5 flex-none items-center justify-center';

/** Recessed surface for logs, transcripts and reports. */
export const DOCK_INSET =
	'rounded-md border border-hairline bg-panel text-text-secondary';

const CHIP_TONE = {
	neutral: 'bg-[var(--husk-n100)] text-text-secondary',
	amber: 'bg-amber-500/10 text-amber-700 dark:text-amber-300',
	violet: 'bg-violet-500/10 text-violet-700 dark:text-violet-300',
	emerald: 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-300',
	rose: 'bg-rose-500/10 text-rose-700 dark:text-rose-300',
	sky: 'bg-sky-500/10 text-sky-700 dark:text-sky-300',
} as const;

export type DockChipTone = keyof typeof CHIP_TONE;

/** Small status/count pill — one geometry and type scale for every panel. */
export function DockChip({
	tone = 'neutral',
	className,
	children,
}: {
	tone?: DockChipTone;
	className?: string;
	children: ReactNode;
}) {
	return (
		<span
			className={cn(
				`inline-flex flex-none items-center rounded-full px-1.5 py-px
				text-[10px] font-medium leading-4`,
				CHIP_TONE[tone],
				className
			)}
		>
			{children}
		</span>
	);
}

/** The panel's own head row: a short summary on the left, actions on the
 *  right. Every tab body opens with one so the list starts in the same place. */
export function DockToolbar({
	children,
	className,
}: {
	children: ReactNode;
	className?: string;
}) {
	return (
		<div
			className={cn(
				`flex h-9 w-full flex-none items-center gap-2 overflow-hidden border-b
				border-hairline px-3 text-[11px] text-text-secondary`,
				className
			)}
		>
			{children}
		</div>
	);
}

/** Toolbar summary count + optional detail. */
export function DockSummary({
	count,
	unit,
	children,
}: {
	count: number;
	unit: string;
	children?: ReactNode;
}) {
	return (
		<span className="flex min-w-0 items-baseline gap-1.5 whitespace-nowrap">
			<span className="truncate font-medium text-text-primary">
				{count} {unit}
			</span>
			{children}
		</span>
	);
}

/** Empty state shared by every dock view — a quiet tile, a title and a hint. */
export function DockEmpty({
	icon: Icon,
	title,
	hint,
}: {
	icon: LucideIcon;
	title: string;
	hint?: string;
}) {
	return (
		<div
			className="flex h-full min-h-[220px] flex-col items-center justify-center
				gap-2 px-6 py-10 text-center"
		>
			<span
				className="flex h-10 w-10 items-center justify-center rounded-full
					bg-[var(--husk-n100)] text-text-muted"
			>
				<Icon className="h-4 w-4" aria-hidden="true" />
			</span>
			<p className="text-[12.5px] font-medium text-text-secondary">{title}</p>
			{hint && (
				<p className="max-w-[210px] text-[11px] leading-relaxed text-text-muted">
					{hint}
				</p>
			)}
		</div>
	);
}
