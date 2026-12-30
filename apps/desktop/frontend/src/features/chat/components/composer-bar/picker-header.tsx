import { ChevronLeft } from '@keyline-icons/react';
import {
	INK_OVERLAY_SECONDARY,
	OVERLAY_HEADING,
	SURFACE_OVERLAY_HOVER,
} from '@/lib/theme';
import { cn } from '@/lib/utils';

/** The header every drilled-in level carries: back arrow, title, and whatever
 *  the level wants on the right (a wire mapping, a count). */
export function LevelHeader({
	title,
	onBack,
	trailing,
}: {
	title: string;
	onBack: () => void;
	trailing?: React.ReactNode;
}) {
	return (
		<div className="flex min-h-9 items-center gap-1 px-2 py-1">
			<button
				type="button"
				aria-label="返回"
				onClick={(e) => {
					e.stopPropagation();
					onBack();
				}}
				className={cn(
					`relative flex size-5 flex-none items-center justify-center rounded-md
					transition-colors after:absolute after:-inset-y-1 after:-right-1
					after:-left-2 hover:text-neutral-800`,
					INK_OVERLAY_SECONDARY,
					SURFACE_OVERLAY_HOVER
				)}
			>
				<ChevronLeft className="size-4" />
			</button>
			<span className={cn('text-xs leading-5', OVERLAY_HEADING)}>{title}</span>
			{trailing && (
				<div className="flex min-w-0 flex-1 items-center justify-end gap-2">
					{trailing}
				</div>
			)}
		</div>
	);
}
