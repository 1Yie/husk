import { screen } from '@testing-library/react';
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
