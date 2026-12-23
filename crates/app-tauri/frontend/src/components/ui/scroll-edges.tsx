import {
	useLayoutEffect,
	useRef,
	useState,
	type ComponentPropsWithoutRef,
	type RefObject,
} from 'react';
import { cn } from '@/lib/utils';

const EDGE_FADE_PX = 24;

function edgeStrength(distance: number, range: number): number {
	if (range <= 0.5 || distance <= 0.5) return 0;
	return Math.min(1, distance / EDGE_FADE_PX);
}

// Observe a single content box so paging, font changes and async content
// update the edges without a renderer subscription or a list of row observers.
export function useScrollEdges(
	ref: RefObject<HTMLElement | null>,
	effect: 'fade' | 'shadow' | false = 'shadow'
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
			target.dataset.scrollShadow = 'both';
		}
		let lastTop = '';
		let lastBottom = '';
		const update = () => {
			const range = Math.max(0, viewport.scrollHeight - viewport.clientHeight);
			const top = Math.max(0, Math.min(range, viewport.scrollTop));
			const bottom = Math.max(0, range - top);
			const topOn = top > 0.5;
			const bottomOn = bottom > 0.5;
			target.toggleAttribute(`${prefix}-top`, topOn);
			target.toggleAttribute(`${prefix}-bottom`, bottomOn);

			const topRatio = edgeStrength(top, range);
			const bottomRatio = edgeStrength(bottom, range);
			if (effect === 'fade') {
				const nextTop = `${(topRatio * 10).toFixed(2)}px`;
				const nextBottom = `${(bottomRatio * 14).toFixed(2)}px`;
				if (nextTop !== lastTop) {
					lastTop = nextTop;
					target.style.setProperty('--fade-top', nextTop);
				}
				if (nextBottom !== lastBottom) {
					lastBottom = nextBottom;
					target.style.setProperty('--fade-bottom', nextBottom);
				}
			} else {
				const nextTop = topRatio.toFixed(3);
				const nextBottom = bottomRatio.toFixed(3);
				if (nextTop !== lastTop) {
					lastTop = nextTop;
					target.style.setProperty('--scroll-shadow-top', nextTop);
				}
				if (nextBottom !== lastBottom) {
					lastBottom = nextBottom;
					target.style.setProperty('--scroll-shadow-bottom', nextBottom);
				}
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
			if (effect !== 'fade') {
				delete target.dataset.scrollShadow;
				target.style.removeProperty('--scroll-shadow-top');
				target.style.removeProperty('--scroll-shadow-bottom');
			} else {
				target.style.removeProperty('--fade-top');
				target.style.removeProperty('--fade-bottom');
			}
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
 * box the caller wraps the scroller in, scales smoothly with scroll distance
 * over the edge zone, and only shows while the content overflows that way.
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
	const leftRef = useRef<HTMLSpanElement>(null);
	const rightRef = useRef<HTMLSpanElement>(null);
	useLayoutEffect(() => {
		const viewport = scrollRef.current;
		if (!viewport) return;
		let lastLeft = '';
		let lastRight = '';
		const update = () => {
			const range = Math.max(0, viewport.scrollWidth - viewport.clientWidth);
			const left = Math.max(0, Math.min(range, viewport.scrollLeft));
			const right = Math.max(0, range - left);
			const next = { left: left > 0.5, right: right > 0.5 };
			setEdges((prev) =>
				prev.left === next.left && prev.right === next.right ? prev : next
			);
			const nextLeft = edgeStrength(left, range).toFixed(3);
			const nextRight = edgeStrength(right, range).toFixed(3);
			if (nextLeft !== lastLeft) {
				lastLeft = nextLeft;
				leftRef.current?.style.setProperty('--x-shadow-opacity', nextLeft);
			}
			if (nextRight !== lastRight) {
				lastRight = nextRight;
				rightRef.current?.style.setProperty('--x-shadow-opacity', nextRight);
			}
		};
		update();
		let mutationRaf = 0;
		const scheduleMutationUpdate = () => {
			if (mutationRaf) return;
			mutationRaf = requestAnimationFrame(() => {
				mutationRaf = 0;
				update();
			});
		};
		const resize = new ResizeObserver(update);
		resize.observe(viewport);
		const mutations = new MutationObserver(scheduleMutationUpdate);
		mutations.observe(viewport, {
			childList: true,
			characterData: true,
			subtree: true,
		});
		viewport.addEventListener('scroll', update, { passive: true });
		return () => {
			viewport.removeEventListener('scroll', update);
			if (mutationRaf) cancelAnimationFrame(mutationRaf);
			resize.disconnect();
			mutations.disconnect();
		};
	}, [scrollRef]);
	return (
		<>
			<span
				ref={leftRef}
				aria-hidden
				data-x-shadow="left"
				data-on={edges.left}
			/>
			<span
				ref={rightRef}
				aria-hidden
				data-x-shadow="right"
				data-on={edges.right}
			/>
		</>
	);
}
