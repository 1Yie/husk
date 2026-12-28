import { useContext, useLayoutEffect, useState, type ReactNode } from 'react';
import { Bin } from '@keyline-icons/react';
import { cn } from '@/lib/utils';
import { INK_OVERLAY_SECONDARY, OVERLAY_HEADING } from '@/lib/theme';
import { Button } from '@/components/ui/button';
import { ConfirmDialog } from '@/components/ui/confirm-dialog';
import { InsideDialogContext } from '@/components/ui/dialog';
import {
	Popover,
	PopoverContent,
	PopoverTrigger,
} from '@/components/ui/popover';
import { TooltipSimple } from '@/components/ui/tooltip';

/**
 * Delete button that asks before `onConfirm` runs.
 *
 * `variant="row"` is the list-row icon button; `variant="text"` is the labelled
 * button the editor dialogs carry in their footer. Outside a modal it opens a
 * `ConfirmDialog`; inside an already-open modal (`InsideDialogContext`), it
 * confirms in place with a `Popover` so two dialogs never stack.
 */
export function DeleteButton({
	onConfirm,
	variant = 'row',
	label,
	title = '删除',
	confirmTitle,
	confirmDescription = '此操作无法撤销。',
	confirmLabel = '删除',
	confirmationKey,
	busy = false,
	className,
	stopPropagation = false,
}: {
	onConfirm: () => void;
	variant?: 'row' | 'text';
	/** Label for the `text` variant, e.g. "删除提供商". */
	label?: string;
	title?: string;
	/** Confirmation heading; defaults to the button's label or title. */
	confirmTitle?: ReactNode;
	confirmDescription?: ReactNode;
	confirmLabel?: string;
	/** Invalidate stale consent while preserving the trigger and its focus. */
	confirmationKey?: string | number;
	busy?: boolean;
	className?: string;
	/** Set on rows that are themselves clickable (a row click would otherwise
	 *  also toggle them). */
	stopPropagation?: boolean;
}) {
	const [open, setOpen] = useState(false);
	useLayoutEffect(() => setOpen(false), [confirmationKey]);
	const insideDialog = useContext(InsideDialogContext);
	const heading =
		confirmTitle ?? (variant === 'text' ? (label ?? '删除') : title);

	const triggerClick = (e: React.MouseEvent) => {
		if (stopPropagation) e.stopPropagation();
		if (!insideDialog) setOpen(true);
	};

	const button =
		variant === 'text' ? (
			<Button
				size="sm"
				variant="ghost"
				disabled={busy}
				className={cn(
					`h-7 gap-1.5 text-xs text-red-600 hover:text-red-600 dark:text-red-400
						dark:hover:text-red-400`,
					className
				)}
				onClick={triggerClick}
			>
				<Bin className="h-3.5 w-3.5" aria-hidden="true" />
				{label ?? '删除'}
			</Button>
		) : (
			<Button
				variant="ghost"
				size="icon"
				className={cn('h-6 w-6', className)}
				aria-label={title}
				disabled={busy}
				onClick={triggerClick}
			>
				<Bin className="h-3.5 w-3.5" aria-hidden="true" />
			</Button>
		);

	if (insideDialog) {
		return (
			<Popover open={open} onOpenChange={setOpen}>
				<TooltipSimple
					content={title}
					disabled={busy || open || variant === 'text'}
				>
					<PopoverTrigger asChild>{button}</PopoverTrigger>
				</TooltipSimple>
				<PopoverContent
					side="top"
					align="start"
					data-confirm-popover=""
					className="w-72 p-3.5"
					onClick={(e) => {
						if (stopPropagation) e.stopPropagation();
					}}
				>
					<div className="flex flex-col gap-3">
						<div className="flex flex-col gap-1">
							<h4 className={cn('text-sm leading-snug', OVERLAY_HEADING)}>
								{heading}
							</h4>
							<p
								className={cn('text-xs leading-relaxed', INK_OVERLAY_SECONDARY)}
							>
								{confirmDescription}
							</p>
						</div>
						<div className="flex items-center justify-end gap-2">
							<Button
								variant="outline"
								size="sm"
								onClick={() => setOpen(false)}
							>
								取消
							</Button>
							<Button
								variant="destructive"
								size="sm"
								onClick={() => {
									setOpen(false);
									onConfirm();
								}}
							>
								{confirmLabel}
							</Button>
						</div>
					</div>
				</PopoverContent>
			</Popover>
		);
	}

	return (
		<>
			<TooltipSimple content={title} disabled={busy || variant === 'text'}>
				{button}
			</TooltipSimple>
			<ConfirmDialog
				open={open}
				onOpenChange={setOpen}
				title={heading}
				description={confirmDescription}
				confirmLabel={confirmLabel}
				onConfirm={onConfirm}
			/>
		</>
	);
}
