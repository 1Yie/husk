import * as React from 'react';
import * as ContextMenuPrimitive from '@radix-ui/react-context-menu';
import { ChevronRight } from '@keyline-icons/react';

import { cn } from '@/lib/utils';
import {
	MENU_CONTENT_CLASS,
	MENU_ITEM_BASE_CLASS,
	MENU_LABEL_CLASS,
	MENU_SEPARATOR_CLASS,
	MENU_SHORTCUT_CLASS,
	MENU_SUB_TRIGGER_CLASS,
	stopDialogScrollLock,
} from '@/components/ui/menu-styles';
import {
	POPPER_PENDING,
	usePopperPlacedRef,
} from '@/components/ui/use-popper-placed';

// Same visual contract as dropdown-menu.tsx — one menu look across the app.
// modal={false}: Radix's modal branch mounts a focus trap + body scroll-lock
// whose extra work delayed first paint — the top-left flash on right-click.
const ContextMenu = (
	props: React.ComponentPropsWithoutRef<typeof ContextMenuPrimitive.Root>
) => <ContextMenuPrimitive.Root modal={false} {...props} />;
ContextMenu.displayName = 'ContextMenu';

// `data-allow-contextmenu` marks the trigger for the app-wide native-menu
// guard (App.tsx): the global contextmenu suppressor must not preventDefault
// on our own triggers or the custom menu never opens.
const ContextMenuTrigger = React.forwardRef<
	React.ElementRef<typeof ContextMenuPrimitive.Trigger>,
	React.ComponentPropsWithoutRef<typeof ContextMenuPrimitive.Trigger>
>(({ ...props }, ref) => (
	<ContextMenuPrimitive.Trigger
		ref={ref}
		data-allow-contextmenu=""
		{...props}
	/>
));
ContextMenuTrigger.displayName = ContextMenuPrimitive.Trigger.displayName;
const ContextMenuGroup = ContextMenuPrimitive.Group;
const ContextMenuPortal = ContextMenuPrimitive.Portal;
const ContextMenuSub = ContextMenuPrimitive.Sub;
const ContextMenuRadioGroup = ContextMenuPrimitive.RadioGroup;

const ContextMenuSubTrigger = React.forwardRef<
	React.ElementRef<typeof ContextMenuPrimitive.SubTrigger>,
	React.ComponentPropsWithoutRef<typeof ContextMenuPrimitive.SubTrigger> & {
		inset?: boolean;
	}
>(({ className, inset, children, ...props }, ref) => (
	<ContextMenuPrimitive.SubTrigger
		ref={ref}
		className={cn(MENU_SUB_TRIGGER_CLASS, inset && 'pl-8', className)}
		{...props}
	>
		{children}
		<ChevronRight className="ml-auto h-4 w-4" aria-hidden="true" />
	</ContextMenuPrimitive.SubTrigger>
));
ContextMenuSubTrigger.displayName = ContextMenuPrimitive.SubTrigger.displayName;

const ContextMenuSubContent = React.forwardRef<
	React.ElementRef<typeof ContextMenuPrimitive.SubContent>,
	React.ComponentPropsWithoutRef<typeof ContextMenuPrimitive.SubContent>
>(({ className, onWheel, onTouchMove, ...props }, ref) => {
	const { placed, setRef } = usePopperPlacedRef(ref);
	return (
		<ContextMenuPrimitive.Portal>
			<ContextMenuPrimitive.SubContent
				ref={setRef}
				onWheel={stopDialogScrollLock(onWheel)}
				onTouchMove={stopDialogScrollLock(onTouchMove)}
				className={cn(MENU_CONTENT_CLASS, !placed && POPPER_PENDING, className)}
				{...props}
			/>
		</ContextMenuPrimitive.Portal>
	);
});
ContextMenuSubContent.displayName = ContextMenuPrimitive.SubContent.displayName;

const ContextMenuContent = React.forwardRef<
	React.ElementRef<typeof ContextMenuPrimitive.Content>,
	React.ComponentPropsWithoutRef<typeof ContextMenuPrimitive.Content>
>(({ className, onCloseAutoFocus, onWheel, onTouchMove, ...props }, ref) => {
	const { placed, setRef } = usePopperPlacedRef(ref);
	return (
		<ContextMenuPrimitive.Portal>
			<ContextMenuPrimitive.Content
				ref={setRef}
				collisionPadding={8}
				onWheel={stopDialogScrollLock(onWheel)}
				onTouchMove={stopDialogScrollLock(onTouchMove)}
				onCloseAutoFocus={(e) => {
					e.preventDefault();
					onCloseAutoFocus?.(e);
				}}
				className={cn(MENU_CONTENT_CLASS, !placed && POPPER_PENDING, className)}
				{...props}
			/>
		</ContextMenuPrimitive.Portal>
	);
});
ContextMenuContent.displayName = ContextMenuPrimitive.Content.displayName;

const ContextMenuItem = React.forwardRef<
	React.ElementRef<typeof ContextMenuPrimitive.Item>,
	React.ComponentPropsWithoutRef<typeof ContextMenuPrimitive.Item> & {
		inset?: boolean;
		density?: 'default' | 'compact';
	}
>(({ className, inset, density = 'default', ...props }, ref) => (
	<ContextMenuPrimitive.Item
		ref={ref}
		className={cn(
			MENU_ITEM_BASE_CLASS,
			density === 'compact' ? 'p-0' : 'px-2 py-1.5',
			inset && 'pl-8',
			className
		)}
		{...props}
	/>
));
ContextMenuItem.displayName = ContextMenuPrimitive.Item.displayName;

const ContextMenuSeparator = React.forwardRef<
	React.ElementRef<typeof ContextMenuPrimitive.Separator>,
	React.ComponentPropsWithoutRef<typeof ContextMenuPrimitive.Separator>
>(({ className, ...props }, ref) => (
	<ContextMenuPrimitive.Separator
		ref={ref}
		className={cn(MENU_SEPARATOR_CLASS, className)}
		{...props}
	/>
));
ContextMenuSeparator.displayName = ContextMenuPrimitive.Separator.displayName;

const ContextMenuLabel = React.forwardRef<
	React.ElementRef<typeof ContextMenuPrimitive.Label>,
	React.ComponentPropsWithoutRef<typeof ContextMenuPrimitive.Label> & {
		inset?: boolean;
	}
>(({ className, inset, ...props }, ref) => (
	<ContextMenuPrimitive.Label
		ref={ref}
		className={cn(MENU_LABEL_CLASS, inset && 'pl-8', className)}
		{...props}
	/>
));
ContextMenuLabel.displayName = ContextMenuPrimitive.Label.displayName;

const ContextMenuShortcut = ({
	className,
	...props
}: React.HTMLAttributes<HTMLSpanElement>) => {
	return <span className={cn(MENU_SHORTCUT_CLASS, className)} {...props} />;
};
ContextMenuShortcut.displayName = 'ContextMenuShortcut';

export {
	ContextMenu,
	ContextMenuTrigger,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuLabel,
	ContextMenuSeparator,
	ContextMenuShortcut,
	ContextMenuGroup,
	ContextMenuPortal,
	ContextMenuSub,
	ContextMenuSubContent,
	ContextMenuSubTrigger,
	ContextMenuRadioGroup,
};
