import * as React from 'react';
import { Slot } from '@radix-ui/react-slot';
import { cva, type VariantProps } from 'class-variance-authority';

import { cn } from '@/lib/utils';
import { FOCUS_RING, INPUT_FRAME } from '@/lib/theme';

const buttonVariants = cva(
	`inline-flex cursor-pointer select-none items-center justify-center gap-2 whitespace-nowrap rounded-lg text-sm font-medium transition-colors disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg:not([class*='size-'])]:size-4 [&_svg]:shrink-0 ${FOCUS_RING}`,
	{
		variants: {
			variant: {
				default:
					'bg-neutral-900 text-neutral-50 shadow hover:bg-[color-mix(in_srgb,var(--husk-n900)_90%,transparent)]',
				destructive: 'bg-red-600 text-zinc-50 shadow-sm hover:bg-red-600/90',
				outline:
					// `bg-white` → `--husk-white` (#232329) in dark mode reads nearly
					// identical to the settings panel behind it, so the button
					// dissolved into the background. Lift it a step (`--husk-hover`)
					// and give it a visible hairline so it always reads as a control.
					'border border-neutral-200 bg-white shadow-sm hover:bg-neutral-100 hover:text-neutral-900 dark:bg-[var(--husk-hover)] dark:border-[var(--husk-border)] dark:hover:bg-[color-mix(in_srgb,var(--husk-n300)_30%,var(--husk-hover))]',
				secondary:
					'bg-neutral-100 text-neutral-900 shadow-sm hover:bg-[color-mix(in_srgb,var(--husk-n100)_80%,transparent)]',
				ghost: 'hover:bg-neutral-100 hover:text-neutral-900',
				link: 'text-neutral-900 underline-offset-4 hover:underline',
			},
			size: {
				default: 'h-9 px-4 py-2',
				sm: 'h-8 rounded-lg px-3 text-xs',
				lg: 'h-10 rounded-lg px-8',
				icon: 'h-9 w-9',
				'icon-sm': 'h-7 w-7 rounded-md',
				'icon-field': `size-8 ${INPUT_FRAME}`,
			},
		},
		defaultVariants: {
			variant: 'default',
			size: 'default',
		},
	}
);

export interface ButtonProps
	extends
		React.ButtonHTMLAttributes<HTMLButtonElement>,
		VariantProps<typeof buttonVariants> {
	asChild?: boolean;
}

const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
	({ className, variant, size, asChild = false, ...props }, ref) => {
		const Comp = asChild ? Slot : 'button';
		return (
			<Comp
				className={cn(buttonVariants({ variant, size, className }))}
				ref={ref}
				{...props}
			/>
		);
	}
);
Button.displayName = 'Button';

export function ButtonGroup({
	children,
	...props
}: React.ComponentPropsWithoutRef<'div'>) {
	return (
		<div
			{...props}
			role="group"
			className={cn(
				INPUT_FRAME,
				`inline-flex h-8 shrink-0 items-center gap-0.5 px-1 [&>button]:size-6
				[&>button]:shrink-0 [&>button]:rounded-lg`
			)}
		>
			{children}
		</div>
	);
}

export { Button, buttonVariants };
