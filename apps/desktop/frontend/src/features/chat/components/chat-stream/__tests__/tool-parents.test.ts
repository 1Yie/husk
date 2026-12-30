import { expect, test } from 'vitest';
import type { ToolChipRow } from '../../tool-chips';
import { TurnToolParents } from '../tool-parents';

function row(label: string, id: string, childId?: number): ToolChipRow {
	return {
		id,
		label,
		callId: id,
		status: 'done',
		chip: '',
		...(childId == null ? {} : { kind: 'agent', childId }),
	};
}

test('a child id confines reused call ids to that card and its descendants', () => {
	const tree = new TurnToolParents();
	tree.add(row('delegate', 'delegate-1'), 0);
	const a = row('worker', 'a', 1);
	const b = row('worker', 'b', 2);
	tree.add(a, 1, tree.find('delegate'));
	tree.add(b, 2, tree.find('delegate'));
	const batchA = row('batch_execute', 'shared');
	const batchB = row('batch_execute', 'shared');
	tree.add(batchA, 3, tree.find('worker', 1));
	tree.add(batchB, 4, tree.find('worker', 2));
	const call = row('read', 'a-only');
	tree.add(call, 5, tree.find('shared', 1));
	expect(batchA.children).toEqual([call]);
	expect(batchB.children).toBeUndefined();
	expect(tree.find('a-only', 2)?.row).toBe(b);
	expect(tree.find('a-only')?.row).toBe(call);
	// A reused id starts with a fresh scope, even in the same fold.
	const replacement = row('worker', 'replacement', 1);
	tree.add(replacement, 6, tree.find('delegate'));
	expect(tree.find('shared', 1)?.row).toBe(replacement);
});

test('label fallback visits newer siblings first and parents before children', () => {
	const tree = new TurnToolParents();
	const newer = row('batch_execute', 'new');
	const late = row('batch_execute', 'late');
	tree.add(row('batch_execute', 'old'), 0);
	tree.add(newer, 1);
	tree.add(row('batch_execute', 'nested'), 2, tree.find('new'));
	tree.add(late, 3, tree.find('old'));
	expect(tree.find('batch_execute')?.row).toBe(newer);
	expect(tree.find('late')?.row).toBe(late);
	expect(new TurnToolParents().find('batch_execute')).toBeUndefined();
});

test('script children attach to the parent call id even after a second script starts', () => {
	const tree = new TurnToolParents();
	const program = row('codemode', 'program');
	const other = row('codemode', 'other');
	tree.add(program, 0);
	tree.add(other, 1);
	const count = 1000;
	for (let i = 0; i < count; i++) {
		tree.add(row('read', `read-${i}`), i + 2, tree.find('program'));
	}
	expect(program.children).toHaveLength(count);
	expect(program.children?.at(-1)?.callId).toBe('read-999');
	expect(other.children).toBeUndefined();
});
