import { ChevronDown } from '@keyline-icons/react';
import { cn } from '@/lib/utils';

export function ActivityChevron({ open }: { open: boolean }) {
	return (
		<ChevronDown
			aria-hidden
			className={cn(
				`size-3.5 shrink-0 text-neutral-400 transition-transform duration-200
				ease-in-out motion-reduce:transition-none`,
				!open && '-rotate-90'
			)}
		/>
	);
}
