import { fireEvent, screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { viewFromHistory } from '@/features/chat/hooks/view-from-history';
import { ChatStream } from '../index';

test('compaction details stay with each marker and never borrow a later window', () => {
	const view = viewFromHistory([
		{ role: 'user', content: '整理记录' },
		...[
			{
				before_tokens: 100000,
				after_tokens: 40000,
				removed_messages: 32,
				context_window: 128000,
				manual: false,
				note: 'private summary',
			},
			{
				before_tokens: 40000,
				after_tokens: 10000,
				removed_messages: 2,
				manual: true,
			},
			{ before_tokens: 0, after_tokens: 0, context_window: 0 },
			{ manual: true },
		].map((data) => ({
			role: 'system' as const,
			notice: 'compacted' as const,
			content: JSON.stringify(data),
		})),
	]);
	view.usage.contextWindow = 256000;
	renderWithProviders(<ChatStream view={view} sessionKey="/project:8" />);
	const rows = screen.getAllByRole('button', { name: '上下文已压缩' });
	expect(rows).toHaveLength(3);
	for (const row of rows) expect(row).toHaveAttribute('aria-expanded', 'false');
	fireEvent.click(rows[0]);
	expect(screen.getByText(/自动压缩 · 节省 60%/)).toHaveTextContent(
		'（60,000 token）'
	);
	expect(screen.getByText(/估算占用 100,000/)).toHaveTextContent(
		'100,000 → 40,000 token'
	);
	expect(screen.getByText(/窗口剩余约 88,000 token/)).toHaveTextContent(
		'移除 32 条消息'
	);
	expect(screen.queryByText('private summary')).toBeNull();
	fireEvent.click(rows[1]);
	expect(screen.getByText(/手动压缩 · 节省 75%/)).toHaveTextContent(
		'（30,000 token）'
	);
	expect(screen.getByText('移除 2 条消息')).toBeVisible();
	fireEvent.click(rows[2]);
	expect(screen.getAllByText(/窗口剩余/)).toHaveLength(1);
	expect(screen.queryByText(/NaN|Infinity/)).toBeNull();
	fireEvent.click(rows[0]);
	expect(rows[0]).toHaveAttribute('aria-expanded', 'false');
	expect(rows[1]).toHaveAttribute('aria-expanded', 'true');
});
