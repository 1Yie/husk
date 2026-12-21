import type * as React from 'react';
import {
	INK_OVERLAY_SECONDARY,
	OVERLAY_DIVIDER,
	SURFACE_OVERLAY,
	SURFACE_OVERLAY_FOCUS,
	SURFACE_OVERLAY_OPEN,
} from '@/lib/theme';

/** Shared surface and animation contract for portalled menus (DropdownMenu, ContextMenu). */
export const MENU_CONTENT_CLASS = [
	'z-50 min-w-[8rem] overflow-hidden p-1 text-neutral-900 shadow-popup',
	'duration-100 ease-out data-[state=open]:animate-in',
	'data-[state=closed]:animate-out data-[state=closed]:fade-out-0',
	'data-[state=open]:fade-in-0 data-[state=closed]:zoom-out-95',
	'data-[state=open]:zoom-in-95 data-[side=bottom]:slide-in-from-top-1',
	'data-[side=left]:slide-in-from-right-1',
	'data-[side=right]:slide-in-from-left-1',
	'data-[side=top]:slide-in-from-bottom-1',
	SURFACE_OVERLAY,
].join(' ');

export const MENU_SUB_TRIGGER_CLASS = [
	'flex cursor-pointer select-none items-center rounded-lg px-2 py-1.5',
	'text-sm outline-none data-[disabled]:cursor-default',
	SURFACE_OVERLAY_FOCUS,
	SURFACE_OVERLAY_OPEN,
].join(' ');

export const MENU_ITEM_BASE_CLASS = [
	'relative flex cursor-pointer select-none items-center rounded-lg text-sm',
	'outline-none transition-colors focus:text-neutral-900',
	'data-[disabled]:pointer-events-none data-[disabled]:cursor-default',
	'data-[disabled]:opacity-50',
	SURFACE_OVERLAY_FOCUS,
].join(' ');

export const MENU_CHECKABLE_ITEM_CLASS = [
	'relative flex cursor-pointer select-none items-center rounded-lg py-1.5',
	'pl-8 pr-2 text-sm outline-none transition-colors focus:text-neutral-900',
	'data-[disabled]:pointer-events-none data-[disabled]:cursor-default',
	'data-[disabled]:opacity-50',
	SURFACE_OVERLAY_FOCUS,
].join(' ');

export const MENU_LABEL_CLASS = [
	'px-2 py-1.5 text-xs font-normal',
	INK_OVERLAY_SECONDARY,
].join(' ');

export const MENU_SEPARATOR_CLASS = ['mx-0 my-1 h-px', OVERLAY_DIVIDER].join(
	' '
);

export const MENU_SHORTCUT_CLASS = [
	'ml-auto text-xs tracking-widest',
	INK_OVERLAY_SECONDARY,
].join(' ');

/** An open modal Dialog scroll-locks everything outside itself: its document-level
 *  wheel/touch guard cancels any scroll whose target is not inside the dialog,
 *  and portalled menus/popovers mount on <body>. Stopping the event keeps a menu
 *  or popover opened from a dialog scrollable. */
export function stopDialogScrollLock<E extends React.SyntheticEvent>(
	handler?: (event: E) => void
) {
	return (event: E) => {
		event.stopPropagation();
		handler?.(event);
	};
}
