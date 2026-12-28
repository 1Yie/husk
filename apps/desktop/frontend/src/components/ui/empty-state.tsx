import type { ReactNode } from 'react';
import { cn } from '@/lib/utils';

export interface EmptyStateProps {
	icon: ReactNode;
	title: ReactNode;
	description?: ReactNode;
	action?: ReactNode;
	size?: 'sm' | 'md';
	className?: string;
}

/** Shared empty-state shell for both dock panels (`size="sm"`) and settings lists (`size="md"`). */
export function EmptyState({
	icon,
	title,
	description,
	action,
	size = 'md',
	className,
}: EmptyStateProps) {
	const compact = size === 'sm';
	return (
		<div
			className={cn(
				'flex flex-col items-center justify-center gap-2 text-center',
				compact ? 'h-full min-h-[220px] px-6 py-10' : 'px-5 py-10',
				className
			)}
		>
			<div
				className={cn(
					`text-text-muted flex shrink-0 items-center justify-center rounded-xl
					bg-[var(--husk-n100)]`,
					compact ? 'h-10 w-10' : 'h-9 w-9'
				)}
			>
				{icon}
			</div>
			<p
				className={cn(
					compact
						? 'text-text-secondary text-[12.5px] font-medium'
						: 'text-sm text-neutral-800'
				)}
			>
				{title}
			</p>
			{description && (
				<p
					className={cn(
						compact
							? 'text-text-muted max-w-[210px] text-[11px] leading-relaxed'
							: 'text-xs text-neutral-500'
					)}
				>
					{description}
				</p>
			)}
			{action && <div className="mt-1">{action}</div>}
		</div>
	);
}
