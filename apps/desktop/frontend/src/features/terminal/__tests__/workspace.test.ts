import { expect, test } from 'vitest';
import {
	countPanes,
	withoutPane,
	hasSplitSpace,
	type Workspace,
} from '../lib/workspace';
import { MIN_PANE_HEIGHT, MIN_PANE_WIDTH } from '../lib/pane-layout';

test('closing a focused split selects its sibling, then the next tab', () => {
	const initial: Workspace = {
		active: 10,
		groups: [
			{
				key: 10,
				focused: 2,
				layout: {
					kind: 'split',
					key: 4,
					direction: 'columns',
					ratio: 0.5,
					first: { kind: 'leaf', pane: { key: 1 } },
					second: { kind: 'leaf', pane: { key: 2 } },
				},
			},
			{ key: 20, focused: 3, layout: { kind: 'leaf', pane: { key: 3 } } },
		],
		states: {
			1: { status: 'running' },
			2: { status: 'running' },
			3: { status: 'running' },
		},
	};
	const single = withoutPane(initial, 2);
	expect(single.groups[0].focused).toBe(1);
	expect(single.states[2]).toBeUndefined();
	expect(single.active).toBe(10);
	const next = withoutPane(single, 1);
	expect(next.active).toBe(20);
	expect(Object.keys(next.states)).toEqual(['3']);
	expect(withoutPane(next, 3)).toEqual({ groups: [], states: {}, active: 0 });
	expect(countPanes(initial.groups)).toBe(3);
});

test('split limits are based on the selected pane, not the full workspace', () => {
	const rect = { width: 0.5, height: 0.5 };
	const bounds = { width: 4 * MIN_PANE_WIDTH, height: 4 * MIN_PANE_HEIGHT };
	expect(hasSplitSpace(rect, bounds, 'columns')).toBe(true);
	expect(
		hasSplitSpace(rect, { ...bounds, width: bounds.width - 1 }, 'columns')
	).toBe(false);
	expect(hasSplitSpace(rect, bounds, 'rows')).toBe(true);
	expect(
		hasSplitSpace(rect, { ...bounds, height: bounds.height - 1 }, 'rows')
	).toBe(false);
});
