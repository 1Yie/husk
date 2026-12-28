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

/** Index a turn or one child card. Code Mode uses the incoming call id
 * to identify an operation, while other tools can also use a label. */
class Scope {
	private parents = new Map<string, Position>();
	private operations = new Map<string | undefined, Position>();

	constructor(readonly outer?: Scope) {}

	add(entry: Position) {
		const { row } = entry;
		const remember = (key: string) =>
			this.parents.set(key, first(this.parents.get(key), entry));
		if (row.callId) remember(row.callId);
		if (row.label !== 'code_mode') remember(row.label);
		else {
			for (const op of row.codeMode?.operations ?? []) {
				const key = op.tool_call_id;
				this.operations.set(key, first(this.operations.get(key), entry));
			}
		}
	}

	find(parent: string, callId?: string) {
		const row = this.parents.get(parent);
		const operation = this.operations.get(callId);
		return operation ? first(row, operation) : row;
	}
}

/** Local to one fold. Only freshly built rows are extended, so a previous
 * turn or a cached step can never acquire new children. */
export class TurnToolParents {
	private turn = new Scope();
	private agents = new Map<number, Position>();

	find(parent: string, callId?: string, childId?: number) {
		const card =
			parent !== 'delegate' && childId != null
				? this.agents.get(childId)
				: undefined;
		if (card) return card.scope.find(parent, callId) ?? card;
		return this.turn.find(parent, callId);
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
