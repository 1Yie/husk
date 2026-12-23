// Keep both observers stable. Switching overscan should only notify the
// difference between the two windows, never re-observe an entire history.
const OVERSCAN = 600;
const FAST_OVERSCAN = 1400;
export function createScrollWindow(root: HTMLElement, resizing: () => boolean) {
	const callbacks = new Map<Element, (visible: boolean) => void>();
	const near = new Set<Element>();
	const wide = new Set<Element>();
	let fast = false;
	let timer = 0;
	let expandRaf = 0;
	const watch = (margin: number, set: Set<Element>) =>
		new IntersectionObserver(
			(entries) => {
				for (const entry of entries) {
					const { target, isIntersecting } = entry;
					if (!callbacks.has(target)) continue;
					if (isIntersecting) set.add(target);
					else set.delete(target);
					if (!resizing() && set === (fast ? wide : near))
						callbacks.get(target)?.(isIntersecting);
				}
			},
			{ root, rootMargin: `${margin}px 0px` }
		);
	const extended = watch(FAST_OVERSCAN, wide);
	const normal = watch(OVERSCAN, near);
	function flushFast(value: boolean) {
		if (resizing()) return;
		for (const el of wide) if (!near.has(el)) callbacks.get(el)?.(value);
	}
	function changeSpeed(value: boolean) {
		if (value === fast) return;
		fast = value;
		if (expandRaf) {
			cancelAnimationFrame(expandRaf);
			expandRaf = 0;
		}
		if (resizing()) return;
		// Defer the wide-window fan-out out of the scroll event itself so
		// wheel/trackpad input stays responsive; shrinking cancels pending bursts.
		expandRaf = requestAnimationFrame(() => {
			expandRaf = 0;
			if (fast === value) flushFast(value);
		});
	}
	let lastTime = 0;
	let lastTop = root.scrollTop;
	function scroll() {
		const now = performance.now();
		const top = root.scrollTop;
		const elapsed = now - lastTime;
		const distance = Math.abs(top - lastTop);
		lastTime = now;
		lastTop = top;
		if (elapsed > 100 || distance < Math.max(40, elapsed * 3)) return;
		changeSpeed(true);
		window.clearTimeout(timer);
		timer = window.setTimeout(() => changeSpeed(false), 180);
	}
	root.addEventListener('scroll', scroll, { passive: true });
	return {
		// Rebasing the column after a gesture is not another fast flick.
		syncPosition(top: number) {
			lastTop = top;
		},
		margin: () => (fast ? FAST_OVERSCAN : OVERSCAN),
		observe(el: Element, onChange: (visible: boolean) => void) {
			callbacks.set(el, onChange);
			normal.observe(el);
			extended.observe(el);
			return () => {
				callbacks.delete(el);
				near.delete(el);
				wide.delete(el);
				normal.unobserve(el);
				extended.unobserve(el);
			};
		},
		refresh(isNear: (el: Element) => boolean) {
			for (const [el, notify] of callbacks)
				if (el.isConnected) notify(isNear(el));
		},
		disconnect() {
			root.removeEventListener('scroll', scroll);
			window.clearTimeout(timer);
			if (expandRaf) cancelAnimationFrame(expandRaf);
			normal.disconnect();
			extended.disconnect();
			callbacks.clear();
			near.clear();
			wide.clear();
		},
	};
}
