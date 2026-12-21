import * as React from 'react';
import * as DialogPrimitive from '@radix-ui/react-dialog';
import { X } from '@keyline-icons/react';

import { cn } from '@/lib/utils';
import { FOCUS_RING, INK_OVERLAY_SECONDARY } from '@/lib/theme';

const Dialog = DialogPrimitive.Root;
const DialogTrigger = DialogPrimitive.Trigger;
const DialogPortal = DialogPrimitive.Portal;
const DialogClose = DialogPrimitive.Close;

/** Signals descendants (such as `DeleteButton`) that they are already inside a
 *  modal dialog, so destructive confirmations use an inline popover instead of
 *  stacking a second dialog on top. */
const InsideDialogContext = React.createContext(false);

const DialogOverlay = React.forwardRef<
	React.ElementRef<typeof DialogPrimitive.Overlay>,
	React.ComponentPropsWithoutRef<typeof DialogPrimitive.Overlay>
>(({ className, ...props }, ref) => (
	<DialogPrimitive.Overlay
		ref={ref}
		className={cn(
			`data-[state=open]:animate-in data-[state=closed]:animate-out
			data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0 fixed inset-0
			z-50 bg-[#09090b]/60`,
			className
		)}
		{...props}
	/>
));
DialogOverlay.displayName = DialogPrimitive.Overlay.displayName;

const DialogContent = React.forwardRef<
	React.ElementRef<typeof DialogPrimitive.Content>,
	React.ComponentPropsWithoutRef<typeof DialogPrimitive.Content> & {
		/** Drop the corner close button — for a dialog that must stay put while an
		 *  operation runs. Esc and outside-click are separate; the caller owns
		 *  those. */
		hideClose?: boolean;
	}
>(({ className, children, hideClose = false, ...props }, ref) => (
	<DialogPortal>
		<DialogOverlay />
		<DialogPrimitive.Content
			ref={ref}
			className={cn(
				`shadow-popup dialog-content data-[state=closed]:animate-out
				data-[state=closed]:fade-out-0 data-[state=closed]:zoom-out-95 fixed
				top-[50%] left-[50%] z-50 grid w-full max-w-lg translate-x-[-50%]
				translate-y-[-50%] gap-3 overscroll-contain rounded-2xl border
				border-neutral-200 bg-white p-4`,
				className
			)}
			{...props}
		>
			<InsideDialogContext.Provider value={true}>
				{children}
			</InsideDialogContext.Provider>
			{!hideClose && (
				<DialogPrimitive.Close
					className={cn(
						`absolute top-3 right-3 inline-flex h-7 w-7 cursor-pointer
						items-center justify-center rounded-lg text-neutral-500
						transition-colors hover:bg-neutral-100 hover:text-neutral-900
						disabled:pointer-events-none`,
						FOCUS_RING
					)}
				>
					<X className="h-4 w-4" aria-hidden="true" />
					<span className="sr-only">Close</span>
				</DialogPrimitive.Close>
			)}
		</DialogPrimitive.Content>
	</DialogPortal>
));
DialogContent.displayName = DialogPrimitive.Content.displayName;

const DialogHeader = ({
	className,
	...props
}: React.HTMLAttributes<HTMLDivElement>) => (
	<div
		className={cn(
			'flex flex-col space-y-1.5 text-center sm:text-left',
			className
		)}
		{...props}
	/>
);
DialogHeader.displayName = 'DialogHeader';

const DialogFooter = ({
	className,
	...props
}: React.HTMLAttributes<HTMLDivElement>) => (
	<div
		className={cn(
			'flex flex-col-reverse sm:flex-row sm:justify-end sm:space-x-2',
			className
		)}
		{...props}
	/>
);
DialogFooter.displayName = 'DialogFooter';

const DialogTitle = React.forwardRef<
	React.ElementRef<typeof DialogPrimitive.Title>,
	React.ComponentPropsWithoutRef<typeof DialogPrimitive.Title>
>(({ className, ...props }, ref) => (
	<DialogPrimitive.Title
		ref={ref}
		className={cn(
			'text-lg leading-none font-semibold tracking-tight',
			className
		)}
		{...props}
	/>
));
DialogTitle.displayName = DialogPrimitive.Title.displayName;

const DialogDescription = React.forwardRef<
	React.ElementRef<typeof DialogPrimitive.Description>,
	React.ComponentPropsWithoutRef<typeof DialogPrimitive.Description>
>(({ className, ...props }, ref) => (
	<DialogPrimitive.Description
		ref={ref}
		className={cn('text-sm', INK_OVERLAY_SECONDARY, className)}
		{...props}
	/>
));
DialogDescription.displayName = DialogPrimitive.Description.displayName;

export {
	Dialog,
	DialogPortal,
	DialogOverlay,
	DialogTrigger,
	DialogClose,
	DialogContent,
	DialogHeader,
	DialogFooter,
	DialogTitle,
	DialogDescription,
	InsideDialogContext,
};
