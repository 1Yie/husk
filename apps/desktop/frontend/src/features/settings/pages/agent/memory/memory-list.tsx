import { ChevronDown, ChevronUp } from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';

export const PREVIEW_COUNT = 5;

/** Rows past the preview fade in as the list grows, staggered within their
 *  batch; preview rows render plain so the first paint never animates. */
export const revealClass = (index: number) =>
	index < PREVIEW_COUNT
		? undefined
		: cn(
				'animate-in fade-in-0 slide-in-from-top-1 fill-mode-both duration-300 motion-reduce:animate-none',
				[
					'[animation-delay:0ms]',
					'[animation-delay:40ms]',
					'[animation-delay:80ms]',
					'[animation-delay:120ms]',
					'[animation-delay:160ms]',
				][index % PREVIEW_COUNT]
			);

export function MemoryListFooter({
	label,
	listId,
	total,
	visible,
	onMore,
	onCollapse,
}: {
	label: string;
	listId: string;
	total: number;
	visible: number;
	onMore: () => void;
	onCollapse: () => void;
}) {
	if (total <= PREVIEW_COUNT) return null;
	return (
		<div
			className="border-hairline flex flex-wrap items-center justify-between
				gap-2 border-t px-5 py-2.5"
		>
			<span className="text-[11px] text-neutral-500 tabular-nums">
				已显示 {visible} / {total} 条
			</span>
			<div className="ml-auto flex items-center gap-1">
				{visible > PREVIEW_COUNT && (
					<Button
						variant="ghost"
						size="sm"
						className="h-7 gap-1 text-xs text-neutral-500"
						aria-label={`收起${label}`}
						aria-controls={listId}
						onClick={onCollapse}
					>
						<ChevronUp className="h-3.5 w-3.5" /> 收起
					</Button>
				)}
				{visible < total && (
					<Button
						variant="ghost"
						size="sm"
						className="h-7 gap-1 text-xs text-neutral-600"
						aria-label={`显示更多${label}`}
						aria-controls={listId}
						onClick={onMore}
					>
						显示更多{' '}
						<span className="text-[11px] text-neutral-500 tabular-nums">
							剩余 {total - visible} 条
						</span>
						<ChevronDown className="h-3.5 w-3.5" />
					</Button>
				)}
			</div>
		</div>
	);
}
