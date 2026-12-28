import { fireEvent, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import type { RawHistoryPage } from '@/lib/agent-ipc/sessions';

const mockState: {
	loading: boolean;
	error: string;
	page: RawHistoryPage | null;
} = {
	loading: false,
	error: '',
	page: null,
};
const readRawHistoryJson = vi.fn();

vi.mock('../use-raw-history', () => ({
	useRawHistory: () => ({
		...mockState,
		older: vi.fn(),
		newer: vi.fn(),
		latest: vi.fn(),
		retry: vi.fn(),
	}),
	readRawHistoryJson: (...args: unknown[]) => readRawHistoryJson(...args),
	RAW_PAGE_SIZE: 40,
}));

import { RawHistoryDialog } from '../index';

function samplePage(): RawHistoryPage {
	return {
		history_start: 0,
		history_end: 5,
		history_total: 5,
		history_revision: 'rev-1',
		history_anchor_len: 5,
		history_anchor: 'anchor-1',
		turn_total: 2,
		turn_offset: 0,
		history: [
			{ role: 'system', content: 'workspace rules', ts: 1000 },
			{ role: 'user', content: 'run tests', ts: 2000 },
			{
				role: 'assistant',
				content: '',
				reasoning: 'checking failing spec',
				ts: 2500,
				duration_ms: 800,
				tool_calls: [
					{
						id: 'call_1',
						type: 'function',
						function: { name: 'bash', arguments: '{"cmd":"cargo test"}' },
					},
				],
			},
			{
				role: 'tool',
				tool_call_id: 'call_1',
				is_error: true,
				content: 'exit code 101',
				ts: 3300,
				duration_ms: 1500,
			},
			{ role: 'user', content: 'fix it', ts: 5000 },
		],
	};
}

describe('RawHistoryDialog', () => {
	beforeEach(() => {
		mockState.loading = false;
		mockState.error = '';
		mockState.page = samplePage();
		readRawHistoryJson.mockReset();
	});

	test('labels initial context and 1-based turns accurately, avoids nested buttons, and surfaces tool failures', () => {
		renderWithProviders(
			<RawHistoryDialog
				open
				onOpenChange={() => {}}
				sessionId={1}
				workspaceRoot="/repo"
			/>
		);

		expect(screen.getByText('初始上下文')).toBeVisible();
		expect(screen.getByText('第 1 轮')).toBeVisible();
		expect(screen.getByText('第 2 轮')).toBeVisible();
		expect(screen.queryByText('第 3 轮')).toBeNull();

		// Linked tool name, error badge, and reasoning marker are visible without expanding JSON.
		expect(screen.getByText('失败')).toBeVisible();
		expect(screen.getAllByText('bash').length).toBeGreaterThanOrEqual(2);
		expect(screen.getByText('思考')).toBeVisible();

		// No invalid nested <button> inside <button>.
		const buttons = document.querySelectorAll('button');
		for (const btn of buttons) {
			expect(btn.querySelector('button')).toBeNull();
		}

		// Icon pagination controls carry accessible names.
		expect(screen.getByRole('button', { name: '更早一页' })).toBeDisabled();
		expect(screen.getByRole('button', { name: '更新一页' })).toBeDisabled();
		expect(screen.getByRole('button', { name: '刷新到最新' })).toBeEnabled();
	});

	test('formats empty history badge as 0 / 0 instead of 1–0 / 0', () => {
		mockState.page = {
			history: [],
			history_start: 0,
			history_end: 0,
			history_total: 0,
			history_revision: 'empty',
			history_anchor_len: 0,
			history_anchor: '',
			turn_total: 0,
			turn_offset: 0,
		};
		renderWithProviders(
			<RawHistoryDialog
				open
				onOpenChange={() => {}}
				sessionId={1}
				workspaceRoot="/repo"
			/>
		);
		expect(screen.getByText('0 / 0')).toBeVisible();
		expect(screen.queryByText(/1–0/)).toBeNull();
		expect(screen.getByText('暂无记录')).toBeVisible();
	});

	test('searches reasoning/tool names, clears on Escape without closing, and shows empty filter feedback', () => {
		const onOpenChange = vi.fn();
		renderWithProviders(
			<RawHistoryDialog
				open
				onOpenChange={onOpenChange}
				sessionId={1}
				workspaceRoot="/repo"
			/>
		);

		const search = screen.getByLabelText('搜索当前页');
		fireEvent.change(search, { target: { value: 'failing spec' } });
		expect(screen.getByText('当前页命中 1 / 5 条')).toBeVisible();

		// Unmatched search shows explicit empty state instead of blank viewport.
		fireEvent.change(search, { target: { value: 'no-such-match' } });
		expect(
			screen.getByText('未找到包含「no-such-match」的记录')
		).toBeVisible();

		// Escape clears non-empty query without dismissing the dialog.
		fireEvent.keyDown(search, { key: 'Escape' });
		expect(search).toHaveValue('');
		expect(onOpenChange).not.toHaveBeenCalled();
	});

	test('clamps timeline blocks inside 100% and clicking a block expands its row', async () => {
		renderWithProviders(
			<RawHistoryDialog
				open
				onOpenChange={() => {}}
				sessionId={1}
				workspaceRoot="/repo"
			/>
		);

		const timeTab = screen.getByRole('tab', { name: '时长' });
		fireEvent.mouseDown(timeTab);
		fireEvent.click(timeTab);

		const targetBlock = await screen.findByRole('button', {
			name: '定位到第 3 条 工具',
		});
		const left = parseFloat(targetBlock.style.left);
		const width = parseFloat(targetBlock.style.width);
		expect(left).toBeGreaterThanOrEqual(0);
		expect(left + width).toBeLessThanOrEqual(100.01);

		fireEvent.click(targetBlock);
		const row = document.querySelector('[data-trace-row="3"]');
		expect(row?.querySelector('button[aria-expanded="true"]')).toBeTruthy();
	});

	test('aborts an in-flight copyAll request when the dialog closes', async () => {
		let capturedSignal: AbortSignal | undefined;
		readRawHistoryJson.mockImplementation(
			(_id: number, _root: string, signal: AbortSignal) => {
				capturedSignal = signal;
				return new Promise(() => {});
			}
		);
		const onOpenChange = vi.fn();
		renderWithProviders(
			<RawHistoryDialog
				open
				onOpenChange={onOpenChange}
				sessionId={1}
				workspaceRoot="/repo"
			/>
		);

		fireEvent.click(screen.getByRole('button', { name: /复制全部 JSON/ }));
		await waitFor(() => expect(capturedSignal).toBeDefined());
		expect(capturedSignal?.aborted).toBe(false);

		fireEvent.click(screen.getByRole('button', { name: 'Close' }));
		expect(capturedSignal?.aborted).toBe(true);
		expect(onOpenChange).toHaveBeenCalledWith(false);
	});
});
