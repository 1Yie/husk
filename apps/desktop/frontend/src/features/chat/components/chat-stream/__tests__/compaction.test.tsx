import { fireEvent, screen, within } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { viewFromHistory } from '@/features/chat/hooks/view-from-history';
import { ChatStream } from '../index';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { mockCommand } from '@/test/tauri';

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
		'摘要覆盖 32 条消息'
	);
	expect(screen.queryByText('private summary')).toBeNull();
	fireEvent.click(rows[1]);
	expect(screen.getByText(/手动压缩 · 节省 75%/)).toHaveTextContent(
		'（30,000 token）'
	);
	expect(screen.getByText('摘要覆盖 2 条消息')).toBeVisible();
	fireEvent.click(rows[2]);
	expect(screen.getAllByText(/窗口剩余/)).toHaveLength(1);
	expect(screen.queryByText(/NaN|Infinity/)).toBeNull();
	fireEvent.click(rows[0]);
	expect(rows[0]).toHaveAttribute('aria-expanded', 'false');
	expect(rows[1]).toHaveAttribute('aria-expanded', 'true');
});

test.each([
	['重试', 'Retry'],
	['撤销', 'UndoLastTurn'],
])(
	'%s remains available during editor ownership without writing to its actor',
	(label, cmd) => {
		const view = emptyView();
		view.items = [
			{ kind: 'user', text: '检查文件', ts: 1 },
			{
				kind: 'tool',
				name: 'write_file',
				args: '{}',
				uiType: 'diff',
				content: 'done',
			},
			{ kind: 'assistant', text: '已完成', streaming: false, ts: 3 },
		];
		const blocked = vi.fn();
		const send = vi.fn();
		mockCommand('agent_cmd', send);
		const confirm = () => {
			fireEvent.click(screen.getByRole('button', { name: label }));
			fireEvent.click(
				within(screen.getByRole('dialog')).getByRole('button', { name: label })
			);
		};
		const { rerender } = renderWithProviders(
			<ChatStream
				view={{ ...view, editorActive: true }}
				sessionKey="/project:8"
				onSendBlocked={blocked}
			/>
		);
		confirm();
		expect(send).not.toHaveBeenCalled();
		expect(blocked).toHaveBeenCalledOnce();
		rerender(<ChatStream view={view} sessionKey="/project:8" />);
		confirm();
		expect(send).toHaveBeenCalledOnce();
		expect(send).toHaveBeenCalledWith(
			expect.objectContaining({
				target: { root: '/project', id: 8 },
				cmd,
				requestId: expect.any(String),
				...(cmd === 'Retry' ? { retryText: '检查文件' } : {}),
			})
		);
	}
);
