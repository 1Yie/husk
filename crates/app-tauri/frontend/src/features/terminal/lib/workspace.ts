import type { SessionState } from './terminal-session';
import {
	MIN_PANE_HEIGHT,
	MIN_PANE_WIDTH,
	listPanes,
	removePane,
	type PaneLayout,
	type SplitDirection,
} from './pane-layout';

export const MAX_TERMINALS = 8;
type Group = {
	key: number;
	layout: PaneLayout;
	focused: number;
	name?: string;
};
export type Workspace = {
	groups: Group[];
	active: number;
	states: Record<number, SessionState>;
};
export function countPanes(groups: Group[]) {
	return groups.reduce((sum, group) => sum + listPanes(group.layout).length, 0);
}
export function hasSplitSpace(
	rect: { width: number; height: number } | undefined,
	bounds: { width: number; height: number },
	direction: SplitDirection
) {
	return (
		!!rect &&
		rect.width * bounds.width >=
			MIN_PANE_WIDTH * (direction === 'columns' ? 2 : 1) &&
		rect.height * bounds.height >=
			MIN_PANE_HEIGHT * (direction === 'rows' ? 2 : 1)
	);
}
export function withoutGroup(state: Workspace, key: number): Workspace {
	const index = state.groups.findIndex((group) => group.key === key);
	if (index < 0) return state;
	const states = { ...state.states };
	for (const pane of listPanes(state.groups[index].layout))
		delete states[pane.key];
	const groups = state.groups.filter((group) => group.key !== key);
	return {
		groups,
		states,
		active:
			state.active === key
				? (groups[Math.min(index, groups.length - 1)]?.key ?? 0)
				: state.active,
	};
}
export function withoutPane(state: Workspace, key: number): Workspace {
	const group = state.groups.find((group) =>
		listPanes(group.layout).some((pane) => pane.key === key)
	);
	if (!group) return state;
	const layout = removePane(group.layout, key);
	if (!layout) return withoutGroup(state, group.key);
	const focused =
		group.focused === key ? listPanes(layout)[0].key : group.focused;
	const states = { ...state.states };
	delete states[key];
	return {
		...state,
		states,
		groups: state.groups.map((item) =>
			item === group ? { ...group, layout, focused } : item
		),
	};
}
