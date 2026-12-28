export interface DragListeners {
	move: (event: PointerEvent) => void;
	up: (event: PointerEvent) => void;
}

// An overlay can cover the workspace without unmounting or blurring its handles.
const active = new Map<HTMLElement, (revert: boolean) => void>();

export function cancelDragsWithin(root: HTMLElement) {
	for (const [handle, interrupt] of active) {
		if (root.contains(handle)) interrupt(true);
	}
}

/** Capture only the initiating pointer. End an interrupted drag before React
 *  or xterm sees the next hover or Escape, even if the WebView missed pointerup. */
export function captureDragPointer(
	handle: HTMLElement,
	pointer: number,
	interrupt: (revert: boolean) => void,
	listeners?: DragListeners
): (() => void) | undefined {
	if (active.has(handle)) return;
	try {
		handle.setPointerCapture(pointer);
	} catch {
		// A pointer may have expired before the WebView handled its press.
		return;
	}
	active.set(handle, interrupt);
	const events = new AbortController();
	const options = { capture: true, signal: events.signal };
	const cancel = () => interrupt(false);
	const lost = (event: PointerEvent) => {
		if (event.pointerId === pointer) cancel();
	};
	window.addEventListener(
		'pointermove',
		(event) => {
			if (event.pointerId !== pointer) return;
			if (!(event.buttons & 1)) return cancel();
			listeners?.move(event);
		},
		options
	);
	if (listeners) {
		window.addEventListener(
			'pointerup',
			(event) => {
				if (event.pointerId === pointer) listeners.up(event);
			},
			options
		);
	}
	window.addEventListener(
		'keydown',
		(event) => {
			if (event.key !== 'Escape') return;
			event.preventDefault();
			event.stopPropagation();
			interrupt(true);
		},
		options
	);
	window.addEventListener('blur', cancel, { signal: events.signal });
	window.addEventListener('pagehide', cancel, { signal: events.signal });
	window.addEventListener('pointercancel', lost, options);
	handle.addEventListener(
		'lostpointercapture',
		(event) => {
			if (event.target === handle) lost(event);
		},
		options
	);
	document.addEventListener(
		'visibilitychange',
		() => {
			if (document.hidden) cancel();
		},
		{ signal: events.signal }
	);
	return () => {
		if (events.signal.aborted) return;
		events.abort();
		active.delete(handle);
		if (handle.hasPointerCapture(pointer))
			handle.releasePointerCapture(pointer);
	};
}
