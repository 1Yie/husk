import * as React from 'react';
import * as DropdownMenuPrimitive from '@radix-ui/react-dropdown-menu';
import { Check, ChevronRight, Circle } from '@keyline-icons/react';

import { cn } from '@/lib/utils';
import {
	MENU_CHECKABLE_ITEM_CLASS,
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

// `modal` is removed from the public props: a modal menu makes Radix scroll-lock
// <body> (scrollbar disappears, layout shifts), and every menu here is modeless.
//
// The menu also shares its trigger element with the content (see
// `DropdownMenuContent`): Radix knows it, but doesn't expose it, and the DOM
// link (`aria-labelledby` → trigger id) breaks whenever the trigger brings its
// own `id`.
const TriggerRefContext =
	React.createContext<React.MutableRefObject<HTMLElement | null> | null>(null);

const DropdownMenu = (
	props: Omit<
		React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.Root>,
		'modal'
	>
) => {
	const triggerRef = React.useRef<HTMLElement | null>(null);
	return (
		<TriggerRefContext.Provider value={triggerRef}>
			<DropdownMenuPrimitive.Root modal={false} {...props} />
		</TriggerRefContext.Provider>
	);
};

const DropdownMenuTrigger = React.forwardRef<
	React.ElementRef<typeof DropdownMenuPrimitive.Trigger>,
	React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.Trigger>
>((props, ref) => {
	const triggerRef = React.useContext(TriggerRefContext);
	const composedRef = React.useCallback(
		(node: HTMLButtonElement | null) => {
			if (triggerRef) triggerRef.current = node;
			if (typeof ref === 'function') ref(node);
			else if (ref) ref.current = node;
		},
		[triggerRef, ref]
	);
	return <DropdownMenuPrimitive.Trigger ref={composedRef} {...props} />;
});
DropdownMenuTrigger.displayName = DropdownMenuPrimitive.Trigger.displayName;
const DropdownMenuGroup = DropdownMenuPrimitive.Group;
const DropdownMenuPortal = DropdownMenuPrimitive.Portal;
const DropdownMenuSub = DropdownMenuPrimitive.Sub;
const DropdownMenuRadioGroup = DropdownMenuPrimitive.RadioGroup;

const DropdownMenuSubTrigger = React.forwardRef<
	React.ElementRef<typeof DropdownMenuPrimitive.SubTrigger>,
	React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.SubTrigger> & {
		inset?: boolean;
	}
>(({ className, inset, children, ...props }, ref) => (
	<DropdownMenuPrimitive.SubTrigger
		ref={ref}
		className={cn(MENU_SUB_TRIGGER_CLASS, inset && 'pl-8', className)}
		{...props}
	>
		{children}
		<ChevronRight className="ml-auto h-4 w-4" />
	</DropdownMenuPrimitive.SubTrigger>
));
DropdownMenuSubTrigger.displayName =
	DropdownMenuPrimitive.SubTrigger.displayName;

const DropdownMenuSubContent = React.forwardRef<
	React.ElementRef<typeof DropdownMenuPrimitive.SubContent>,
	React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.SubContent>
>(({ className, onWheel, onTouchMove, ...props }, ref) => {
	const { placed, setRef } = usePopperPlacedRef(ref);
	return (
		<DropdownMenuPrimitive.Portal>
			<DropdownMenuPrimitive.SubContent
				ref={setRef}
				onWheel={stopDialogScrollLock(onWheel)}
				onTouchMove={stopDialogScrollLock(onTouchMove)}
				className={cn(MENU_CONTENT_CLASS, !placed && POPPER_PENDING, className)}
				{...props}
			/>
		</DropdownMenuPrimitive.Portal>
	);
});
DropdownMenuSubContent.displayName =
	DropdownMenuPrimitive.SubContent.displayName;

const DropdownMenuContent = React.forwardRef<
	React.ElementRef<typeof DropdownMenuPrimitive.Content>,
	React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.Content>
>(
	(
		{
			className,
			sideOffset = 4,
			onCloseAutoFocus,
			onInteractOutside,
			onWheel,
			onTouchMove,
			...props
		},
		ref
	) => {
		const { placed, setRef } = usePopperPlacedRef(ref);
		// The portalled content does not contain its trigger. Exempt BOTH pointer
		// and focus events: focusin delivered after pointerdown can otherwise
		// dismiss the menu that this very press just opened.
		const triggerRef = React.useContext(TriggerRefContext);
		return (
			<DropdownMenuPrimitive.Portal>
				<DropdownMenuPrimitive.Content
					ref={setRef}
					sideOffset={sideOffset}
					onInteractOutside={(event) => {
						const target = event.target as Node | null;
						if (target && triggerRef?.current?.contains(target)) {
							event.preventDefault();
						}
						onInteractOutside?.(event);
					}}
					onCloseAutoFocus={(e) => {
						e.preventDefault();
						onCloseAutoFocus?.(e);
					}}
					onWheel={stopDialogScrollLock(onWheel)}
					onTouchMove={stopDialogScrollLock(onTouchMove)}
					className={cn(
						MENU_CONTENT_CLASS,
						!placed && POPPER_PENDING,
						className
					)}
					{...props}
				/>
			</DropdownMenuPrimitive.Portal>
		);
	}
);
DropdownMenuContent.displayName = DropdownMenuPrimitive.Content.displayName;

const DropdownMenuItem = React.forwardRef<
	React.ElementRef<typeof DropdownMenuPrimitive.Item>,
	React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.Item> & {
		inset?: boolean;
		/** Header controls keep their own height instead of adding row padding. */
		density?: 'default' | 'compact';
	}
>(({ className, inset, density = 'default', ...props }, ref) => (
	<DropdownMenuPrimitive.Item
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
DropdownMenuItem.displayName = DropdownMenuPrimitive.Item.displayName;

const DropdownMenuCheckboxItem = React.forwardRef<
	React.ElementRef<typeof DropdownMenuPrimitive.CheckboxItem>,
	React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.CheckboxItem>
>(({ className, children, checked, ...props }, ref) => (
	<DropdownMenuPrimitive.CheckboxItem
		ref={ref}
		className={cn(MENU_CHECKABLE_ITEM_CLASS, className)}
		checked={checked}
		{...props}
	>
		<span
			className="absolute left-2 flex h-3.5 w-3.5 items-center justify-center"
		>
			<DropdownMenuPrimitive.ItemIndicator>
				<Check className="h-4 w-4" />
			</DropdownMenuPrimitive.ItemIndicator>
		</span>
		{children}
	</DropdownMenuPrimitive.CheckboxItem>
));
DropdownMenuCheckboxItem.displayName =
	DropdownMenuPrimitive.CheckboxItem.displayName;

const DropdownMenuRadioItem = React.forwardRef<
	React.ElementRef<typeof DropdownMenuPrimitive.RadioItem>,
	React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.RadioItem>
>(({ className, children, ...props }, ref) => (
	<DropdownMenuPrimitive.RadioItem
		ref={ref}
		className={cn(MENU_CHECKABLE_ITEM_CLASS, className)}
		{...props}
	>
		<span
			className="absolute left-2 flex h-3.5 w-3.5 items-center justify-center"
		>
			<DropdownMenuPrimitive.ItemIndicator>
				<Circle className="h-2 w-2 fill-current" />
			</DropdownMenuPrimitive.ItemIndicator>
		</span>
		{children}
	</DropdownMenuPrimitive.RadioItem>
));
DropdownMenuRadioItem.displayName = DropdownMenuPrimitive.RadioItem.displayName;

const DropdownMenuLabel = React.forwardRef<
	React.ElementRef<typeof DropdownMenuPrimitive.Label>,
	React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.Label> & {
		inset?: boolean;
	}
>(({ className, inset, ...props }, ref) => (
	<DropdownMenuPrimitive.Label
		ref={ref}
		className={cn(MENU_LABEL_CLASS, inset && 'pl-8', className)}
		{...props}
	/>
));
DropdownMenuLabel.displayName = DropdownMenuPrimitive.Label.displayName;

const DropdownMenuSeparator = React.forwardRef<
	React.ElementRef<typeof DropdownMenuPrimitive.Separator>,
	React.ComponentPropsWithoutRef<typeof DropdownMenuPrimitive.Separator>
>(({ className, ...props }, ref) => (
	<DropdownMenuPrimitive.Separator
		ref={ref}
		className={cn(MENU_SEPARATOR_CLASS, className)}
		{...props}
	/>
));
DropdownMenuSeparator.displayName = DropdownMenuPrimitive.Separator.displayName;

const DropdownMenuShortcut = ({
	className,
	...props
}: React.HTMLAttributes<HTMLSpanElement>) => {
	return <span className={cn(MENU_SHORTCUT_CLASS, className)} {...props} />;
};
DropdownMenuShortcut.displayName = 'DropdownMenuShortcut';

export {
	DropdownMenu,
	DropdownMenuTrigger,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuCheckboxItem,
	DropdownMenuRadioItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
	DropdownMenuShortcut,
	DropdownMenuGroup,
	DropdownMenuPortal,
	DropdownMenuSub,
	DropdownMenuSubContent,
	DropdownMenuSubTrigger,
	DropdownMenuRadioGroup,
};
