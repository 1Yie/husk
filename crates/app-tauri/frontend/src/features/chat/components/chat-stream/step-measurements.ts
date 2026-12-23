import { createScrollCompensation } from './scroll-compensation';

/** A single owner for virtual-step geometry. Native scroll anchoring must be
 * disabled on the scroll root: it would otherwise apply the same delta twice.
 *
 * ResizeObserver delivers a batch after layout and before paint. Read the
 * whole batch first, reconstruct its old positions, then compensate once.
 * Per-step layout effects used to interleave layout reads and scroll writes,
 * and positions of later steps already included earlier steps' size changes.
 */
export interface StepSizeChange {
	/** Client top AFTER all changes in this batch, before our scroll correction. */
	top: number;
	previous: number;
	height: number;
	/** Displacement within a step that straddled the viewport edge. */
	inside?: (oldOffset: number) => number;
}

export function scrollAnchorDelta(
	top: number,
	previous: number,
	height: number,
	viewTop: number
): number {
	const delta = height - previous;
	return top + previous <= viewTop + 0.5 ? delta : 0;
}

/** Sizes may change above AND inside the viewport in the same delivery.
 * Classify each step by its OLD bottom, not by positions already shifted by
 * preceding changes. Equal tops must already be in DOM order (zero-height
 * steps can coincide); other input order is arbitrary. */
export function stepBatchScrollDelta(
	changes: readonly StepSizeChange[],
	viewTop: number
): number {
	let precedingDelta = 0;
	let correction = 0;
	for (const change of [...changes].sort((a, b) => a.top - b.top)) {
		const top = change.top - precedingDelta;
		const offset = viewTop - top;
		if (offset > 0 && offset + 0.5 < change.previous) {
			correction += change.inside?.(offset) ?? 0;
		} else {
			correction += scrollAnchorDelta(
				top,
				change.previous,
				change.height,
				viewTop
			);
		}
		precedingDelta += change.height - change.previous;
	}
	return correction;
}

/** Keep fractions. offsetHeight rounds a 123.5px row into a 124px placeholder. */
export function stepBoxHeight(el: Element): number {
	const exact = el.getBoundingClientRect().height;
	return exact > 0 ? exact : ((el as HTMLElement).offsetHeight ?? 0);
}

function observedHeight(entry: ResizeObserverEntry): number {
	const size = entry.borderBoxSize?.[0];
	return size ? size.blockSize : stepBoxHeight(entry.target);
}

interface BlockPosition {
	node: Element;
	top: number;
	bottom: number;
}

// Only snapshot block boundaries on layout changes. Never walk syntax tokens,
// table cells or the contents of nested scroll boxes on a scroll event.
function readBlocks(step: Element, stepTop: number): BlockPosition[] {
	const blocks: BlockPosition[] = [];
	function collect(parent: Element) {
		for (const node of parent.children) {
			if (parent.tagName === 'LI' && !node.matches('ul, ol, p, blockquote'))
				continue;
			const { top, bottom } = node.getBoundingClientRect();
			if (bottom <= top) continue;
			blocks.push({ node, top: top - stepTop, bottom: bottom - stepTop });
			if (node.matches('ul, ol, blockquote, li')) collect(node);
		}
	}
	for (const group of step.querySelectorAll(
		'.husk-chat-code.husk-answer, .husk-thinking, .husk-tool, [data-history-rows]'
	)) {
		// A tool row owns its descendants, which may scroll independently.
		if (!group.parentElement?.closest('[data-history-rows]')) collect(group);
	}
	return blocks;
}

// Use the OLD reading position to choose a surviving block. Its displacement
// relative to the step excludes all preceding step deltas. Changes below it
// (including an appended streaming tail) must not move the viewport.
function blockShift(
	blocks: BlockPosition[],
	offset: number,
	step: Element,
	top: number
) {
	let anchor: BlockPosition | undefined;
	for (const block of blocks) {
		if (block.bottom <= offset) continue;
		// A replaced block at the reading edge (e.g. a loading skeleton)
		// must not pull the following paragraph up to take its place.
		if (!step.contains(block.node)) {
			if (block.top <= offset) break;
			continue;
		}
		if (block.top > offset) {
			anchor ??= block;
			break;
		}
		anchor = block;
	}
	return anchor
		? anchor.node.getBoundingClientRect().top - top - anchor.top
		: 0;
}

interface TrackedStep {
	height: number;
	onHeight: (height: number) => void;
	blocks?: BlockPosition[];
}

export function createStepMeasurements(
	root: HTMLElement,
	shouldAnchor: () => boolean,
	scroll = createScrollCompensation(root)
) {
	const tracked = new Map<Element, TrackedStep>();
	const observer = new ResizeObserver((entries) => {
		const changed: (StepSizeChange & {
			target: Element;
			tracked: TrackedStep;
		})[] = [];
		const anchoring = shouldAnchor();
		for (const entry of entries) {
			const record = tracked.get(entry.target);
			if (!record) continue;
			const height = observedHeight(entry);
			if (height === record.height || !Number.isFinite(height)) continue;
			const target = entry.target;
			// Skip block-level snapshots whenever anchoring is off (bottom-follow,
			// smooth navigation). resumeAnchoring() populates them lazily once the
			// reader leaves the bottom.
			const trackBlocks = anchoring;
			const top = trackBlocks ? target.getBoundingClientRect().top : 0;
			const previousBlocks = record.blocks ?? [];
			record.blocks = trackBlocks ? readBlocks(target, top) : undefined;
			changed.push({
				target: entry.target,
				tracked: record,
				previous: record.height,
				height,
				top,
				inside: (offset) => blockShift(previousBlocks, offset, target, top),
			});
		}

		// No scroll writes until every size and position has been read. Mount
		// swaps and later text/image/font growth use this exact same path.
		if (anchoring && changed.length) {
			changed.sort(
				(a, b) =>
					a.top - b.top ||
					(a.target.compareDocumentPosition(b.target) &
					Node.DOCUMENT_POSITION_FOLLOWING
						? -1
						: 1)
			);
			const correction = stepBatchScrollDelta(
				changed,
				root.getBoundingClientRect().top
			);
			scroll.adjust(correction);
		}
		for (const change of changed) {
			change.tracked.height = change.height;
			change.tracked.onHeight(change.height);
		}
	});
	return {
		observe(
			el: HTMLElement,
			previousHeight: number,
			onHeight: (height: number) => void
		) {
			tracked.set(el, {
				height: previousHeight,
				onHeight,
				blocks: shouldAnchor()
					? readBlocks(el, el.getBoundingClientRect().top)
					: undefined,
			});
			observer.observe(el);
			return () => {
				tracked.delete(el);
				observer.unobserve(el);
			};
		},
		// A live reply can finish without another resize. Take its baseline
		// when the reader leaves bottom-follow, before the next layout shift.
		resumeAnchoring() {
			for (const [el, record] of tracked) {
				record.blocks ??= readBlocks(el, el.getBoundingClientRect().top);
			}
		},
		/** Restore the history anchor in the layout effect and consume the
		 * sizes it included, before the observer can apply
		 * those mount deltas again. Only currently mounted steps are scanned. */
		settle(delta = 0) {
			scroll.restore(delta);
			const anchoring = shouldAnchor();
			const sizes = [...tracked].map(([el, record]) => {
				const rect = el.getBoundingClientRect();
				const height =
					rect.height > 0
						? rect.height
						: ((el as HTMLElement).offsetHeight ?? 0);
				return {
					record,
					height,
					blocks: anchoring ? readBlocks(el, rect.top) : undefined,
				};
			});
			for (const { record, height, blocks } of sizes) {
				record.blocks = blocks;
				record.height = height;
				record.onHeight(height);
			}
		},
		disconnect() {
			observer.disconnect();
			tracked.clear();
			scroll.disconnect();
		},
	};
}
