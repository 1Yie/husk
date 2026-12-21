import * as React from 'react';
import * as PopoverPrimitive from '@radix-ui/react-popover';

import { cn } from '@/lib/utils';
import { SURFACE_OVERLAY } from '@/lib/theme';
import { stopDialogScrollLock } from '@/components/ui/menu-styles';
import {
	POPPER_PENDING,
	usePopperPlacedRef,
} from '@/components/ui/use-popper-placed';

const Popover = PopoverPrimitive.Root;

const PopoverTrigger = PopoverPrimitive.Trigger;

const PopoverAnchor = PopoverPrimitive.Anchor;

const PopoverContent = React.forwardRef<
	React.ElementRef<typeof PopoverPrimitive.Content>,
	React.ComponentPropsWithoutRef<typeof PopoverPrimitive.Content>
>(
	(
		{
			className,
			align = 'center',
			sideOffset = 4,
			onWheel,
			onTouchMove,
			...props
		},
		ref
	) => {
		const { placed, setRef } = usePopperPlacedRef(ref);
		return (
			<PopoverPrimitive.Portal>
				<PopoverPrimitive.Content
					ref={setRef}
					align={align}
					sideOffset={sideOffset}
					onWheel={stopDialogScrollLock(onWheel)}
					onTouchMove={stopDialogScrollLock(onTouchMove)}
					className={cn(
						`shadow-popup data-[state=open]:animate-in
						data-[state=closed]:animate-out data-[state=closed]:fade-out-0
						data-[state=open]:fade-in-0 data-[state=closed]:zoom-out-95
						data-[state=open]:zoom-in-95 data-[side=bottom]:slide-in-from-top-1
						data-[side=left]:slide-in-from-right-1
						data-[side=right]:slide-in-from-left-1
						data-[side=top]:slide-in-from-bottom-1 z-50 w-72 overscroll-contain
						p-4 text-neutral-900 duration-100 ease-out outline-none`,
						SURFACE_OVERLAY,
						!placed && POPPER_PENDING,
						className
					)}
					{...props}
				/>
			</PopoverPrimitive.Portal>
		);
	}
);
PopoverContent.displayName = PopoverPrimitive.Content.displayName;

export { Popover, PopoverTrigger, PopoverContent, PopoverAnchor };
