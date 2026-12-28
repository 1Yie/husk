// Shared visual grammar for the dock's tab bodies: one toolbar, one row, one
// chip, one inset surface, one row-action button and one empty state. The frame
// and tab strip live in `dock/index.tsx` / `dock-tabs.tsx`; every panel
// composed here reads as the same sidebar whatever list it draws.

import type { ComponentType, ReactNode } from 'react';
import { Badge } from '@/components/ui/badge';
import { EmptyState } from '@/components/ui/empty-state';
import { TooltipSimple } from '@/components/ui/tooltip';
import { cn } from '@/lib/utils';

type DockIconComponent = ComponentType<{
	className?: string;
	'aria-hidden'?: boolean | 'true' | 'false';
}>;

/** `path/to/file.rs` → (`path/to/`, `file.rs`) — shared across changes and artifacts rows. */
export function splitPath(p: string): { dir: string; base: string } {
	const i = p.lastIndexOf('/');
	if (i < 0) return { dir: '', base: p };
	return { dir: p.slice(0, i + 1), base: p.slice(i + 1) };
}

/** One clickable row in a dock list — hover surface, focus ring and matching
 *  icon lanes so names line up across every tab. */
export const DOCK_ROW = `group flex h-8 w-full min-w-0 cursor-pointer items-center gap-2
	rounded-md px-2 text-left text-[12px] text-text-primary transition-colors
	hover:bg-hover focus-visible:outline-none focus-visible:ring-1
	focus-visible:ring-inset focus-visible:ring-focus motion-reduce:transition-none`;

/** Compact disclosure row inside a card (工作过程 / 报告). */
export const DOCK_DISCLOSURE = `flex h-7 w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-md
	px-1.5 text-left text-[11px] text-text-secondary transition-colors
	hover:bg-hover hover:text-text-primary focus-visible:outline-none
	focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-focus
	motion-reduce:transition-none`;

/** Quiet text action in a toolbar (clear, expand all). */
export const DOCK_TEXT_ACTION = `flex h-6 flex-none cursor-pointer items-center gap-1 rounded-md px-2
	text-[11px] text-text-secondary transition-colors hover:bg-hover
	hover:text-text-primary focus-visible:outline-none focus-visible:ring-1
	focus-visible:ring-focus disabled:pointer-events-none disabled:opacity-50
	motion-reduce:transition-none`;

/** Icon-only action inside a row, a toolbar or a hover capsule (24×24 minimum target). */
export const DOCK_ICON_BUTTON = `flex h-6 w-6 flex-none cursor-pointer items-center justify-center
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

export type DockChipTone =
	'neutral' | 'amber' | 'violet' | 'emerald' | 'rose' | 'sky';

/** Small status/count pill — delegates to shared `Badge` for one tone palette. */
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
		<Badge tone={tone} size="sm" className={className}>
			{children}
		</Badge>
	);
}

/** Shared row-level icon action button: keeps a 24×24 target, stops row click
 *  propagation, and surfaces its label through the shared TooltipSimple. */
export function DockActionButton({
	label,
	onClick,
	disabled,
	className,
	children,
}: {
	label: string;
	onClick: () => void;
	disabled?: boolean;
	className?: string;
	children: ReactNode;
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
				className={cn(DOCK_ICON_BUTTON, className)}
			>
				{children}
			</button>
		</TooltipSimple>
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
				`border-hairline text-text-secondary flex h-9 w-full flex-none
				items-center gap-2 overflow-hidden border-b px-3 text-[11px]`,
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
			<span className="text-text-primary truncate font-medium tabular-nums">
				{count} {unit}
			</span>
			{children}
		</span>
	);
}

/** Empty state shared by every dock view — delegates to shared `EmptyState`. */
export function DockEmpty({
	icon: Icon,
	title,
	hint,
}: {
	icon: DockIconComponent;
	title: string;
	hint?: string;
}) {
	return (
		<EmptyState
			size="sm"
			icon={<Icon className="h-4 w-4" aria-hidden="true" />}
			title={title}
			description={hint}
		/>
	);
}
