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
	tree.add(batchA, 3, tree.find('worker', 'shared', 1));
	tree.add(batchB, 4, tree.find('worker', 'shared', 2));
	const call = row('read', 'a-only');
	tree.add(call, 5, tree.find('shared', 'a-only', 1));
	expect(batchA.children).toEqual([call]);
	expect(batchB.children).toBeUndefined();
	expect(tree.find('a-only', 'result', 2)?.row).toBe(b);
	expect(tree.find('a-only')?.row).toBe(call);
	// A reused id starts with a fresh scope, even in the same fold.
	const replacement = row('worker', 'replacement', 1);
	tree.add(replacement, 6, tree.find('delegate'));
	expect(tree.find('shared', 'next', 1)?.row).toBe(replacement);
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

test('Code Mode operation ids are indexed once, including for a long batch', () => {
	const tree = new TurnToolParents();
	const program = row('code_mode', 'program');
	let reads = 0;
	const count = 1000;
	program.codeMode = {
		executionId: 'exec',
		summary: '',
		expectedEffect: '',
		stage: 'execution.completed',
		stages: [],
		elapsedMs: 1,
		operations: Array.from({ length: count }, (_, id) => ({
			id,
			name: 'read',
			operation: 'call',
			state: 'completed',
			get tool_call_id() {
				reads++;
				return `read-${id}`;
			},
		})),
	};
	tree.add(program, 0);
	for (let i = 0; i < count; i++) {
		const id = `read-${i}`;
		tree.add(row('read', id), i + 1, tree.find('code_mode', id));
	}
	expect(program.children).toHaveLength(count);
	expect(program.children?.at(-1)?.callId).toBe('read-999');
	expect(tree.find('code_mode', 'unrelated')).toBeUndefined();
	expect(reads).toBe(count);
});
