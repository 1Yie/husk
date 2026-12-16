import type { ReactNode } from 'react';
import {
	Dialog,
	DialogContent,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from '@/components/ui/dialog';
import { cn } from '@/lib/utils';
import { Button } from '@/components/ui/button';

/**
 * The editor-dialog shell every settings pane repeats: title, body, and a
 * footer that is either a single submit button or `secondary` (a destructive
 * action) on the left plus submit on the right.
 *
 * Widths stay per-dialog (`md` default, `sm` for the plugin form, `lg` for
 * editors that carry a long markdown body).
 */
export function FormDialog({
	open,
	onOpenChange,
	title,
	children,
	width = 'md',
	compact = false,
	secondary,
	returnFocus,
	busy = false,
	disabled = false,
	submitLabel,
	busyLabel = '保存中…',
	onSubmit,
}: {
	open: boolean;
	onOpenChange: (open: boolean) => void;
	title: ReactNode;
	children: ReactNode;
	width?: 'md' | 'sm' | 'lg';
	/** Keep short actions inline with a viewport gutter on narrow windows. */
	compact?: boolean;
	/** Left-hand footer slot, e.g. a `DeleteButton` in `text` variant. */
	secondary?: ReactNode;
	returnFocus?: HTMLElement | null;
	busy?: boolean;
	disabled?: boolean;
	submitLabel: string;
	busyLabel?: string;
	onSubmit: () => void;
}) {
	return (
		<Dialog open={open} onOpenChange={onOpenChange}>
			<DialogContent
				aria-describedby={undefined}
				onCloseAutoFocus={(event) => {
					if (returnFocus?.isConnected) {
						event.preventDefault();
						returnFocus.focus({ preventScroll: true });
					}
				}}
				className={cn(
					// Let the main scroller reach the dialog edges without moving its fields.
					'[&>[data-scroll-shadow]>div]:px-4 [&>[data-scroll-shadow]]:-mx-4',
					width === 'sm'
						? 'max-w-sm'
						: width === 'lg'
							? 'max-w-2xl'
							: 'max-w-md',
					compact && 'w-[calc(100vw-2rem)] grid-cols-1'
				)}
			>
				<DialogHeader>
					<DialogTitle>{title}</DialogTitle>
				</DialogHeader>
				{children}
				<DialogFooter
					className={
						compact
							? 'flex-row flex-wrap items-center justify-end gap-2 sm:space-x-0'
							: secondary
								? 'flex justify-between sm:justify-between'
								: undefined
					}
				>
					{secondary}
					<Button
						size="sm"
						className="h-8 text-xs"
						disabled={disabled || busy}
						onClick={onSubmit}
					>
						{busy ? busyLabel : submitLabel}
					</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
