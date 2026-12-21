import { Component, type ReactNode, type RefObject } from 'react';

interface Props {
	root: RefObject<HTMLDivElement | null>;
	start?: number | null;
	hidden: number;
	settle?: (delta: number) => void;
	children: ReactNode;
}

// A partial turn can be rebuilt under a different prompt. Remember the
// first visible answer even if a tool row crosses the top edge.
function visibleText(steps: HTMLCollection, from: number, bottom: number) {
	for (let i = from; i < steps.length; i++) {
		const y = steps[i].getBoundingClientRect().top;
		if (y >= bottom) break;
		const hi = steps[i].getAttribute('data-history-text');
		if (hi != null) return { hi, y };
	}
}

// Read the OLD DOM immediately before React mutates it, even when a page
// arrives in a deferred transition after the reader has moved.
function snapshot(root: HTMLElement, prepending: boolean) {
	const { top: edge, bottom } = root.getBoundingClientRect();
	const turns = root.firstElementChild?.children;
	let node: Element | undefined;
	let text: ReturnType<typeof visibleText>;
	if (turns) {
		for (const turn of Array.from(turns)) {
			if (
				!turn.id.startsWith('chat-turn-') ||
				turn.getBoundingClientRect().bottom <= edge
			)
				continue;
			node = turn;
			const steps = turn.querySelector('[id$="-assistant"]')?.children;
			if (steps?.length) {
				let lo = 0,
					hi = steps.length;
				while (lo < hi) {
					const mid = (lo + hi) >>> 1;
					if (steps[mid].getBoundingClientRect().bottom <= edge) lo = mid + 1;
					else hi = mid;
				}
				if (steps[0].getBoundingClientRect().top <= edge)
					node = steps[lo] ?? turn;
				if (prepending) text = visibleText(steps, lo, bottom);
			}
			break;
		}
	}
	return {
		node,
		text,
		y: node?.getBoundingClientRect().top,
		height: root.scrollHeight,
		top: root.scrollTop,
	};
}

export class HistoryAnchor extends Component<Props> {
	getSnapshotBeforeUpdate(prev: Props) {
		const { root, start, hidden } = this.props;
		const prepending = (start ?? 0) < (prev.start ?? 0);
		if (!root.current || (hidden >= prev.hidden && !prepending)) return null;
		return snapshot(root.current, prepending);
	}

	componentDidUpdate(
		_prev: Props,
		_state: unknown,
		old: ReturnType<typeof snapshot> | null
	) {
		const root = this.props.root.current;
		if (!root || !old) return;
		let delta: number;
		if (old.node?.isConnected && old.y != null) {
			delta = old.node.getBoundingClientRect().top - old.y;
		} else {
			// The global history index survives a merge, even on the placeholder.
			const replacement =
				old.text && root.querySelector(`[data-history-text="${old.text.hi}"]`);
			delta =
				replacement && old.text
					? replacement.getBoundingClientRect().top - old.text.y
					: old.top + root.scrollHeight - old.height - root.scrollTop;
		}
		if (this.props.settle) this.props.settle(delta);
		else root.scrollTop += delta;
	}

	render() {
		return this.props.children;
	}
}
