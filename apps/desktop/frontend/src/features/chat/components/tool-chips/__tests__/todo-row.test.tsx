import { fireEvent, screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import { ToolChips, type ToolChipRow } from '../index';
import { renderWithProviders } from '@/test/render';

/** What the kernel's `todo` tool prints: the action word first, then the board. */
const BOARD = [
	'#2 in progress',
	'',
	'1/3 done',
	'[x] #1 读取灰度',
	'[~] #2 修复引用颜色',
	'  [ ] #2-1 调整选择器',
].join('\n');

const todoRow = (chip: unknown, detail = BOARD): ToolChipRow => ({
	id: 'todo-1',
	label: 'todo',
	chip: JSON.stringify(chip),
	status: 'done',
	detail: [detail],
	uiType: 'todo',
});

test('a todo row names the task it acted on, not the action word', () => {
	renderWithProviders(
		<ToolChips rows={[todoRow({ action: 'start', id: '2' })]} />
	);
	const row = screen.getByRole('button', { name: /已开始任务/ });
	// The text only exists in the printed list — the row has to resolve `#2`
	// through it rather than echo `start: #2`.
	expect(row).toHaveAccessibleName(/修复引用颜色/);
	expect(row).not.toHaveAccessibleName(/start/);
});

test('the expanded board is plain rows: no card header, subtasks still nested', () => {
	renderWithProviders(
		<ToolChips rows={[todoRow({ action: 'add', text: '调整选择器' })]} />
	);
	// `TodoView`'s card chrome (its header counter) is gone; the rows are not.
	expect(screen.queryByText(/1\/3 \(33%\)/)).toBeNull();
	// Once on the row (what was added) and once on the board itself.
	expect(screen.getAllByText('调整选择器')).toHaveLength(2);
	// The nested item keeps its own label and sits one step in.
	expect(screen.getByText('#2-1')).toBeInTheDocument();
});

test('a shell transcript that mentions --- is not rendered as an empty diff', () => {
	const transcript = [
		'── exit 0 `grep -n "--- " notes.md`',
		'--- not a patch delimiter',
		'5: something',
	].join('\n');
	renderWithProviders(
		<ToolChips
			rows={[
				{
					id: 'bash-1',
					label: 'bash',
					chip: '{"command":"grep -n \\"--- \\" notes.md"}',
					status: 'done',
					detail: [transcript],
				},
			]}
		/>
	);
	expect(screen.queryByText('+0')).toBeNull();
	expect(screen.queryByText('-0')).toBeNull();
	fireEvent.click(screen.getByRole('button', { name: /已运行/ }));
	expect(screen.getByText(/not a patch delimiter/)).toBeInTheDocument();
});

test('a real unified diff still gets its card with line totals', () => {
	const diff = [
		'--- a/x.ts',
		'+++ b/x.ts',
		'@@ -1 +1 @@',
		'-const a = 1;',
		'+const a = 2;',
	].join('\n');
	renderWithProviders(
		<ToolChips
			rows={[
				{
					id: 'patch-1',
					label: 'fuzzy_patch',
					chip: '{"path":"x.ts"}',
					status: 'done',
					detail: [diff],
					uiType: 'diff',
				},
			]}
		/>
	);
	const row = screen.getByRole('button', { name: /已局部修改/ });
	expect(row).toHaveAccessibleName(/x\.ts/);
	fireEvent.click(row);
	expect(screen.getByText('+1')).toBeInTheDocument();
	expect(screen.getByText('-1')).toBeInTheDocument();
});
