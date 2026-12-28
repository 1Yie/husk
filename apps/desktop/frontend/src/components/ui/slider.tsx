import * as React from 'react';
import * as SliderPrimitive from '@radix-ui/react-slider';

import { cn } from '@/lib/utils';
import { FOCUS_RING } from '@/lib/theme';

const Slider = React.forwardRef<
	React.ElementRef<typeof SliderPrimitive.Root>,
	React.ComponentPropsWithoutRef<typeof SliderPrimitive.Root>
>(({ className, ...props }, ref) => (
	<SliderPrimitive.Root
		ref={ref}
		className={cn(
			'relative flex w-full cursor-pointer touch-none items-center select-none',
			className
		)}
		{...props}
	>
		<SliderPrimitive.Track
			className="relative h-1.5 w-full grow overflow-hidden rounded-full
				bg-neutral-200"
		>
			<SliderPrimitive.Range className="bg-accent absolute h-full" />
		</SliderPrimitive.Track>
		<SliderPrimitive.Thumb
			className={cn(
				`relative block h-4 w-4 cursor-pointer rounded-full border
				border-neutral-200 bg-neutral-900 shadow transition-colors
				after:absolute after:-inset-1 disabled:pointer-events-none
				disabled:opacity-50`,
				FOCUS_RING
			)}
		/>
	</SliderPrimitive.Root>
));
Slider.displayName = SliderPrimitive.Root.displayName;

export { Slider };
