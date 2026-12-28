import * as React from 'react';
import { Check } from '@keyline-icons/react';
import { cn } from '@/lib/utils';
import { ItemIcon } from './item-list';
import { Select, type SelectOption } from '@/components/ui/select';

export * from './item-list';
export { AdvancedFields } from './advanced-fields';

/* ------------------------------------------------------------------ */
/* Controls                                                            */
/* ------------------------------------------------------------------ */

export type SettingSelectOption = SelectOption;
export const SettingSelect = Select;

/* ------------------------------------------------------------------ */
/* Section components                                                  */
/* ------------------------------------------------------------------ */

export interface SettingsCardOption {
	value: string;
	label: React.ReactNode;
	description?: React.ReactNode;
	badge?: React.ReactNode;
	icon?: React.ReactNode;
	/** Tailwind classes tinting the icon tile; omitted keeps the neutral tile. */
	iconTone?: string;
	preview?: React.ReactNode;
}

/** Section shell — the title/description/actions header every settings
 * block shares, with arbitrary content (usually a `KvList`) underneath.
 * The single section primitive every settings pane composes — put a
 * `KvList`, `SettingsCards`, or any custom block inside. */
export function SettingsSection({
	title,
	description,
	actions,
	children,
}: {
	title?: React.ReactNode;
	description?: React.ReactNode;
	/** free-form actions rendered in the header's right column (buttons…) */
	actions?: React.ReactNode;
	children: React.ReactNode;
}) {
	return (
		<div className="flex min-w-0 flex-col gap-3">
			{(title || description || actions) && (
				<div className="flex flex-wrap items-start justify-between gap-3">
					<div className="flex min-w-0 flex-col gap-1">
						{title && (
							<span className="text-sm font-semibold text-neutral-900">
								{title}
							</span>
						)}
						{description && (
							<span className="text-xs leading-relaxed text-neutral-500">
								{description}
							</span>
						)}
					</div>
					{actions && (
						<div className="ml-auto flex shrink-0 items-center gap-2">
							{actions}
						</div>
					)}
				</div>
			)}
			{children}
		</div>
	);
}

/** Grid of selectable cards — usually sits inside a
 * `SettingsSection`. */
export function SettingsCards({
	value,
	onChange,
	options,
	className,
	loading = false,
}: {
	value: string;
	onChange: (v: string) => void;
	options: SettingsCardOption[];
	className?: string;
	/** The stored value is still loading: every card renders, none shows as
	 *  selected yet, and they can't be clicked (so a click can't be overwritten). */
	loading?: boolean;
}) {
	return (
		<div
			className={cn(
				'grid grid-cols-[repeat(auto-fit,minmax(min(100%,240px),1fr))] gap-3',
				className
			)}
		>
			{options.map((opt) => {
				const isSelected = !loading && value === opt.value;
				return (
					<button
						key={opt.value}
						type="button"
						aria-pressed={isSelected}
						disabled={loading}
						onClick={() => onChange(opt.value)}
						className={cn(
							`bg-card focus-visible:ring-accent flex min-w-0 cursor-pointer
							flex-col gap-3 rounded-2xl border p-4 text-left shadow-2xs
							transition-colors select-none focus-visible:ring-2
							focus-visible:ring-offset-2
							focus-visible:ring-offset-[var(--husk-white)]
							focus-visible:outline-none`,
							loading && 'animate-pulse',
							isSelected
								? `border-accent
									bg-[color-mix(in_srgb,var(--husk-accent)_4%,var(--husk-card))]
									ring-1
									ring-[color-mix(in_srgb,var(--husk-accent)_25%,transparent)]`
								: 'border-hairline hover:border-neutral-300'
						)}
					>
						{opt.preview}
						<div className="flex w-full items-center gap-3">
							{opt.icon && (
								<ItemIcon className={cn('mt-0', opt.iconTone)}>
									{opt.icon}
								</ItemIcon>
							)}
							<div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
								<span className="text-sm font-medium text-neutral-900">
									{opt.label}
								</span>
								{opt.badge}
							</div>
							<span
								aria-hidden="true"
								className={cn(
									`flex h-4 w-4 shrink-0 items-center justify-center
									rounded-full border transition-colors`,
									isSelected ? 'border-accent bg-accent' : 'border-neutral-300'
								)}
							>
								{isSelected && <Check className="h-2.5 w-2.5 text-zinc-50" />}
							</span>
						</div>
						{opt.description && (
							<p className="text-xs leading-relaxed text-neutral-500">
								{opt.description}
							</p>
						)}
					</button>
				);
			})}
		</div>
	);
}
