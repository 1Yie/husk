import {
	useLayoutEffect,
	useRef,
	useState,
	type ComponentPropsWithoutRef,
	type RefObject,
} from 'react';
import { cn } from '@/lib/utils';

// Observe a single content box so paging, font changes and async content
// update the edges without a renderer subscription or a list of row observers.
export function useScrollEdges(
	ref: RefObject<HTMLElement | null>,
	effect: 'fade' | 'shadow' | 'shadow-top' | false = 'shadow'
) {
	useLayoutEffect(() => {
		const viewport = ref.current;
		const content = viewport?.firstElementChild;
		if (!effect || !viewport || !content) return;

		// Fades mask the scroller. Shadows belong to its stationary, positioned frame.
		const target = effect === 'fade' ? viewport : viewport.parentElement;
		if (!target) return;
		const prefix = effect === 'fade' ? 'data-fade' : 'data-shadow';
		if (effect !== 'fade') {
			target.dataset.scrollShadow = effect === 'shadow-top' ? 'top' : 'both';
		}
		const update = () => {
			const range = viewport.scrollHeight - viewport.clientHeight;
			const top = Math.max(0, Math.min(range, viewport.scrollTop));
			target.toggleAttribute(`${prefix}-top`, top > 0.5);
			if (effect !== 'shadow-top') {
				target.toggleAttribute(`${prefix}-bottom`, range - top > 0.5);
			}
		};
		update();
		const resize = new ResizeObserver(update);
		resize.observe(viewport);
		resize.observe(content);
		viewport.addEventListener('scroll', update, { passive: true });
		return () => {
			viewport.removeEventListener('scroll', update);
			resize.disconnect();
			if (effect !== 'fade') delete target.dataset.scrollShadow;
			target.removeAttribute(`${prefix}-top`);
			target.removeAttribute(`${prefix}-bottom`);
		};
	}, [ref, effect]);
}

export function ScrollBody({
	className,
	contentClassName,
	children,
	...props
}: ComponentPropsWithoutRef<'div'> & { contentClassName?: string }) {
	const ref = useRef<HTMLDivElement>(null);
	useScrollEdges(ref);
	return (
		<div className={cn('relative flex min-h-0 flex-col', className)}>
			<div {...props} ref={ref} className="min-h-0 flex-auto overflow-y-auto">
				<div className={contentClassName}>{children}</div>
			</div>
		</div>
	);
}

/**
 * Horizontal edge shadows for one scroller.
 *
 * The vertical pair is drawn by the scrolling frame's own `::before`/`::after`
 * (`[data-scroll-shadow]`), so a box that scrolls both ways cannot use those for
 * its sides — these are two real strips instead. Each sits inside the `relative`
 * box the caller wraps the scroller in, follows the same shadow token and 200 ms
 * fade, and only shows while the content overflows that way.
 *
 * The width is re-checked on scroll, on resize, and on content changes: a wider
 * line arriving (streamed text, a revealed row) never fires a scroll event.
 */
export function ScrollShadowsX({
	scrollRef,
}: {
	scrollRef: RefObject<HTMLElement | null>;
}) {
	const [edges, setEdges] = useState({ left: false, right: false });
	useLayoutEffect(() => {
		const viewport = scrollRef.current;
		if (!viewport) return;
		const update = () => {
			const range = viewport.scrollWidth - viewport.clientWidth;
			const left = Math.max(0, Math.min(range, viewport.scrollLeft));
			const next = { left: left > 0.5, right: range - left > 0.5 };
			setEdges((prev) =>
				prev.left === next.left && prev.right === next.right ? prev : next
			);
		};
		update();
		const resize = new ResizeObserver(update);
		resize.observe(viewport);
		const mutations = new MutationObserver(update);
		mutations.observe(viewport, {
			childList: true,
			characterData: true,
			subtree: true,
		});
		viewport.addEventListener('scroll', update, { passive: true });
		return () => {
			viewport.removeEventListener('scroll', update);
			resize.disconnect();
			mutations.disconnect();
		};
	}, [scrollRef]);
	return (
		<>
			<span aria-hidden data-x-shadow="left" data-on={edges.left} />
			<span aria-hidden data-x-shadow="right" data-on={edges.right} />
		</>
	);
}
