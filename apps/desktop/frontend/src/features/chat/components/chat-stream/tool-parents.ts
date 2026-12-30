import type { ToolChipRow } from '../tool-chips';

interface Position {
	row: ToolChipRow;
	index: number;
	depth: number;
	parent?: Position;
	scope: Scope;
}

/** Same order as searching the tree newest sibling first, parent before
 * descendants. A late result in an older branch must not steal a label. */
function first(a: Position | undefined, b: Position): Position {
	if (!a || a === b) return b;
	// Only a duplicate key needs a comparison. Walk up to the two siblings
	// where their paths diverge, or to a shared ancestor if one contains the other.
	let x = a;
	let y = b;
	while (x.depth > y.depth) x = x.parent!;
	while (y.depth > x.depth) y = y.parent!;
	if (x === y) return x;
	while (x.parent !== y.parent) {
		x = x.parent!;
		y = y.parent!;
	}
	return x.index > y.index ? a : b;
}

/** Index a turn or child card by call ID and, for older rows, by label. */
class Scope {
	private parents = new Map<string, Position>();

	constructor(readonly outer?: Scope) {}

	add(entry: Position) {
		const { row } = entry;
		const remember = (key: string) =>
			this.parents.set(key, first(this.parents.get(key), entry));
		if (row.callId) remember(row.callId);
		remember(row.label);
	}

	find(parent: string) {
		return this.parents.get(parent);
	}
}

/** Local to one fold. Only freshly built rows are extended, so a previous
 * turn or a cached step can never acquire new children. */
export class TurnToolParents {
	private turn = new Scope();
	private agents = new Map<number, Position>();

	find(parent: string, childId?: number) {
		const card =
			parent !== 'delegate' && childId != null
				? this.agents.get(childId)
				: undefined;
		if (card) return card.scope.find(parent) ?? card;
		return this.turn.find(parent);
	}

	add(row: ToolChipRow, index: number, parent?: Position) {
		const scope = parent?.scope ?? this.turn;
		const entry = {
			row,
			index,
			depth: parent ? parent.depth + 1 : 0,
			parent,
			scope,
		};
		if (parent) (parent.row.children ??= []).push(row);
		// Legacy items without a child id can still name a nested call.
		for (let s: Scope | undefined = scope; s; s = s.outer) s.add(entry);
		if (row.kind === 'agent' && row.childId != null) {
			entry.scope = new Scope(scope);
			this.agents.set(row.childId, entry);
		}
	}
}
