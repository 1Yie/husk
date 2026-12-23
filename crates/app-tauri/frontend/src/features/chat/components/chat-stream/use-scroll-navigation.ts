import { useCallback, useLayoutEffect, useRef, type RefObject } from 'react';

export function useScrollNavigation(
	root: RefObject<HTMLElement | null>,
	session?: string
) {
	const active = useRef(false);
	const generation = useRef(0);
	const cleanup = useRef<(() => void) | null>(null);
	const cancel = useCallback(() => {
		generation.current++;
		if (!cleanup.current) return;
		cleanup.current();
		const el = root.current;
		el?.scrollTo({ top: el.scrollTop, behavior: 'instant' });
	}, [root]);
	useLayoutEffect(() => cancel, [session, cancel]);
	const navigate = useCallback(
		(start: () => void, align?: () => void) => {
			cancel();
			const el = root.current;
			if (!el) return;
			active.current = true;
			let timer = 0;
			const stop = () => {
				el.removeEventListener('scroll', progress);
				el.removeEventListener('scrollend', finish);
				window.clearTimeout(timer);
				cleanup.current = null;
				active.current = false;
			};
			const finish = () => {
				stop();
				align?.();
			};
			// WebKit versions without scrollend, and already-aligned targets.
			const progress = () => {
				window.clearTimeout(timer);
				timer = window.setTimeout(finish, 150);
			};
			cleanup.current = stop;
			el.addEventListener('scroll', progress, { passive: true });
			el.addEventListener('scrollend', finish);
			progress();
			start();
		},
		[cancel, root]
	);
	return { active, generation, cancel, navigate };
}
