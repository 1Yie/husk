/** Shared settings list, filter, icon and empty-state components. */
import * as React from 'react';
import type { ReactNode } from 'react';
import { ChevronRight } from '@keyline-icons/react';
import { Badge, type BadgeTone } from '@/components/ui/badge';
import { CollapsibleTrigger } from '@/components/ui/collapsible';
import { EmptyState } from '@/components/ui/empty-state';
import { Label } from '@/components/ui/label';
import { TruncatedText } from '@/components/ui/truncated-text';
import { useSwitchRow } from '@/components/ui/use-switch-row';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';

export { EmptyState };

export function Field({
	label,
	htmlFor,
	children,
}: {
	label: string;
	htmlFor?: string;
	children: React.ReactNode;
}) {
	const autoId = React.useId();
	const childEl = React.isValidElement<{ id?: string }>(children)
		? children
		: null;
	const canBind =
		childEl !== null &&
		(typeof childEl.type === 'string'
			? ['input', 'textarea'].includes(childEl.type)
			: ['Input', 'Textarea'].includes(
					(childEl.type as { displayName?: string; name?: string })
						.displayName ??
						(childEl.type as { name?: string }).name ??
						''
				));
	const targetId =
		htmlFor ?? childEl?.props.id ?? (canBind ? autoId : undefined);
	const control =
		canBind && childEl && !childEl.props.id && targetId
			? React.cloneElement(childEl, { id: targetId })
			: children;

	return (
		<div className="flex min-w-0 flex-col gap-1.5">
			<Label
				htmlFor={targetId}
				className="block min-w-0 text-xs font-normal text-neutral-600"
			>
				{/* A compat flag's name overflows the column, so the label truncates and
            the tooltip carries the whole spelling — only while it is clipped. */}
				<TruncatedText
					text={label}
					side="top"
					className="block min-w-0 truncate"
				/>
			</Label>
			{control}
		</div>
	);
}

/* ---------------------------- toolbar ---------------------------- */

/** The row above a list: filters on the left, search + actions on the right.
 *  Wraps on narrow windows instead of squeezing the controls. */
export function PaneToolbar({ children }: { children: ReactNode }) {
	return <div className="flex flex-wrap items-center gap-2">{children}</div>;
}

/** Segmented filter controls — accessible toggle button group with focus rings. */
export function ScopeTabs<T extends string>({
	value,
	onChange,
	options,
}: {
	value: T;
	onChange: (v: T) => void;
	/** `count` undefined renders a dash (overview still loading). */
	options: { value: T; label: string; count?: number }[];
}) {
	return (
		<div
			role="group"
			className="flex shrink-0 items-center gap-0.5 rounded-xl bg-neutral-100
				p-0.5"
		>
			{options.map((o) => {
				const selected = value === o.value;
				return (
					<button
						key={o.value}
						type="button"
						aria-pressed={selected}
						onClick={() => onChange(o.value)}
						className={cn(
							`flex h-6 cursor-pointer items-center gap-1.5 rounded-lg px-2.5
							text-xs transition-colors select-none`,
							FOCUS_RING,
							selected
								? 'bg-white text-neutral-900 shadow-2xs'
								: 'text-neutral-500 hover:text-neutral-900'
						)}
					>
						{o.label}
						<span
							className={cn(
								'text-[10px] tabular-nums',
								selected ? 'text-neutral-500' : 'text-neutral-400'
							)}
						>
							{o.count ?? '–'}
						</span>
					</button>
				);
			})}
		</div>
	);
}

export { SearchBox, matchQuery } from '@/components/ui/search-box';

/* ----------------------------- rows ------------------------------ */

/** Solid fills for a label that sits on the icon corner: the translucent
 *  `TAG_TONES` would let the icon show through. */
const BADGE_TONES = {
	neutral: 'bg-neutral-300 text-neutral-700',
	success:
		'bg-emerald-100 text-emerald-700 dark:bg-emerald-900 dark:text-emerald-300',
	warn: 'bg-amber-100 text-amber-700 dark:bg-amber-900 dark:text-amber-300',
	danger: 'bg-red-100 text-red-600 dark:bg-red-900 dark:text-red-300',
} as const;

const TAG_TONE_MAP: Record<
	'neutral' | 'success' | 'warn' | 'danger',
	BadgeTone
> = {
	neutral: 'subtle',
	success: 'success',
	warn: 'warn',
	danger: 'danger',
};

/** Small rounded label beside an item title (scope, transport, state…). */
export function Tag({
	tone = 'neutral',
	mono = false,
	icon,
	className,
	children,
}: {
	tone?: keyof typeof TAG_TONE_MAP;
	mono?: boolean;
	icon?: ReactNode;
	className?: string;
	children: ReactNode;
}) {
	return (
		<Badge
			tone={TAG_TONE_MAP[tone]}
			size="xs"
			mono={mono}
			className={className}
		>
			{icon}
			{children}
		</Badge>
	);
}

const DOT_TONES = {
	success: 'bg-emerald-500',
	danger: 'bg-red-500',
	warn: 'bg-amber-500',
	idle: 'bg-neutral-300',
} as const;

/** The tinted square that leads every item row; `status` pins a live dot to
 *  its corner (connection state and the like), `badge` a small value label
 *  (a percentage, a count) in the same corner. Use one or the other. */
export function ItemIcon({
	children,
	status,
	badge,
	className,
}: {
	children: ReactNode;
	status?: keyof typeof DOT_TONES;
	badge?: { label: ReactNode; tone?: keyof typeof BADGE_TONES };
	className?: string;
}) {
	return (
		<div
			className={cn(
				`relative mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center
				rounded-lg bg-neutral-100 text-neutral-500`,
				className
			)}
		>
			{children}
			{status && (
				<span
					className={cn(
						`absolute -right-0.5 -bottom-0.5 h-2.5 w-2.5 rounded-full ring-2
						ring-white dark:ring-[var(--husk-active)]`,
						DOT_TONES[status]
					)}
				/>
			)}
			{badge && (
				<span
					className={cn(
						`absolute -right-1 -bottom-1 flex h-3.5 items-center rounded-full
						px-1 text-[9px] leading-none font-semibold tabular-nums ring-2
						ring-white dark:ring-[var(--husk-active)]`,
						BADGE_TONES[badge.tone ?? 'neutral']
					)}
				>
					{/* Digits sit high in this font's line box; nudge them to the pill's optical centre. */}
					<span className="relative top-px">{badge.label}</span>
				</span>
			)}
		</div>
	);
}

export interface ItemRowProps extends Omit<
	React.HTMLAttributes<HTMLDivElement>,
	'title'
> {
	icon: ReactNode;
	title: ReactNode;
	/** Monospace title — ids and slugs. */
	monoTitle?: boolean;
	/** Let a sentence-length title wrap to two lines instead of truncating. */
	wrapTitle?: boolean;
	/** Tags right after the title. */
	tags?: ReactNode;
	wrapTags?: boolean;
	description?: ReactNode;
	/** Placeholder shown when `description` is empty; omit to hide the line. */
	emptyDescription?: string;
	/** Third line — a path, a command, a URL. Full text on hover. */
	meta?: string;
	/** Right-hand controls (buttons, switches). Clicks don't reach the row. */
	actions?: ReactNode;
	/** Within a Collapsible, make the text column its disclosure button. */
	expanded?: boolean;
}

/** One entry of a list card: icon · title + tags · description · meta, with
 *  actions on the right. */
export const ItemRow = React.forwardRef<HTMLDivElement, ItemRowProps>(
	(
		{
			icon,
			title,
			monoTitle = false,
			wrapTitle = false,
			wrapTags = false,
			tags,
			description,
			emptyDescription,
			meta,
			actions,
			expanded,
			className,
			...props
		},
		ref
	) => {
		const expandable = expanded !== undefined;
		const Body = expandable ? CollapsibleTrigger : 'div';
		const toggle = useSwitchRow(
			title,
			description,
			expandable || tags || meta || props.onClick ? null : actions
		);
		return (
			<div
				ref={ref}
				className={cn(
					`group flex items-start gap-3 px-5 py-3.5 transition-colors
					hover:bg-[color-mix(in_srgb,var(--husk-n50)_40%,transparent)]`,
					(expandable || toggle) && 'relative',
					className
				)}
				{...props}
			>
				{icon}

				{/* Stretch the button over the row, keeping its text above the hit
				    area for tooltips and its sibling controls independently clickable. */}
				<Body
					className={cn(
						'flex min-w-0 flex-1 flex-col gap-1',
						expandable &&
							`focus-visible:before:ring-focus cursor-pointer text-left
							*:relative before:absolute before:inset-0
							focus-visible:outline-none focus-visible:before:ring-2
							focus-visible:before:ring-inset`
					)}
				>
					<span
						className={cn(
							'flex min-w-0 gap-1.5',
							wrapTags && 'flex-wrap',
							wrapTitle ? 'items-start' : 'items-center'
						)}
					>
						<span
							className={cn(
								'text-neutral-800',
								wrapTitle ? 'line-clamp-2 leading-snug' : 'truncate',
								monoTitle ? 'font-mono text-[13px]' : 'text-sm'
							)}
						>
							{toggle?.label ?? title}
						</span>
						{tags}
					</span>
					{description ? (
						<span
							id={toggle?.descriptionId}
							className="line-clamp-2 text-xs leading-relaxed text-neutral-500"
						>
							{description}
						</span>
					) : emptyDescription ? (
						<span className="text-xs text-neutral-400 italic">
							{emptyDescription}
						</span>
					) : null}
					{meta && (
						<span
							title={meta}
							className="w-fit max-w-full truncate font-mono text-[11px]
								text-neutral-400"
						>
							{meta}
						</span>
					)}
				</Body>

				{actions && (
					<div
						className={cn(
							'flex shrink-0 items-center gap-0.5 self-center',
							(expandable || toggle) && 'relative'
						)}
						onClick={(e) => e.stopPropagation()}
					>
						{toggle?.control ?? actions}
					</div>
				)}
				{expandable && (
					<ChevronRight
						aria-hidden="true"
						className={cn(
							`pointer-events-none h-3.5 w-3.5 shrink-0 self-center
							text-neutral-400 transition-transform`,
							expanded && 'rotate-90'
						)}
					/>
				)}
			</div>
		);
	}
);
ItemRow.displayName = 'ItemRow';

/** Preference row with room for a select. Controls wrap below the label when
 *  the settings content is narrow, regardless of the overall window width. */
export function SettingRow({
	icon,
	title,
	description,
	children,
	wideControl = false,
}: {
	icon: ReactNode;
	title: string;
	description?: string;
	children: ReactNode;
	wideControl?: boolean;
}) {
	const titleId = React.useId();
	const toggle = useSwitchRow(title, description, children);
	return (
		<div
			role="group"
			aria-labelledby={titleId}
			className={cn(
				'flex flex-wrap items-center gap-x-4 gap-y-3 px-5 py-4',
				toggle && 'relative'
			)}
		>
			<div className="flex min-w-0 flex-[1_1_220px] items-center gap-3">
				<ItemIcon className="mt-0">{icon}</ItemIcon>
				<div className="flex min-w-0 flex-1 flex-col gap-1">
					<span id={titleId} className="text-sm text-neutral-800">
						{toggle?.label ?? title}
					</span>
					{description && (
						<span
							id={toggle?.descriptionId}
							className="text-xs leading-relaxed text-neutral-500"
						>
							{description}
						</span>
					)}
				</div>
			</div>
			<div
				className={cn(
					'ml-auto flex max-w-full min-w-0 items-center justify-end',
					toggle && 'relative',
					wideControl
						? `flex-[0_1_200px] [&>button]:w-full [&>button]:max-w-full
							[&>button]:min-w-0`
						: 'shrink-0'
				)}
			>
				{toggle?.control ?? children}
			</div>
		</div>
	);
}

/** Indented detail block under an expanded `ItemRow` — aligned with the text
 *  column, not the icon. */
export function ItemDetail({ children }: { children: ReactNode }) {
	return (
		<div className="flex flex-col gap-2.5 pr-5 pb-3.5 pl-16">{children}</div>
	);
}

/** A labelled chip group inside `ItemDetail` (工具 / 钩子 / 命令). */
export function ChipGroup({
	label,
	children,
}: {
	label: string;
	children: ReactNode;
}) {
	return (
		<div className="flex flex-col gap-1.5">
			<span
				className="text-[11px] font-semibold tracking-wide text-neutral-400
					uppercase"
			>
				{label}
			</span>
			<div className="flex flex-wrap gap-1.5">{children}</div>
		</div>
	);
}

/** Chip inside a `ChipGroup`. */
export function Chip({
	icon,
	children,
}: {
	icon?: ReactNode;
	children: ReactNode;
}) {
	return (
		<span
			className="inline-flex h-5 items-center gap-1 rounded-md border
				border-neutral-200 bg-white px-1.5 font-mono text-[10.5px]
				text-neutral-600 dark:border-[var(--husk-border)] dark:bg-transparent"
		>
			{icon}
			{children}
		</span>
	);
}
