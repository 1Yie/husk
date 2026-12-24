import type * as React from 'react';
import { Search, X } from '@keyline-icons/react';
import { Input } from '@/components/ui/input';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';

export function SearchBox({
	value,
	onChange,
	placeholder = '搜索名称或描述',
	className,
	compact = false,
	inputRef,
	onKeyDown,
	onCompositionStart,
	onCompositionUpdate,
	onCompositionEnd,
}: {
	value: string;
	onChange: (v: string) => void;
	placeholder?: string;
	className?: string;
	compact?: boolean;
	inputRef?: React.Ref<HTMLInputElement>;
	onKeyDown?: React.KeyboardEventHandler<HTMLInputElement>;
	onCompositionStart?: React.CompositionEventHandler<HTMLInputElement>;
	onCompositionUpdate?: React.CompositionEventHandler<HTMLInputElement>;
	onCompositionEnd?: React.CompositionEventHandler<HTMLInputElement>;
}) {
	return (
		<div className={cn('relative ml-auto w-full min-w-0 sm:w-56', className)}>
			<Search
				aria-hidden="true"
				className={cn(
					`pointer-events-none absolute top-1/2 -translate-y-1/2
					text-neutral-400`,
					compact ? 'left-2 size-3' : 'left-2.5 size-3.5'
				)}
			/>
			<Input
				aria-label={placeholder}
				ref={inputRef}
				onKeyDown={onKeyDown}
				onCompositionStart={onCompositionStart}
				onCompositionUpdate={onCompositionUpdate}
				onCompositionEnd={onCompositionEnd}
				value={value}
				onChange={(e) => onChange(e.target.value)}
				placeholder={placeholder}
				className={
					compact
						? `h-5 rounded-lg py-0 pr-5 pl-6 text-[11px] leading-4
							focus-visible:ring-2`
						: 'h-7 rounded-lg pr-7 pl-8 text-xs'
				}
			/>
			{value && (
				<button
					type="button"
					aria-label="清除搜索"
					onClick={() => onChange('')}
					className={cn(
						`absolute top-1/2 right-0.5 flex -translate-y-1/2 cursor-pointer
						items-center justify-center rounded-md text-neutral-400
						transition-colors hover:text-neutral-700`,
						compact ? 'size-4' : 'size-6',
						FOCUS_RING
					)}
				>
					<X className="h-3 w-3" aria-hidden="true" />
				</button>
			)}
		</div>
	);
}

/** Case-insensitive substring match over any of `fields`. */
export function matchQuery(
	query: string,
	...fields: (string | undefined | null)[]
) {
	const q = query.trim().toLowerCase();
	return !q || fields.some((f) => !!f && f.toLowerCase().includes(q));
}
