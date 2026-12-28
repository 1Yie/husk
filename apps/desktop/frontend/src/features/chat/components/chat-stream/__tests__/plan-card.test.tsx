import { render } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { PlanCard, planToMarkdown } from '../plan-card';

vi.mock('../markdown-stream', () => ({
	MemoStreamdown: ({ text }: { text: string }) => <span>{text}</span>,
}));

test('replayed plans omit retired fields from both the card and the approval prompt', () => {
	const saved = {
		summary: '修复导出',
		steps: [{ title: '更新格式', files: ['export.ts'], nodes: ['old-node'] }],
		architecture: 'obsolete instruction',
		verification: ['运行测试'],
	};
	const { container } = render(<PlanCard plan={saved} />);
	for (const text of [container.textContent, planToMarkdown(saved)]) {
		expect(text).toContain('export.ts');
		expect(text).toContain('运行测试');
		expect(text).not.toContain('old-node');
		expect(text).not.toContain('obsolete instruction');
	}
});
