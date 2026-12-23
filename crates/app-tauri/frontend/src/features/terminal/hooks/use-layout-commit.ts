import { useCallback, useEffect, useRef } from 'react';
import { beginLayoutResize } from '@/lib/layout-resize';

/** Suspend costly terminal fits until React has committed and painted new
 * pane rectangles. The views themselves remain mounted throughout. */
export function useLayoutCommit() {
	const pending = useRef(new Set<{ frame: number; release: () => void }>());
	useEffect(
		() => () => {
			for (const item of pending.current) {
				cancelAnimationFrame(item.frame);
				item.release();
			}
			pending.current.clear();
		},
		[]
	);
	return useCallback((update: () => void, after?: () => void) => {
		const ticket = { frame: 0, release: beginLayoutResize() };
		pending.current.add(ticket);
		update();
		ticket.frame = requestAnimationFrame(() => {
			ticket.frame = requestAnimationFrame(() => {
				pending.current.delete(ticket);
				ticket.release();
				after?.();
			});
		});
	}, []);
}
