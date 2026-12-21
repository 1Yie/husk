// Writing scrollTop during a wheel/trackpad gesture can interrupt the next
// native scroll. While the reader moves, cancel height changes above them
// in layout instead. A flex item's margin moves the column AND its bottom
// edge together, so the remaining distance to the bottom stays unchanged.
const IDLE_MS = 180;
// Return to normal coordinates before reaching the top or loading history.
// Check both coordinates: a shrinking row can otherwise expose empty space.
const TOP_GUARD = 1200;

export function createScrollCompensation(
	root: HTMLElement,
	onWrite?: (top: number) => void
) {
	const column = root.firstElementChild as HTMLElement | null;
	let pending = 0;
	let carry = 0;
	let timer = 0;

	function nearTop(delta: number) {
		return root.scrollTop + Math.min(0, delta) <= TOP_GUARD;
	}

	function commit(delta = 0) {
		if (!pending && !delta) return;
		// Read BEFORE clearing the margin: removing positive space can clamp
		// scrollTop at the bottom and lose part of the reader's movement.
		const target = root.scrollTop + pending + delta + carry;
		if (pending && column) column.style.marginTop = '';
		pending = 0;
		root.scrollTop = target;
		const actual = root.scrollTop;
		carry = Math.abs(target - actual) < 1 ? target - actual : 0;
		onWrite?.(actual);
	}

	function finish() {
		window.clearTimeout(timer);
		timer = 0;
		commit();
	}

	function gesture() {
		window.clearTimeout(timer);
		timer = window.setTimeout(finish, IDLE_MS);
	}

	return {
		gesture,
		progress() {
			if (!timer) return;
			if (pending && nearTop(pending)) commit();
			gesture();
		},
		adjust(delta: number) {
			if (!delta) return;
			const next = pending + delta;
			if (!timer || !column || nearTop(next)) {
				commit(delta);
				return;
			}
			pending = next;
			column.style.marginTop = pending ? `${-pending}px` : '';
		},
		// A prepend must expose the newly available scroll range immediately.
		restore(delta: number) {
			carry = 0;
			commit(delta);
		},
		finish,
		disconnect() {
			window.clearTimeout(timer);
			timer = 0;
			if (pending && column) column.style.marginTop = '';
			pending = carry = 0;
		},
	};
}
