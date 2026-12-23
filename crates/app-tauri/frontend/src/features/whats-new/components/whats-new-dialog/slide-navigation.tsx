import { ChevronLeft, ChevronRight } from '@keyline-icons/react';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';

interface Props {
	count: number;
	index: number;
	move: (delta: number) => void;
}

export function SlideNavigation({ count, index, move }: Props) {
	if (count < 2) return null;
	return (
		<div
			className="flex items-center gap-1"
			role="group"
			aria-label="切换新功能"
		>
			<button
				type="button"
				onClick={() => move(-1)}
				aria-label="上一项"
				className={cn(
					`inline-flex size-6 cursor-pointer items-center justify-center
					rounded-md text-neutral-500 transition-colors hover:bg-neutral-100
					hover:text-neutral-800`,
					FOCUS_RING
				)}
			>
				<ChevronLeft className="size-3.5" aria-hidden="true" />
			</button>
			<div className="flex items-center gap-1 px-0.5">
				{Array.from({ length: count }, (_, idx) => (
					<button
						key={idx}
						type="button"
						onClick={() => move(idx - index)}
						aria-label={`查看第 ${idx + 1} 项`}
						aria-current={idx === index ? 'true' : undefined}
						className={cn(
							`h-1.5 cursor-pointer rounded-full transition-all
							motion-reduce:transition-none`,
							idx === index
								? 'w-4 bg-neutral-800 dark:bg-neutral-200'
								: 'w-1.5 bg-neutral-300 hover:bg-neutral-400',
							FOCUS_RING
						)}
					/>
				))}
			</div>
			<button
				type="button"
				onClick={() => move(1)}
				aria-label="下一项"
				className={cn(
					`inline-flex size-6 cursor-pointer items-center justify-center
					rounded-md text-neutral-500 transition-colors hover:bg-neutral-100
					hover:text-neutral-800`,
					FOCUS_RING
				)}
			>
				<ChevronRight className="size-3.5" aria-hidden="true" />
			</button>
		</div>
	);
}
