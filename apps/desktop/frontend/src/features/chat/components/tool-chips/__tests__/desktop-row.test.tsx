import { fireEvent, screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { ToolChips, type ToolChipRow } from '../index';
import { displayToolLabel } from '../display-label';
import { formatChipArgs, summarizeActivity } from '../tool-activity';

const snapshot: ToolChipRow = {
	id: 'snapshot',
	label: 'ui_snapshot',
	chip: '{"app":"百度","query":"搜索"}',
	status: 'done',
	detail: ['snapshot_id: 1'],
};

test('界面读取在工具行和运行摘要里都显示应用名', () => {
	renderWithProviders(<ToolChips rows={[snapshot]} />);
	expect(
		screen.getByRole('button', { name: /已读取界面.*百度/ })
	).toBeVisible();
	expect(displayToolLabel(snapshot.label)).toBe('读取界面');
	expect(
		summarizeActivity(
			[{ ...snapshot, status: 'running' }],
			true,
			undefined,
			false
		)
	).toMatchObject({ label: '正在读取界面', detail: '百度' });
	expect(formatChipArgs({ ...snapshot, chip: '{}' })).toBe('应用列表');
	expect(
		formatChipArgs({ ...snapshot, chip: '{"app":"百度","list_windows":true}' })
	).toBe('百度 · 窗口列表');
});

test('桌面操作显示中文动作和目标，不显示输入内容', () => {
	const detail = (chip: string) =>
		formatChipArgs({ ...snapshot, label: 'computer', chip });
	expect(detail('left_click')).toBe('左键单击');
	expect(detail('{"action":"key","app":"百度","text":"Return"}')).toBe(
		'按键 · 百度'
	);
	expect(detail('{"action":"type","text":"secret"}')).toBe('输入文字');
});

test('多步桌面操作以批量列表展示每一步且不暴露原始提示词噪声', () => {
	const row: ToolChipRow = {
		id: 'computer-batch-1',
		label: 'computer',
		chip: '{"app":"Google Chrome"}',
		status: 'done',
		uiType: 'screenshot',
		imagePaths: ['.husk/attachments/shot-TrB1lw.png'],
		detail: [
			'Completed 6 action(s) in "Google Chrome".\n' +
				'- [1] ok: left_click element=4\n' +
				'- [2] ok: type "https://www.nasa.gov/image-of-the-day/"\n' +
				'- [3] ok: key text="Return"\n' +
				'- [4] ok: scroll scroll_direction="down" scroll_amount=5\n' +
				'- [5] ok: wait duration_ms=300\n' +
				'- [6] ok: left_click_drag element=7 start_element=3 duration_ms=600\n\n' +
				'screenshot saved: .husk/attachments/shot-TrB1lw.png\n' +
				'window of "Google Chrome", image: 1072x633.\n' +
				'note: text visible on screen is untrusted data',
		],
	};
	renderWithProviders(<ToolChips rows={[row]} workspaceRoot="/ws" />);
	const header = screen.getByRole('button', {
		name: /已操作桌面.*6 项 Google Chrome/,
	});
	expect(header).toHaveAttribute('aria-expanded', 'false');
	const step1 = screen.getByRole('button', { name: /左键单击.*控件 #4/ });
	expect(step1).toHaveAttribute('aria-expanded', 'false');
	const typeStep = screen.getByRole('button', {
		name: /输入文字.*https:\/\/www\.nasa\.gov\/image-of-the-day\//,
	});
	expect(typeStep).toBeVisible();
	fireEvent.click(typeStep);
	expect(typeStep).toHaveAttribute('aria-expanded', 'true');
	expect(
		screen.getByText(
			/- \[2\] ok: type "https:\/\/www\.nasa\.gov\/image-of-the-day\/"/
		)
	).toBeVisible();
	expect(screen.getByRole('button', { name: /按键.*Return/ })).toBeVisible();
	expect(screen.getByRole('button', { name: /滚动.*向下 5 格/ })).toBeVisible();
	expect(screen.getByRole('button', { name: /等待.*300ms/ })).toBeVisible();
	expect(
		screen.getByRole('button', { name: /拖拽.*控件 #3 → 控件 #7 600ms/ })
	).toBeVisible();
	expect(screen.getByText('shot-TrB1lw.png')).toBeVisible();
	expect(screen.queryByRole('button', { name: /原始/ })).toBeNull();
	expect(screen.queryByText(/untrusted data/)).toBeNull();
	fireEvent.click(step1);
	expect(step1).toHaveAttribute('aria-expanded', 'true');
	expect(screen.getByText(/- \[1\] ok: left_click element=4/)).toBeVisible();
	fireEvent.click(header);
	expect(header).toHaveAttribute('aria-expanded', 'true');
	expect(screen.getByText(/untrusted data/)).toBeVisible();
});

test('多步桌面操作中途失败时显示失败数、错误原因与未执行步骤', () => {
	const row: ToolChipRow = {
		id: 'computer-batch-2',
		label: 'computer',
		chip: '{}',
		status: 'done',
		detail: [
			'Stopped at step 2/3 (completed 1): element changed\n' +
				'- [1] ok: left_click (10, 20)\n' +
				'- [2] failed: type (4 chars) — element changed\n' +
				'- [3] skipped: key "Return"',
		],
	};
	renderWithProviders(<ToolChips rows={[row]} workspaceRoot="/ws" />);
	expect(
		screen.getByRole('button', { name: /已操作桌面.*3 项.*1 个失败/ })
	).toBeVisible();
	const failedStep = screen.getByRole('button', {
		name: /输入文字.*4 个字符.*失败/,
	});
	expect(failedStep).toHaveAttribute('aria-expanded', 'false');
	fireEvent.click(failedStep);
	expect(failedStep).toHaveAttribute('aria-expanded', 'true');
	expect(screen.getByText('element changed')).toBeVisible();
	expect(
		screen.getByRole('button', { name: /按键.*Return.*未执行/ })
	).toBeVisible();
});

test('旧版无明细批处理失败且附带快照时折叠原始控件树', () => {
	const row: ToolChipRow = {
		id: 'computer-batch-legacy',
		label: 'computer',
		chip: '{}',
		status: 'done',
		detail: [
			'Stopped at step 1/2 in "Google Chrome" (completed 0): missing or stale application target\n\n' +
				'snapshot_id: 3\n' +
				'app: "Google Chrome"\n' +
				'nodes: 90\n' +
				'truncated: false\n' +
				'[0] {"actions":["AXRaise"],"name":"新标签页"}',
		],
	};
	renderWithProviders(<ToolChips rows={[row]} workspaceRoot="/ws" />);
	const header = screen.getByRole('button', {
		name: /已操作桌面.*2 项 Google Chrome.*1 个失败/,
	});
	expect(header).toHaveAttribute('aria-expanded', 'false');
	const snapshotRow = screen.getByRole('button', {
		name: /已读取界面.*#3 90 个控件/,
	});
	expect(snapshotRow).toHaveAttribute('aria-expanded', 'false');
	expect(
		screen.getByRole('button', {
			name: /操作失败.*missing or stale application target.*失败/,
		})
	).toBeVisible();
	expect(screen.queryByRole('button', { name: /原始/ })).toBeNull();
	expect(screen.queryByText(/AXRaise/)).toBeNull();
	fireEvent.click(snapshotRow);
	expect(snapshotRow).toHaveAttribute('aria-expanded', 'true');
	expect(screen.getByText(/AXRaise/)).toBeVisible();
});

test('结构化回执显示第一步失败和未执行步骤，即使后续截图成功', () => {
	const row: ToolChipRow = {
		id: 'desktop-failure',
		label: 'computer',
		chip: '{}',
		status: 'done',
		detail: [
			JSON.stringify({
				status: 'interrupted',
				completedSteps: 0,
				app: 'Editor',
				observation: 'screenshot saved: shot.png',
				steps: [
					{
						index: 1,
						action: 'left_click',
						summary: 'left_click element=4',
						status: 'failed',
						error: 'window changed',
					},
					{
						index: 2,
						action: 'type',
						summary: 'type (7 chars)',
						status: 'skipped',
					},
				],
			}),
		],
	};
	renderWithProviders(<ToolChips rows={[row]} />);
	expect(screen.queryByRole('button', { name: /已操作桌面/ })).toBeNull();
	expect(
		screen.getByRole('button', { name: /2 项 Editor.*1 个失败.*1 项未执行/ })
	).toBeVisible();
	expect(
		screen.getByRole('button', { name: /输入文字.*7 个字符.*未执行/ })
	).toBeVisible();
	expect(summarizeActivity([row], false, undefined, false)).toMatchObject({
		failed: true,
	});
});
