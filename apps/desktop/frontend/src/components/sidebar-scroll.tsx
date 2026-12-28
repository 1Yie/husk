import { useRef, type ComponentPropsWithoutRef } from 'react';
import { useScrollEdges } from '@/components/ui/scroll-edges';

// A single inner wrapper tracks the full list, including asynchronously
// loaded pages. Keep the caller's native scroll and pagination handlers.
export function SidebarScroll(props: ComponentPropsWithoutRef<'div'>) {
	const ref = useRef<HTMLDivElement>(null);
	useScrollEdges(ref, 'fade');
	return <div {...props} ref={ref} />;
}
