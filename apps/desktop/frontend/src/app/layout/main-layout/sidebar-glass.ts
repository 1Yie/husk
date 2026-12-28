import { invoke, isTauri } from '@tauri-apps/api/core';
import { useEffect, type RefObject } from 'react';
import { framedShell } from '@/lib/platform';

interface Surface {
	x: number;
	y: number;
	width: number;
	height: number;
	viewportWidth: number;
	viewportHeight: number;
	background: number[];
	dark: boolean;
}

interface Update {
	revision: number;
	surface: Surface | null;
	settle: (active: boolean, failed?: boolean) => void;
}
interface Queue {
	busy: boolean;
	pending: Update | null;
	revision: number;
}

// One document owns one native surface, including across StrictMode and HMR.
const queue: Queue = import.meta.hot?.data?.sidebarGlassQueue ?? {
	busy: false,
	pending: null,
	revision: 0,
};
if (import.meta.hot) {
	import.meta.hot.dispose((data) => {
		data.sidebarGlassQueue = queue;
	});
}

async function drain() {
	if (queue.busy || !queue.pending) return;
	const next = queue.pending;
	queue.pending = null;
	queue.busy = true;
	try {
		const active = await invoke<boolean>('sidebar_glass_update', {
			revision: next.revision,
			surface: next.surface,
		});
		next.settle(active, false);
	} catch (error) {
		console.error('Sidebar glass native command failed', error);
		next.settle(false, true);
	} finally {
		queue.busy = false;
		void drain();
	}
}

function enqueue(surface: Surface | null, settle: Update['settle']) {
	queue.revision = Math.max(
		performance.timeOrigin + performance.now(),
		queue.revision + 0.01
	);
	queue.pending = { revision: queue.revision, surface, settle };
	void drain();
	return queue.revision;
}

export function useSidebarGlass(ref: RefObject<HTMLDivElement | null>) {
	useEffect(() => {
		const shell = ref.current;
		if (!shell || !framedShell || !isTauri()) return;
		const root = document.documentElement;
		let dead = false;
		let frame = 0;
		let wanted = 0;
		let suspended = false;
		let lastKey = '';
		let colour = '';
		let rgb = [1, 1, 1];
		const canvas = document.createElement('canvas');
		canvas.width = canvas.height = 1;
		const context = canvas.getContext('2d', { willReadFrequently: true });

		const measure = () => {
			frame = 0;
			if (dead || (suspended && !document.hidden)) return;
			let surface: Surface | null = null;
			if (!document.hidden) {
				const rect = shell.getBoundingClientRect();
				if (!context) return;
				const dark = root.classList.contains('dark');
				const background = getComputedStyle(root)
					.getPropertyValue('--husk-panel')
					.trim();
				if (background && background !== colour && context) {
					context.clearRect(0, 0, 1, 1);
					context.fillStyle = background;
					context.fillRect(0, 0, 1, 1);
					const data = Array.from(context.getImageData(0, 0, 1, 1).data);
					if (data[3] > 0) {
						rgb = data.slice(0, 3).map((v) => v / 255);
						colour = background;
					}
				} else if (!background) {
					rgb = dark ? [0.12, 0.12, 0.14] : [0.95, 0.95, 0.97];
					colour = '';
				}
				surface = {
					x: rect.x,
					y: rect.y,
					width: rect.width,
					height: rect.height,
					viewportWidth: innerWidth,
					viewportHeight: innerHeight,
					background: rgb,
					dark,
				};
			}
			const key = JSON.stringify(surface);
			if (key === lastKey) return;
			lastKey = key;
			const sent = enqueue(surface, (active, failed) => {
				if (dead || wanted !== sent) return;
				root.toggleAttribute('data-sidebar-glass', active);
				if (failed) {
					// Transient IPC/attach errors should recover on the next resize or
					// theme tick instead of permanently suspending glass.
					lastKey = '';
					suspended = false;
				} else {
					suspended = !active && surface !== null;
				}
			});
			wanted = sent;
		};
		const schedule = () => {
			if (!dead && !frame) frame = requestAnimationFrame(measure);
		};
		const nativeChanged = () => {
			suspended = false;
			lastKey = '';
			schedule();
		};
		const resize = new ResizeObserver(schedule);
		resize.observe(shell);
		const theme = new MutationObserver(schedule);
		theme.observe(root, {
			attributes: true,
			attributeFilter: ['class', 'style'],
		});
		window.addEventListener('resize', schedule);
		window.addEventListener('husk-sidebar-glass-change', nativeChanged);
		window.visualViewport?.addEventListener('resize', schedule);
		document.addEventListener('visibilitychange', nativeChanged);
		schedule();
		return () => {
			dead = true;
			cancelAnimationFrame(frame);
			resize.disconnect();
			theme.disconnect();
			window.removeEventListener('resize', schedule);
			window.removeEventListener('husk-sidebar-glass-change', nativeChanged);
			window.visualViewport?.removeEventListener('resize', schedule);
			document.removeEventListener('visibilitychange', nativeChanged);
			root.removeAttribute('data-sidebar-glass');
			enqueue(null, () => {});
		};
	}, [ref]);
}
