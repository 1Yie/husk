import { expect, test } from 'vitest';
import { summarizeCodeModeResult } from '@/features/chat/components/tool-chips/display-label';

test('a finished Code Mode report with no file changes is one line', () => {
	const text = JSON.stringify({
		execution_id: 'abc',
		invocation: 'completed',
		view: { applied: 0, publication: 'published' },
	});
	expect(summarizeCodeModeResult(text)).toBe('已完成，没有改动文件。');
});

test('a failed Code Mode report shows the host reason', () => {
	const text = JSON.stringify({
		invocation: 'failed',
		publication: 'none',
		reason: 'snapshot byte budget exceeded',
	});
	expect(summarizeCodeModeResult(text)).toBe(
		'失败：snapshot byte budget exceeded'
	);
});

test('a program result replaces the status line', () => {
	const text = JSON.stringify({
		execution_id: 'abc',
		summary: '分析当前工作区',
		invocation: 'completed',
		result: 'husk\n  crates',
		view: { applied: 1 },
	});
	expect(summarizeCodeModeResult(text)).toBe('husk\n  crates');
});

test('a report keeps the model summary apart from the result', () => {
	const text = JSON.stringify({
		execution_id: 'abc',
		summary: '分析当前工作区',
		expected_effect: '返回目录树',
		invocation: 'completed',
		view: { applied: 0, publication: 'published' },
	});
	expect(summarizeCodeModeResult(text)).toBe(
		'分析当前工作区，已完成，没有改动文件。'
	);
});

test('ordinary tool output stays untouched', () => {
	expect(summarizeCodeModeResult('{"ok":true}')).toBeNull();
});
