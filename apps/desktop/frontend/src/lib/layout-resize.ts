import { captureDragPointer, type DragListeners } from './pointer-drag';

// Splitter previews change viewport geometry continuously. Expensive scroll
// following and virtualization bookkeeping can settle once after release.
// This is deliberately not React state: pointer moves must not render a store.
let active = 0;
type ResizeSource = 'commit' | 'window';
const ended = new Set<(source: ResizeSource) => void>();

export function isLayoutResizing(): boolean {
	return active > 0;
}

export function beginLayoutResize(source: ResizeSource = 'commit'): () => void {
	active++;
	if (active === 1 && typeof document !== 'undefined')
		document.documentElement.setAttribute('data-layout-resizing', '');
	let released = false;
	return () => {
		if (released) return;
		released = true;
		active--;
		if (active === 0) {
			if (typeof document !== 'undefined')
				document.documentElement.removeAttribute('data-layout-resizing');
			for (const listener of [...ended]) listener(source);
		}
	};
}

export function onLayoutResizeEnd(
	listener: (source: ResizeSource) => void
): () => void {
	ended.add(listener);
	return () => {
		ended.delete(listener);
	};
}

export function captureResizePointer(
	handle: HTMLElement,
	pointer: number,
	interrupt: (revert: boolean) => void,
	listeners?: DragListeners
): (() => void) | undefined {
	const releasePointer = captureDragPointer(
		handle,
		pointer,
		interrupt,
		listeners
	);
	if (!releasePointer) return;
	const releaseLayout = beginLayoutResize();
	return () => {
		releasePointer();
		releaseLayout();
	};
}
