import { fireEvent, screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { mockCommand } from '@/test/tauri';
import { ToolChips, type ToolChipRow } from '../index';

test('browser_act 批量步骤以子项列表展示并折叠快照和截图', async () => {
	mockCommand('workspace_preview_file', () => ({
		kind: 'image',
		mime: 'image/png',
	}));
	const row: ToolChipRow = {
		id: 'browser-batch-1',
		label: 'browser_act',
		chip: '{}',
		status: 'done',
		uiType: 'screenshot',
		imagePaths: ['.husk/attachments/browser-1.png'],
		detail: [
			JSON.stringify({
				completedSteps: 4,
				steps: [
					{
						index: 1,
						status: 'ok',
						action: 'fill',
						summary: 'fill @r1 "rust"',
					},
					{
						index: 2,
						status: 'ok',
						action: 'drag',
						summary: 'drag @r2 → @r3 600ms',
					},
					{
						index: 3,
						status: 'ok',
						action: 'scroll',
						summary: 'scroll deltaX=120 deltaY=-300',
					},
					{
						index: 4,
						status: 'ok',
						action: 'hover',
						summary: 'hover @r4 250ms',
					},
				],
				result: { title: 'Demo', elements: [] },
				screenshot: { viewport: 'v1', path: '.husk/attachments/browser-1.png' },
				tab: 't1',
			}),
		],
	};
	renderWithProviders(<ToolChips rows={[row]} workspaceRoot="/ws" />);
	const header = screen.getByRole('button', { name: /已操作网页.*4 项/ });
	expect(header).toHaveAttribute('aria-expanded', 'false');
	const fillStep = screen.getByRole('button', { name: /填写.*@r1 rust/ });
	expect(fillStep).toHaveAttribute('aria-expanded', 'false');
	expect(
		screen.getByRole('button', { name: /拖拽.*@r2 → @r3 600ms/ })
	).toBeVisible();
	expect(
		screen.getByRole('button', { name: /滚动.*向上 300px 向右 120px/ })
	).toBeVisible();
	expect(screen.getByRole('button', { name: /悬停.*@r4 250ms/ })).toBeVisible();
	expect(screen.getByRole('button', { name: /已读取页面/ })).toBeVisible();
	expect(screen.queryByText('browser-1.png')).toBeNull();
	fireEvent.click(
		await screen.findByRole('button', { name: /已截取网页/, expanded: false })
	);
	expect(await screen.findByRole('button', { name: '预览画面' })).toBeVisible();
	expect(screen.queryByText(/browser-1.png|viewport/)).toBeNull();
	fireEvent.click(fillStep);
	expect(fillStep).toHaveAttribute('aria-expanded', 'true');
	expect(screen.getByText(/- \[1\] ok: fill @r1 "rust"/)).toBeVisible();
});

test('browser_act 中途中断时显示失败数与跳过步骤', () => {
	const row: ToolChipRow = {
		id: 'browser-batch-2',
		label: 'browser_act',
		chip: '{}',
		status: 'done',
		detail: [
			JSON.stringify({
				status: 'interrupted',
				reason: 'page_changed',
				completedSteps: 1,
				discardedSteps: 2,
				steps: [
					{ index: 1, status: 'ok', action: 'click', summary: 'click @r1' },
					{
						index: 2,
						status: 'failed',
						action: 'fill',
						summary: 'fill @r2 "abc"',
						error: 'page_changed',
					},
					{
						index: 3,
						status: 'skipped',
						action: 'submit',
						summary: 'submit @r3',
					},
				],
				snapshot: { title: 'After' },
			}),
		],
	};
	renderWithProviders(<ToolChips rows={[row]} workspaceRoot="/ws" />);
	expect(
		screen.getByRole('button', { name: /已操作网页.*3 项.*1 个失败/ })
	).toBeVisible();
	expect(
		screen.getByRole('button', { name: /填写.*@r2 abc.*失败/ })
	).toBeVisible();
	expect(
		screen.getByRole('button', { name: /提交表单.*@r3.*未执行/ })
	).toBeVisible();
});

test('导航中断保留已派发、跳过和截图失败的提示', () => {
	const row: ToolChipRow = {
		id: 'navigation',
		label: 'browser_act',
		chip: '{}',
		status: 'done',
		detail: [
			JSON.stringify({
				status: 'interrupted',
				actionDispatched: true,
				completedSteps: 1,
				screenshotError: 'Page changed',
				steps: [
					{ index: 1, action: 'click', summary: 'click @r1', status: 'ok' },
					{
						index: 2,
						action: 'submit',
						summary: 'submit @r2',
						status: 'skipped',
					},
					{
						index: 2,
						action: 'submit',
						summary: 'submit @r2',
						status: 'skipped',
					},
				],
			}),
		],
	};
	renderWithProviders(<ToolChips rows={[row]} />);
	expect(
		screen.getByRole('button', {
			name: /2 项.*已派发，需核对.*1 项未执行.*观察失败/,
		})
	).toBeVisible();
	expect(screen.getAllByRole('button', { name: /提交表单/ })).toHaveLength(1);
});

test('标签被遮挡且尚未派发步骤时，操作不会显示为已完成', () => {
	const row: ToolChipRow = {
		id: 'covered',
		label: 'browser_act',
		chip: '{}',
		status: 'done',
		detail: [
			JSON.stringify({
				status: 'interrupted',
				reason: 'page_covered',
				completedSteps: 0,
				snapshot: { title: 'New tab' },
			}),
		],
	};
	renderWithProviders(<ToolChips rows={[row]} />);
	expect(screen.queryByRole('button', { name: /已操作网页/ })).toBeNull();
	expect(screen.getByRole('button', { name: /已中断/ })).toBeVisible();
});
