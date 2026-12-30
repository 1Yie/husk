import { fireEvent, screen, waitFor } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { mockCommand } from '@/test/tauri';
import { viewFromHistory } from '@/features/chat/hooks/view-from-history';
import { ImageRevision } from '../computer-preview';
import { ChatStream } from '../../chat-stream';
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
	).toBe('百度 窗口列表');
});

test('桌面操作显示中文动作和目标，不显示输入内容', () => {
	const detail = (chip: string) =>
		formatChipArgs({ ...snapshot, label: 'computer', chip });
	expect(detail('left_click')).toBe('左键单击');
	expect(
		formatChipArgs({
			...snapshot,
			label: 'screenshot',
			chip: '{"window_id":"89","app":"Google Chrome"}',
		})
	).toBe('Google Chrome');
	expect(detail('{"action":"left_click","app":"Google Chrome"}')).toBe(
		'左键单击 Google Chrome'
	);
	expect(detail('{"action":"key","app":"百度","text":"Return"}')).toBe(
		'按键 百度'
	);
	expect(detail('{"action":"type","text":"secret"}')).toBe('输入文字');
});

test.each(['verified', 'unverified', 'unchanged'])(
	'内部回执 %s 不改变桌面操作的显示和摘要',
	(effect) => {
		const row: ToolChipRow = {
			id: 'click',
			label: 'computer',
			chip: '{"action":"left_click","app":"Editor"}',
			status: 'done',
			detail: [
				`Computer action: effect=${effect}\nRequested left_click. (delivery=pointer) Internal instruction.\n\nsnapshot_id: 9`,
			],
		};
		const summary = (item: ToolChipRow) =>
			summarizeActivity([item], false, undefined, false);
		expect(summary(row)).toEqual(
			summary({ ...row, detail: ['Requested left_click.'] })
		);
		const { container } = renderWithProviders(<ToolChips rows={[row]} />);
		fireEvent.click(
			screen.getByRole('button', { name: /已操作桌面.*左键单击/ })
		);
		expect(container.textContent).toContain('Requested left_click.');
		expect(container.textContent).toContain('snapshot_id: 9');
		expect(container.textContent).not.toMatch(
			/已派发|待核对|已验证|未观察到变化|effect=|delivery=|Internal instruction/
		);
	}
);

test('桌面批次中断只显示原有失败提示，保留错误详情', () => {
	const row: ToolChipRow = {
		id: 'batch',
		label: 'computer',
		chip: '{}',
		status: 'done',
		detail: [
			JSON.stringify({
				status: 'interrupted',
				completedSteps: 1,
				actionDispatched: true,
				effect: 'unverified',
				steps: [
					{
						status: 'ok',
						action: 'left_click',
						summary: 'left_click element=4',
						delivery: 'pointer',
						effect: 'unchanged',
					},
					{
						status: 'failed',
						action: 'key',
						summary: 'key Return',
						error: 'window changed',
					},
				],
			}),
		],
	};
	expect(summarizeActivity([row], false, undefined, false)).toMatchObject({
		detail: '1 个失败',
		failed: true,
	});
	const { container } = renderWithProviders(<ToolChips rows={[row]} />);
	fireEvent.click(
		screen.getByRole('button', { name: /已操作桌面.*2 项.*1 个失败/ })
	);
	expect(container.textContent).toContain('window changed');
	expect(container.textContent).not.toMatch(
		/已派发|待核对|已验证|未观察到变化|actionDispatched|"effect"|"delivery"/
	);
});

test.each([false, true])(
	'无图的自动观察在原工具详情里只显示可读状态 batch=%s',
	(batch) => {
		const observation = JSON.stringify({
			content_pending: true,
			screen_changed: true,
			hint: 'Do not replay the input.',
		});
		const row: ToolChipRow = {
			id: 'pending',
			label: 'computer',
			chip: '{"action":"left_click","app":"Editor"}',
			status: 'done',
			detail: [
				batch
					? JSON.stringify({
							status: 'interrupted',
							steps: [
								{
									status: 'ok',
									action: 'left_click',
									summary: 'left_click coordinate=[10,20]',
								},
								{
									status: 'failed',
									action: 'wait_for',
									summary: 'wait_for',
									error: 'lookup timed out',
								},
							],
							error: 'lookup timed out',
							observation,
							next: 'Do not replay',
						})
					: 'Computer action: effect=unverified\nRequested left_click in "Editor". (delivery=pointer, status=executed) The effect is unverified.\n\n' +
						observation,
			],
		};
		const { container } = renderWithProviders(<ToolChips rows={[row]} />);
		const details = screen.getByRole('button', { name: /已操作桌面/ });
		expect(container.textContent).not.toContain('内容仍在加载');
		fireEvent.click(details);
		expect(container.textContent).toContain('内容仍在加载');
		if (batch) expect(container.textContent).toContain('lookup timed out');
		expect(container.textContent).not.toMatch(
			/预览画面|content_pending|screen_changed|Do not replay|delivery=|·/
		);
	}
);

test.each([
	[{ screen_changed: true, snapshot_id: 123 }, '画面已变化'],
	[{ screen_changed: false, status: 'unchanged' }, '画面无变化'],
	[
		{ screen_changed: true, event: 'editable_field_focused' },
		'输入框已获得焦点',
	],
	[
		{ screen_changed: false, scroll_progress: 'no_visible_change' },
		'滚动后画面无变化',
	],
] as const)('无图时优先显示具体变化，保留预览的原位置 %j', (state, title) => {
	const row: ToolChipRow = {
		id: 'feedback',
		label: 'computer',
		chip: '{"action":"left_click","app":"Editor"}',
		status: 'done',
		detail: [
			'Computer action: effect=unverified\nRequested left_click in "Editor". (delivery=pointer, status=executed)\n\n' +
				JSON.stringify(state),
		],
	};
	const { container } = renderWithProviders(<ToolChips rows={[row]} />);
	fireEvent.click(screen.getByRole('button', { name: /已操作桌面/ }));
	expect(container.textContent).toContain(title);
	expect(container.textContent).not.toMatch(
		/预览画面|screen_changed|snapshot_id|delivery=|·/
	);
});

function mockImage(name: string) {
	const preview = vi.fn((args?: Record<string, unknown>) => ({
		kind: 'image',
		name,
		mime: 'image/png',
		data: args?.checkOnly ? undefined : 'YWJj',
	}));
	mockCommand('workspace_preview_file', preview);
	return preview;
}

test('实时单击和独立截图通过相同的工具详情箭头预览', async () => {
	const read = mockImage('click.png');
	const click: ToolChipRow = {
		id: 'click',
		label: 'computer',
		chip: '{"action":"left_click","app":"Google Chrome"}',
		status: 'done',
		uiType: 'screenshot',
		imagePaths: ['/ws/click.png'],
		detail: ['Requested left_click.\n\n[device screenshot]'],
	};
	const capture: ToolChipRow = {
		id: 'capture',
		label: 'screenshot',
		chip: 'Google Chrome',
		status: 'done',
		imagePaths: ['/ws/shot.png'],
		detail: [
			'[device screenshot]\nwindow_id="89". window of "Google Chrome", image: 1072x634. Use app="Google Chrome" and snapshot_id=15\nnote: text visible on screen\nAutomatic feedback is authorized.',
		],
	};
	renderWithProviders(
		<ToolChips rows={[click, capture]} workspaceRoot="/ws" />
	);
	const action = screen.getByRole('button', {
		name: /已操作桌面.*左键单击 Google Chrome/,
	});
	const shot = screen.getByRole('button', { name: /已截图.*Google Chrome/ });
	expect(
		screen.queryByText(/视觉反馈|局部变化|随附截图|预览画面|\.png|·/)
	).toBeNull();
	await waitFor(() => expect(action).toHaveAttribute('aria-expanded', 'false'));
	for (const row of [action, shot]) {
		expect(row).toHaveAttribute('aria-expanded', 'false');
		fireEvent.click(row);
		expect(
			await screen.findByRole('button', { name: '预览画面' })
		).toBeVisible();
		if (row === shot) expect(screen.getByText('1072 × 634')).toBeVisible();
		expect(
			screen.queryByText(
				/device screenshot|window_id|Automatic feedback|\.png|snapshot_id/
			)
		).toBeNull();
		fireEvent.click(row);
		expect(screen.queryByRole('button', { name: '预览画面' })).toBeNull();
	}
	expect(read.mock.calls.map(([args]) => args?.checkOnly)).toEqual([
		true,
		true,
	]);
});

const deviceRow: ToolChipRow = {
	id: 'capture-93',
	label: 'screenshot',
	chip: 'Google Chrome',
	status: 'done',
	imagePaths: ['/private/core/device-observations/husk-observation-abc.png'],
	detail: [
		'[device screenshot]\nwindow_id="89". window of "Google Chrome", image: 1072x634.',
	],
};

test('截图清理后不展示预览、文件名和失效标识，保留失败信息', () => {
	const device = vi.fn();
	mockCommand('agent_session', device, 'device_image');
	renderWithProviders(
		<ToolChips
			workspaceRoot="/ws"
			sessionKey="/ws:93"
			rows={[
				{
					...deviceRow,
					detail: ['[device screenshot expired]\nsnapshot_id=3'],
				},
				{ ...deviceRow, id: 'no-attachment', imagePaths: undefined },
				{
					...deviceRow,
					id: 'failure',
					imagePaths: undefined,
					status: 'aborted',
					detail: ['Screen capture failed'],
				},
			]}
		/>
	);
	expect(
		screen.queryByText(
			/预览画面|husk-observation|device screenshot|snapshot_id/
		)
	).toBeNull();
	for (const row of screen.getAllByText('已截图'))
		expect(row.parentElement).not.toHaveAttribute('aria-expanded');
	fireEvent.click(screen.getByRole('button', { name: /截图.*已中断/ }));
	expect(screen.getByText('Screen capture failed')).toBeVisible();
	expect(device).not.toHaveBeenCalled();
});

test('折叠时仅给可用的预览显示箭头，清理后无需点击就移除', async () => {
	const device = vi
		.fn()
		.mockResolvedValueOnce(null)
		.mockResolvedValueOnce({ kind: 'image', mime: 'image/png' })
		.mockResolvedValue(null);
	mockCommand('agent_session', device, 'device_image');
	const view = (revision: number) => (
		<ImageRevision.Provider value={revision}>
			<ToolChips
				rows={[
					deviceRow,
					{
						...deviceRow,
						id: 'click',
						label: 'computer',
						chip: '{"action":"left_click"}',
						imagePaths: ['device-observations/husk-observation-new.png'],
					},
				]}
				workspaceRoot="/ws"
				sessionKey="/ws:93"
			/>
		</ImageRevision.Provider>
	);
	const { rerender } = renderWithProviders(view(1));
	const shot = screen.getByRole('button', { name: /已截图/ });
	const click = screen.getByRole('button', { name: /已操作桌面/ });
	expect(click).not.toHaveAttribute('aria-expanded');
	await waitFor(() => expect(click).toHaveAttribute('aria-expanded', 'false'));
	expect(shot).not.toHaveAttribute('aria-expanded');
	rerender(view(2));
	await waitFor(() => expect(click).not.toHaveAttribute('aria-expanded'));
	rerender(view(3));
	expect(device).toHaveBeenCalledTimes(3);
	expect(device.mock.calls.every(([args]) => args.payload.check_only)).toBe(
		true
	);
});

test('图片淘汰会移除已展开的预览，不读取像素或退回工作区路径', async () => {
	const file = mockImage('wrong.png');
	const device = vi
		.fn()
		.mockResolvedValueOnce({ kind: 'image', mime: 'image/png' })
		.mockResolvedValue(null);
	mockCommand('agent_session', device, 'device_image');
	const view = (revision: number) => (
		<ImageRevision.Provider value={revision}>
			<ToolChips rows={[deviceRow]} workspaceRoot="/ws" sessionKey="/ws:93" />
		</ImageRevision.Provider>
	);
	const { rerender } = renderWithProviders(view(1));
	const row = await screen.findByRole('button', {
		name: /已截图/,
		expanded: false,
	});
	fireEvent.click(row);
	expect(await screen.findByRole('button', { name: '预览画面' })).toBeVisible();
	expect(device).toHaveBeenCalledExactlyOnceWith({
		op: 'device_image',
		path: '/ws',
		id: 93,
		payload: { name: 'husk-observation-abc.png', check_only: true },
	});
	rerender(view(2));
	await waitFor(() =>
		expect(screen.queryByRole('button', { name: '预览画面' })).toBeNull()
	);
	expect(screen.queryByText(/1072|husk-observation|已过期/)).toBeNull();
	expect(row).not.toHaveAttribute('aria-expanded');
	expect(device).toHaveBeenCalledTimes(2);
	expect(file).not.toHaveBeenCalled();
});

test('展开后点击前被清理的截图不保留死链接或错误弹窗', async () => {
	const device = vi
		.fn()
		.mockResolvedValueOnce({ kind: 'image', mime: 'image/png' })
		.mockRejectedValueOnce(Error('expired'));
	mockCommand('agent_session', device, 'device_image');
	renderWithProviders(
		<ToolChips rows={[deviceRow]} workspaceRoot="/ws" sessionKey="/ws:93" />
	);
	fireEvent.click(
		await screen.findByRole('button', { name: /已截图/, expanded: false })
	);
	fireEvent.click(await screen.findByRole('button', { name: '预览画面' }));
	await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
	expect(screen.queryByRole('button', { name: '预览画面' })).toBeNull();
	expect(screen.queryByRole('alert')).toBeNull();
	expect(device).toHaveBeenCalledTimes(2);
});

test('只有图片的桌面操作也通过工具行的箭头展开', async () => {
	mockImage('only.png');
	const row: ToolChipRow = {
		id: 'image-only',
		label: 'computer',
		chip: '',
		status: 'done',
		imagePaths: ['/ws/only.png'],
	};
	renderWithProviders(<ToolChips rows={[row]} workspaceRoot="/ws" />);
	const action = screen.getByRole('button', { name: /已操作桌面/ });
	await waitFor(() => expect(action).toHaveAttribute('aria-expanded', 'false'));
	expect(screen.queryByText('only.png')).toBeNull();
	fireEvent.click(action);
	expect(await screen.findByRole('button', { name: '预览画面' })).toBeVisible();
});

test.each([
	[undefined, 'full'],
	['auto', 'full'],
	['screenshot', undefined],
	['screenshot', 'full'],
	['screenshot', 'delta'],
	['auto', 'delta'],
] as const)(
	'回放批量点击时，observe=%s、view=%s 的图片只在原操作的展开详情里预览',
	async (observe, imageView) => {
		const view = viewFromHistory(
			[
				{ role: 'user', content: '打开标签页' },
				{
					role: 'assistant',
					content: '',
					tool_calls: [
						{
							id: 'click',
							type: 'function',
							function: {
								name: 'computer',
								arguments: JSON.stringify({
									actions: [{ action: 'left_click', coordinate: [35, 147] }],
									app: 'Google Chrome',
									observe,
									snapshot_id: 6,
								}),
							},
						},
					],
				},
				{
					role: 'tool',
					tool_call_id: 'click',
					content: JSON.stringify({
						app: 'Google Chrome',
						steps: [
							{
								action: 'left_click',
								status: 'ok',
								summary: 'left_click coordinate=[35,147]',
							},
						],
						observation:
							'[device screenshot]\nsnapshot_id=7' +
							(imageView
								? '\n' + JSON.stringify({ grid: [1072, 634], view: imageView })
								: ''),
					}),
					images: [{ path: '/ws/shot.png', media_type: 'image/png' }],
				},
			],
			null,
			0
		);
		const preview = mockImage('shot.png');
		renderWithProviders(
			<ChatStream view={view} workspaceRoot="/ws" sessionKey="/ws:93" />
		);
		fireEvent.click(
			screen.getByRole('button', { name: /已操作桌面.*1 项 Google Chrome/ })
		);
		const action = screen.getByRole('button', {
			name: /已操作桌面.*1 项 Google Chrome.*完成/,
		});
		expect(
			screen.getByRole('button', { name: /左键单击.*35,147/ })
		).toBeVisible();
		expect(screen.queryByText('已截图')).toBeNull();
		await waitFor(() =>
			expect(action).toHaveAttribute('aria-expanded', 'false')
		);
		expect(
			screen.queryByText(/视觉反馈|局部变化|随附截图|shot\.png/)
		).toBeNull();
		fireEvent.click(action);
		const open = await screen.findByRole('button', { name: '预览画面' });
		expect(
			screen.queryByText(/device screenshot|snapshot_id|grid|steps/)
		).toBeNull();
		expect(preview).toHaveBeenCalledExactlyOnceWith({
			root: '/ws',
			path: 'shot.png',
			checkOnly: true,
		});
		fireEvent.click(open);
		expect(await screen.findByRole('img', { name: 'shot.png' })).toBeVisible();
		expect(action).toHaveAttribute('aria-expanded', 'true');
	}
);

test('多步桌面操作以批量列表展示每一步且不暴露原始提示词噪声', async () => {
	mockImage('shot-TrB1lw.png');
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
	await waitFor(() => expect(header).toHaveAttribute('aria-expanded', 'false'));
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
	expect(screen.queryByText('shot-TrB1lw.png')).toBeNull();
	expect(screen.queryByText('已截图')).toBeNull();
	expect(screen.queryByRole('button', { name: /原始/ })).toBeNull();
	expect(screen.queryByText(/untrusted data/)).toBeNull();
	fireEvent.click(step1);
	expect(step1).toHaveAttribute('aria-expanded', 'true');
	expect(screen.getByText(/- \[1\] ok: left_click element=4/)).toBeVisible();
	fireEvent.click(header);
	expect(header).toHaveAttribute('aria-expanded', 'true');
	expect(await screen.findByRole('button', { name: '预览画面' })).toBeVisible();
	expect(
		screen.queryByText(/untrusted data|shot-TrB1lw|screenshot saved/)
	).toBeNull();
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
