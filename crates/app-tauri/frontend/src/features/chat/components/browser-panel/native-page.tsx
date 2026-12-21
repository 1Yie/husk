import { useCallback, useLayoutEffect, useRef } from 'react';
import { control, type Target } from '@/lib/agent-ipc/browser';
import { isMac } from '@/lib/platform';

// An image can be decoded before WebKit has composited its first frame.
const painted = () =>
	new Promise<void>((resolve) =>
		requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
	);

const MODAL_OVERLAY_SELECTOR =
	'[role="dialog"][data-state="open"],[role="alertdialog"],dialog[open]';
const FLOATING_OVERLAY_SELECTOR =
	'[data-radix-popper-content-wrapper],[data-file-drop-guide],[role="tooltip"]';

function rectsOverlap(a: DOMRect, b: DOMRect): boolean {
	return (
		a.left < b.right &&
		a.right > b.left &&
		a.top < b.bottom &&
		a.bottom > b.top
	);
}

function detectOverlay(targetRect: DOMRect): 'covered' | 'pending' | 'none' {
	if (document.querySelector(MODAL_OVERLAY_SELECTOR)) return 'covered';
	const nodes = document.querySelectorAll(FLOATING_OVERLAY_SELECTOR);
	let pending = false;
	for (const node of nodes) {
		const box = node.getBoundingClientRect();
		if (box.width === 0 && box.height === 0) {
			pending = true;
			continue;
		}
		if (rectsOverlap(box, targetRect)) return 'covered';
	}
	return pending ? 'pending' : 'none';
}

function nodeTouchesOverlay(node: Node): boolean {
	if (!(node instanceof Element)) return false;
	return (
		node.matches(MODAL_OVERLAY_SELECTOR) ||
		node.matches(FLOATING_OVERLAY_SELECTOR) ||
		Boolean(
			node.querySelector(MODAL_OVERLAY_SELECTOR) ||
				node.querySelector(FLOATING_OVERLAY_SELECTOR)
		)
	);
}

export function NativePage({
	target,
	tab,
	url,
	loading,
	zoom,
	report,
	open,
}: {
	target: Target;
	tab: string;
	url: string;
	loading?: boolean;
	zoom: number;
	report: (error: string) => void;
	open: boolean;
}) {
	const visible = useRef(open);
	const area = useRef<HTMLDivElement>(null);
	const preview = useRef<HTMLImageElement>(null);
	const pending = useRef<Promise<void> | undefined>(undefined);
	const capture = useCallback(
		(image: HTMLImageElement, replace = false) => {
			if (pending.current) return pending.current;
			if (!replace && image.hasAttribute('src')) return Promise.resolve();
			pending.current = control<string>(target, 'pageSnapshot', {
				tab,
				cover: visible.current,
			})
				.then(async (src) => {
					if (preview.current !== image) return;
					image.src = src;
					await image.decode();
					await painted();
				})
				.catch((e) => {
					if (!replace) image.removeAttribute('src');
					throw e;
				})
				.finally(() => {
					pending.current = undefined;
				});
			return pending.current;
		},
		[target, tab]
	);
	const sliding = useRef(false);
	useLayoutEffect(() => {
		const image = preview.current;
		if (!image || !open || sliding.current) return;
		let cancelled = false;
		async function redraw() {
			await pending.current?.catch(() => {});
			if (cancelled || sliding.current || !image?.hasAttribute('src')) return;
			try {
				await capture(image, true);
			} catch {
				// While a menu covers the hidden WebView, WebKit may refuse a fresh
				// snapshot; closing the menu immediately reveals the live zoomed page.
			}
		}
		void redraw();
		return () => {
			cancelled = true;
		};
	}, [zoom, open, capture]);
	const page = useRef(url);
	const refresh = useRef<((now?: boolean) => void) | undefined>(undefined);
	useLayoutEffect(() => {
		visible.current = open;
		const image = preview.current;
		const dock = area.current?.closest('aside');
		const outer = dock?.parentElement;
		if (!isMac || !dock || !outer || !image) {
			if (!open)
				void control(target, 'pageSuspend', { tab }).catch((e) =>
					report(String(e))
				);
			refresh.current?.();
			return;
		}
		const transitions = [
			...outer.getAnimations(),
			...dock.getAnimations(),
		].filter(
			(a) =>
				a instanceof CSSTransition &&
				['width', 'translate', 'transform'].includes(a.transitionProperty)
		);
		let cancelled = false;
		sliding.current = true;
		const instant =
			!open &&
			!transitions.length &&
			(!image.hasAttribute('src') || !!pending.current);
		if (instant)
			outer.style.minWidth = `${dock.offsetLeft + dock.offsetWidth}px`;
		const hide = () =>
			control(target, 'pageHide', { tab }).catch((e) => {
				if (!cancelled) report(String(e));
			});
		async function move() {
			try {
				if (!open) {
					if (!image!.hasAttribute('src') || pending.current) {
						transitions.forEach((t) => t.pause());
						try {
							await capture(image!);
							if (cancelled) return;
							await hide();
							if (!cancelled && instant)
								outer!.style.removeProperty('min-width');
						} catch {
							if (cancelled) return;
							image!.removeAttribute('src');
							await hide();
							if (!cancelled) {
								outer!.style.removeProperty('min-width');
								transitions.forEach((t) => t.finish());
							}
							return;
						}
						if (!cancelled) transitions.forEach((t) => t.play());
					} else {
						await hide();
					}
					return;
				}
				if (transitions.length)
					await Promise.allSettled(transitions.map((t) => t.finished));
				if (pending.current) await pending.current.catch(() => {});
				if (image!.hasAttribute('src')) await painted();
				if (cancelled) return;
				sliding.current = false;
				refresh.current?.(true);
			} finally {
				if (!cancelled && !open) sliding.current = false;
			}
		}
		void move();
		return () => {
			cancelled = true;
			if (instant) outer.style.removeProperty('min-width');
			for (const transition of transitions)
				if (transition.playState === 'paused') transition.play();
		};
	}, [open, target, tab, report, capture]);
	useLayoutEffect(() => {
		if (loading === false || page.current !== url) refresh.current?.();
		page.current = url;
	}, [url, loading]);
	useLayoutEffect(() => {
		const el = area.current;
		if (!el) return;
		const dock = el.closest('aside');
		const outer = dock?.parentElement;
		let moving = false;
		let radius = 0;
		let disposed = false;
		let last = '';
		let raf = 0;
		let running = false;
		let dirty = false;
		let attached = false;
		const hide = (cover = false) =>
			control(target, 'pageHide', { tab, cover }).catch((e) => {
				if (!disposed) report(String(e));
			});
		async function place() {
			raf = 0;
			if (disposed || sliding.current) return;
			if (moving) {
				moving = !![dock, outer].some((node) =>
					node?.getAnimations?.().some((a) => a.playState === 'running')
				);
				if (moving) schedule();
			}
			if (running) {
				dirty = true;
				return;
			}
			const rect = el!.getBoundingClientRect();
			const clip = outer?.getBoundingClientRect();
			const right = Math.min(rect.right, clip?.right ?? innerWidth, innerWidth);
			const visibleWidth = Math.max(
				0,
				Math.round(right) - Math.round(rect.left)
			);
			const geometry = {
				x: Math.max(0, Math.round(rect.left)),
				y: Math.max(0, Math.round(rect.top)),
				width: isMac ? Math.round(rect.width) : visibleWidth,
				height: Math.max(0, Math.round(rect.height) - (isMac ? 0 : radius)),
				radius,
			};
			const overlayState = detectOverlay(rect);
			if (overlayState === 'pending') schedule();
			const overlay = overlayState === 'covered';
			const covered =
				(!visible.current && !moving) ||
				document.hidden ||
				!visibleWidth ||
				!geometry.height ||
				rect.left >= innerWidth ||
				overlay;
			const temporary =
				overlay &&
				visible.current &&
				!document.hidden &&
				!!visibleWidth &&
				!!geometry.height;
			const key = covered
				? temporary
					? 'covered'
					: 'hidden'
				: JSON.stringify(geometry);
			if (last === key) return;
			last = key;
			running = true;
			try {
				if (covered) {
					if (overlay && attached && preview.current && !document.hidden) {
						try {
							await capture(preview.current);
						} catch {
							// Keep the menu reachable even when WebKit cannot snapshot this page.
						}
						if (disposed || sliding.current) return;
					}
					attached = false;
					await hide(temporary);
				} else {
					const show = visible.current && !attached;
					attached = true;
					await control(target, show ? 'pageShow' : 'pageBounds', {
						tab,
						url: show ? page.current : undefined,
						...geometry,
					});
					if (preview.current?.hasAttribute('src')) {
						await painted();
						if (!disposed && !sliding.current)
							preview.current?.removeAttribute('src');
					}
				}
			} catch (e) {
				attached = false;
				if (!disposed) report(String(e));
			} finally {
				running = false;
				if (disposed) void hide();
				else if (dirty) {
					dirty = false;
					void place();
				}
			}
		}
		function schedule() {
			if (!raf) raf = requestAnimationFrame(() => void place());
		}
		function update(now = false) {
			attached = false;
			track();
			if (now) {
				cancelAnimationFrame(raf);
				void place();
			}
		}
		function track(event?: TransitionEvent) {
			if (event && event.target !== dock && event.target !== outer) return;
			last = '';
			moving = !isMac;
			if (dock) {
				const style = getComputedStyle(dock);
				radius = Math.max(
					0,
					Math.round(
						(parseFloat(style.borderBottomLeftRadius) || 0) -
							(parseFloat(style.borderLeftWidth) || 0)
					)
				);
			}
			schedule();
		}
		refresh.current = update;
		const resize = new ResizeObserver(schedule);
		resize.observe(el);
		const overlays = new MutationObserver((records) => {
			for (const record of records) {
				if (record.type === 'attributes') {
					if (nodeTouchesOverlay(record.target)) {
						schedule();
						return;
					}
					continue;
				}
				for (const node of record.addedNodes) {
					if (nodeTouchesOverlay(node)) {
						schedule();
						return;
					}
				}
				for (const node of record.removedNodes) {
					if (nodeTouchesOverlay(node)) {
						schedule();
						return;
					}
				}
			}
		});
		overlays.observe(document.body, {
			childList: true,
			subtree: true,
			attributes: true,
			attributeFilter: ['data-state', 'open'],
		});
		document.addEventListener('visibilitychange', schedule);
		outer?.addEventListener('transitionrun', track);
		dock?.addEventListener('transitionend', schedule);
		outer?.addEventListener('transitionend', schedule);
		window.addEventListener('resize', schedule);
		update();
		return () => {
			disposed = true;
			refresh.current = undefined;
			resize.disconnect();
			overlays.disconnect();
			cancelAnimationFrame(raf);
			document.removeEventListener('visibilitychange', schedule);
			outer?.removeEventListener('transitionrun', track);
			dock?.removeEventListener('transitionend', schedule);
			outer?.removeEventListener('transitionend', schedule);
			window.removeEventListener('resize', schedule);
			void hide();
		};
	}, [target, tab, report, capture]);
	return (
		<div
			ref={area}
			aria-label="网页内容"
			aria-busy={loading}
			className="relative min-h-0 min-w-0 flex-1 overflow-hidden"
		>
			{isMac && (
				<img
					ref={preview}
					alt=""
					draggable={false}
					className="pointer-events-none absolute inset-0 h-full w-full
						select-none [&:not([src])]:hidden"
				/>
			)}
		</div>
	);
}
