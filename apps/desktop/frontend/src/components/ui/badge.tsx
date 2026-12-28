import * as React from 'react';
import { cva, type VariantProps } from 'class-variance-authority';

import { cn } from '@/lib/utils';
import { FOCUS_RING } from '@/lib/theme';

const badgeVariants = cva(
	`inline-flex shrink-0 items-center gap-1 border font-medium transition-colors ${FOCUS_RING}`,
	{
		variants: {
			variant: {
				default:
					'border-transparent bg-neutral-900 text-neutral-50 shadow hover:bg-[color-mix(in_srgb,var(--husk-n900)_80%,transparent)]',
				secondary:
					'border-transparent bg-neutral-100 text-neutral-900 hover:bg-[color-mix(in_srgb,var(--husk-n100)_80%,transparent)]',
				destructive:
					'border-transparent bg-red-600 text-zinc-50 shadow hover:bg-red-600/80',
				outline:
					'border-neutral-200 text-neutral-950 dark:border-[var(--husk-border)]',
				tone: '',
			},
			tone: {
				neutral: 'border-transparent bg-[var(--husk-n100)] text-text-secondary',
				subtle: 'border-neutral-200 bg-transparent text-text-muted',
				amber:
					'border-transparent bg-amber-500/15 text-amber-700 dark:text-amber-300',
				warn: 'border-transparent bg-amber-500/15 text-amber-700 dark:text-amber-300',
				violet:
					'border-transparent bg-violet-500/15 text-violet-700 dark:text-violet-300',
				emerald:
					'border-transparent bg-emerald-500/15 text-emerald-700 dark:text-emerald-300',
				success:
					'border-transparent bg-emerald-500/15 text-emerald-700 dark:text-emerald-300',
				rose: 'border-transparent bg-rose-500/15 text-rose-700 dark:text-rose-300',
				danger:
					'border-transparent bg-red-500/10 text-red-600 dark:text-red-400',
				sky: 'border-transparent bg-sky-500/15 text-sky-700 dark:text-sky-300',
			},
			size: {
				md: 'rounded-md px-2.5 py-0.5 text-xs font-semibold',
				sm: 'rounded-full px-1.5 py-px text-[10px] leading-4',
				xs: 'h-4 rounded-full px-1.5 text-[10px] leading-none',
			},
		},
		defaultVariants: {
			variant: 'default',
			size: 'md',
		},
	}
);

export type BadgeTone = NonNullable<VariantProps<typeof badgeVariants>['tone']>;

export interface BadgeProps
	extends
		React.HTMLAttributes<HTMLSpanElement>,
		VariantProps<typeof badgeVariants> {
	mono?: boolean;
}

function Badge({
	className,
	variant,
	tone,
	size,
	mono = false,
	...props
}: BadgeProps) {
	const resolvedVariant = variant ?? (tone ? 'tone' : 'default');
	return (
		<span
			className={cn(
				badgeVariants({ variant: resolvedVariant, tone, size }),
				mono && 'font-mono',
				className
			)}
			{...props}
		/>
	);
}

export { Badge, badgeVariants };
