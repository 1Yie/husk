import * as React from 'react';
import * as ScrollAreaPrimitive from '@radix-ui/react-scroll-area';

import { cn } from '@/lib/utils';
import { useScrollEdges } from '@/components/ui/scroll-edges';

const ScrollArea = React.forwardRef<
	React.ElementRef<typeof ScrollAreaPrimitive.Root>,
	React.ComponentPropsWithoutRef<typeof ScrollAreaPrimitive.Root>
>(({ className, children, ...props }, ref) => {
	const viewport = React.useRef<HTMLDivElement>(null);
	useScrollEdges(viewport);
	return (
		<ScrollAreaPrimitive.Root
			ref={ref}
			className={cn('relative overflow-hidden', className)}
			{...props}
		>
			{/* The viewport fills the root, so the root's size — never the content's — sets the box. */}
			<ScrollAreaPrimitive.Viewport
				ref={viewport}
				className="absolute inset-0 rounded-[inherit] [&>div]:!block"
			>
				{children}
			</ScrollAreaPrimitive.Viewport>
			<ScrollBar />
			<ScrollAreaPrimitive.Corner />
		</ScrollAreaPrimitive.Root>
	);
});
ScrollArea.displayName = ScrollAreaPrimitive.Root.displayName;

const ScrollBar = React.forwardRef<
	React.ElementRef<typeof ScrollAreaPrimitive.ScrollAreaScrollbar>,
	React.ComponentPropsWithoutRef<typeof ScrollAreaPrimitive.ScrollAreaScrollbar>
>(({ className, orientation = 'vertical', ...props }, ref) => (
	<ScrollAreaPrimitive.ScrollAreaScrollbar
		ref={ref}
		orientation={orientation}
		className={cn(
			'flex touch-none p-px transition-colors select-none',
			orientation === 'vertical' &&
				'h-full w-2.5 border-l border-l-transparent',
			orientation === 'horizontal' &&
				'h-2.5 flex-col border-t border-t-transparent',
			className
		)}
		{...props}
	>
		<ScrollAreaPrimitive.ScrollAreaThumb
			className="relative flex-1 rounded-full bg-neutral-300
				hover:bg-neutral-400 dark:bg-[var(--husk-subtle-thumb)]
				dark:hover:bg-[var(--husk-subtle-thumb-hover)]"
		/>
	</ScrollAreaPrimitive.ScrollAreaScrollbar>
));
ScrollBar.displayName = ScrollAreaPrimitive.ScrollAreaScrollbar.displayName;

export { ScrollArea, ScrollBar };
