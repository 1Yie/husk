import { fireEvent, screen, within } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { mockCommand } from '@/test/tauri';
import { ToolChips, toolActivityPreview, type ToolChipRow } from '../index';
import { applyEvents } from '@/features/chat/hooks/apply-event';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { viewFromHistory } from '@/features/chat/hooks/view-from-history';
import { ChatStream } from '@/features/chat/components/chat-stream';
import { renderWithProviders } from '@/test/render';
import type { UiEvent } from '@/types';

test.each(['computer', 'screenshot'])(
	'a late %s frame replaces only the matched desktop receipt and preview',
	(name) => {
		const tool = { name, call_id: 'click', parent: null, child_id: null };
		const prefix =
			name === 'computer'
				? 'Computer action: effect=unverified\nClick\n\n'
				: '';
		const status = prefix
			? prefix + '{"content_pending":true}'
			: '[device screenshot]\nwindow of "Reader", image: 640x400.';
		const delivered =
			prefix +
			'[device screenshot]\nwindow of "Reader", image: 720x400.\n{"window_frame":1,"view":"full"}';
		const call = [
			{ ToolCallStarted: { ...tool, args_preview: name } },
			{
				ToolCallFinished: {
					...tool,
					ok: true,
					content: status,
					ui_type: undefined,
				},
			},
		];
		const update = {
			Custom: {
				kind: 'tool.images',
				payload: {
					...tool,
					images: [{ path: '/device-observations/husk-observation-last.png' }],
					device_receipt: delivered,
				},
			},
		};
		const view = applyEvents(emptyView(), [
			{ UserPrompt: 'first' },
			...call,
			{ UserPrompt: 'second' },
			...call,
			update,
		]);
		const rows = view.items.filter((item) => item.kind === 'tool');
		expect(rows.map((row) => row.content)).toEqual([status, delivered]);
		expect(rows[0].imagePaths).toBeUndefined();
		expect(rows[1].imagePaths).toEqual([update.Custom.payload.images[0].path]);
		expect(view.imageRevision).toBe(1);
	}
);

test('tool images load on demand, stay on the latest call and leave details alone', async () => {
	const tool = {
		name: 'screenshot',
		call_id: 'same',
		parent: null,
		child_id: null,
	};
	const call = [
		{ ToolCallStarted: { ...tool, args_preview: 'screenshot' } },
		{
			ToolCallFinished: {
				...tool,
				ok: true,
				content: '[device screenshot]',
				ui_type: undefined,
			},
		},
	];
	const images = {
		Custom: {
			kind: 'tool.images',
			payload: {
				...tool,
				images: [
					{ path: '/project/.husk/shot.png', media_type: 'image/png' },
					{ path: '/other/restricted.png', media_type: 'image/png' },
					{
						path: '/private/core/device-observations/husk-observation-aBc123.png',
						media_type: 'image/png',
					},
					{
						path: '/private/core/device-observations/husk-observation-deleted.png',
						media_type: 'image/png',
					},
				],
			},
		},
	};
	const repeated = applyEvents(emptyView(), [
		{ UserPrompt: 'first' },
		...call,
		{ UserPrompt: 'second' },
		...call,
		images,
	]);
	expect(
		repeated.items
			.filter((item) => item.kind === 'tool')
			.map((item) => item.imagePaths)
	).toEqual([undefined, images.Custom.payload.images.map((i) => i.path)]);
	const view = applyEvents(emptyView(), [
		{ UserPrompt: 'second' },
		...call,
		images,
	]);
	const preview = vi.fn((_args?: Record<string, unknown>) => ({
		kind: 'image',
		name: 'shot.png',
		data: 'YWJj',
		mime: 'image/png',
	}));
	const device = vi.fn((args?: Record<string, unknown>) => {
		const { name } = args?.payload as { name: string };
		if (name.endsWith('deleted.png')) throw Error('expired');
		return { kind: 'image', name, data: 'YWJj', mime: 'image/png' };
	});
	mockCommand('agent_session', device, 'device_image');
	mockCommand('workspace_preview_file', preview);
	renderWithProviders(
		<ChatStream view={view} workspaceRoot="/project" sessionKey="/project:7" />
	);
	fireEvent.click(screen.getByRole('button', { name: '已截图' }));
	fireEvent.click(
		await screen.findByRole('button', { name: /已截图.*完成/, expanded: false })
	);
	const open = await screen.findByRole('button', { name: '预览画面' });
	expect(preview).toHaveBeenCalledExactlyOnceWith({
		root: '/project',
		path: '.husk/shot.png',
		checkOnly: true,
	});
	expect(device).toHaveBeenCalledTimes(2);
	expect(
		device.mock.calls.every(
			([args]) => (args?.payload as { check_only: boolean }).check_only
		)
	).toBe(true);
	fireEvent.click(open);
	expect(await screen.findByRole('img', { name: 'shot.png' })).toBeVisible();
	expect(preview.mock.calls[1][0]).toEqual({
		root: '/project',
		path: '.husk/shot.png',
	});
	// The external path and the expired device handle were filtered out.
	fireEvent.click(screen.getByRole('button', { name: '下一张' }));
	expect(await screen.findByRole('img', { name: '截图 2' })).toBeVisible();
	expect(device.mock.calls[2][0]).toMatchObject({
		path: '/project',
		id: 7,
		payload: { name: 'husk-observation-aBc123.png' },
	});
	expect(screen.queryByRole('button', { name: '下一张' })).toBeNull();
	expect(screen.queryByRole('alert')).toBeNull();
	expect(preview).toHaveBeenCalledTimes(2);
	fireEvent.click(screen.getByRole('button', { name: '关闭图片' }));
	expect(screen.queryByRole('dialog')).toBeNull();
	expect(open).toBeVisible();
});

test('scripts in one round show their own calls and output inline', () => {
	const events: UiEvent[] = [{ UserPrompt: '检查项目' }];
	for (const id of ['a', 'b'])
		events.push({
			ToolCallQueued: {
				name: 'codemode',
				call_id: id,
				parent: null,
				child_id: null,
				args_preview: 'return 1',
			},
		});
	for (const id of ['a', 'b']) {
		const outer = {
			name: 'codemode',
			call_id: id,
			parent: null,
			child_id: null,
		};
		const child = {
			name: 'smart_read',
			call_id: 'inner-' + id,
			parent: id,
			child_id: null,
		};
		events.push(
			{ ToolCallStarted: { ...outer, args_preview: 'return 1' } },
			{ ToolCallStarted: { ...child, args_preview: id + '.rs' } },
			{
				ToolCallFinished: {
					...child,
					ok: true,
					ui_type: undefined,
					content: 'file body',
				},
			},
			{
				ToolCallFinished: {
					...outer,
					ok: true,
					ui_type: undefined,
					content: 'Script completed\nWall time: 0.23s\nresult-' + id,
				},
			}
		);
	}
	renderWithProviders(
		<ChatStream
			view={applyEvents(emptyView(), events)}
			sessionKey="/project:7"
		/>
	);
	const phase = screen.getByRole('button', { name: /2 次工具调用/ });
	expect(phase).toHaveAttribute('aria-expanded', 'false');
	expect(phase).not.toHaveTextContent('return 1');
	expect(screen.queryByText('a.rs')).toBeNull();
	fireEvent.click(phase);
	const calls = screen.getAllByRole('button', { name: /^Code Mode/ });
	expect(calls).toHaveLength(2);
	for (const [index, id] of ['a', 'b'].entries()) {
		const call = calls[index];
		const row = within(call.parentElement!);
		expect(call).toHaveAttribute('aria-expanded', 'false');
		expect(call).toHaveTextContent('调用工具 1 次');
		expect(call).not.toHaveTextContent(/JavaScript|1 项/);
		expect(row.getByText(id + '.rs')).toBeVisible();
		expect(row.queryByText('result-' + id)).toBeNull();
		fireEvent.click(call);
		expect(row.getByText('result-' + id)).toBeVisible();
		expect(row.getByText('输出 0.23s')).toBeVisible();
		expect(
			call.parentElement!.querySelectorAll('[data-code-line]')
		).toHaveLength(1);
	}
	expect(screen.queryByText('执行详情')).toBeNull();
});

test.each([
	['aborted', 'failed', 1],
	['done', 'completed', 2],
] as const)(
	'shows partial tool failures when the script is %s',
	(status, result, count) => {
		const row: ToolChipRow = {
			id: 'outer',
			label: 'codemode',
			status,
			chip: 'return 1',
			detail: [`Script ${result}\nWall time: 1.00s\n`],
			children: Array.from({ length: 6 }, (_, i) => ({
				id: String(i),
				label: 'smart_read',
				chip: i + '.rs',
				status: i === 0 ? 'aborted' : i < count ? 'rejected' : 'done',
			})),
		};
		renderWithProviders(<ToolChips rows={[row]} />);
		const call = screen.getByRole('button', { name: /^Code Mode/ });
		expect(call).toHaveTextContent('调用工具 6 次');
		expect(within(call).getByText(`${count} 个失败`)).not.toHaveClass(
			'sr-only'
		);
		expect(screen.getByText('已中断')).toBeVisible();
	}
);

test('failed scripts share the tool toggle and keep nested calls available like a batch', () => {
	const row: ToolChipRow = {
		id: 'outer',
		label: 'codemode',
		status: 'aborted',
		chip: Array.from({ length: 12 }, (_, i) => 'text(' + i + ')').join('\n'),
		detail: [
			'Script failed\nWall time: 1.00s\nfirst\nsecond\nthird\nfourth\nfifth\nScript error: oops',
		],
		children: Array.from({ length: 10 }, (_, i) => ({
			id: String(i),
			label: 'smart_read',
			chip: i + '.rs',
			status: 'done',
		})),
	};
	renderWithProviders(<ToolChips rows={[row]} />);
	const call = screen.getByRole('button', { name: /^Code Mode/ });
	expect(call).toHaveTextContent('失败');
	expect(call).toHaveTextContent('调用工具 10 次');
	expect(screen.getByText('0.rs')).toBeVisible();
	expect(screen.queryByText(/oops/)).toBeNull();
	expect(call.parentElement!.querySelector('[data-code-line]')).toBeNull();
	fireEvent.click(call);
	expect(call.parentElement!.querySelectorAll('[data-code-line]')).toHaveLength(
		12
	);
	expect(screen.getByText(/oops/)).toBeVisible();
	fireEvent.click(call);
	expect(call).toHaveAttribute('aria-expanded', 'false');
	expect(screen.getByText('0.rs')).toBeVisible();
});

test('reloaded results do not render an archived program placeholder', () => {
	const view = viewFromHistory(
		[
			{ role: 'user', content: 'run' },
			{
				role: 'assistant',
				content: '',
				tool_calls: [
					{
						id: 'a',
						type: 'function',
						function: {
							name: 'codemode',
							arguments: '{"code":"/* archived program */"}',
						},
					},
				],
			},
			{
				role: 'tool',
				tool_call_id: 'a',
				content: 'Script completed\nWall time: 0.15s\nresult',
			},
		],
		null,
		0
	);
	renderWithProviders(<ChatStream view={view} sessionKey="/project:7" />);
	fireEvent.click(screen.getByRole('button', { name: /1 次工具调用/ }));
	const call = screen.getByRole('button', { name: /^Code Mode/ });
	fireEvent.click(call);
	expect(screen.getByText('result')).toBeVisible();
	expect(call.parentElement).not.toHaveTextContent(
		/archived program|JavaScript|调用工具 0 次/
	);
	expect(call.parentElement!.querySelector('[data-code-line]')).toBeNull();
});

test('mixed tools use one phase, and script output stays literal', () => {
	const events: UiEvent[] = [{ UserPrompt: '检查' }];
	for (const name of ['smart_read', 'codemode']) {
		const ids = { name, call_id: name + '-id', parent: null, child_id: null };
		events.push(
			{
				ToolCallStarted: {
					...ids,
					args_preview: name === 'codemode' ? 'return secret' : 'file.txt',
				},
			},
			{
				ToolCallFinished: {
					...ids,
					ok: true,
					content:
						name === 'codemode'
							? 'Script completed\nWall time: 0.10s\n[x] #1\\nline'
							: 'body',
				},
			}
		);
	}
	renderWithProviders(
		<ChatStream
			view={applyEvents(emptyView(), events)}
			sessionKey="/project:7"
		/>
	);
	const phase = screen.getByRole('button', { name: /2 次工具调用/ });
	expect(phase).not.toHaveTextContent(/secret|JavaScript|调用工具 0 次/);
	fireEvent.click(phase);
	expect(screen.getByText('file.txt')).toBeVisible();
	fireEvent.click(screen.getByRole('button', { name: /^Code Mode/ }));
	expect(screen.getByText('[x] #1\\nline')).toBeVisible();
});

test('Code Mode previews use the current tool and the number of observed calls', () => {
	const script: ToolChipRow = {
		id: 'script',
		label: 'codemode',
		status: 'running',
		chip: 'if (false) await tools.bash({})',
	};
	expect(toolActivityPreview([script])).toBe('Code Mode');
	const children: ToolChipRow[] = [
		'smart_grep',
		'list_dir',
		'list_dir',
		'smart_read',
		'list_dir',
		'smart_read',
	].map((label, i) => ({
		label,
		id: String(i),
		chip: i === 5 ? 'README.md' : '',
		status: i === 5 ? 'running' : 'done',
	}));
	expect(toolActivityPreview([{ ...script, children }])).toBe(
		'Code Mode 调用 读取文件 README.md'
	);
	expect(toolActivityPreview([{ ...script, status: 'done', children }])).toBe(
		'Code Mode 调用工具 6 次'
	);
});

test('a reloaded script keeps its source and independent child results across a page boundary', () => {
	const call = {
		name: 'smart_read',
		args: 'a.rs',
		id: 'a',
		started_at: 10,
		ts: 40,
		content: 'first result',
		ok: true,
		ui_type: null,
	};
	const view = viewFromHistory(
		[
			{
				role: 'tool',
				tool_call_id: 'program',
				content: 'Script completed\nWall time: 0.15s\nfiltered',
				images: [{ path: '/project/screen.png', media_type: 'image/png' }],
				script_replay: {
					source: 'return 42',
					calls: [
						call,
						{
							...call,
							id: 'b',
							args: 'b.rs',
							ts: 30,
							content: 'second result',
							ok: false,
						},
					],
				},
			},
		],
		null,
		50
	);
	expect(view.items).toMatchObject([
		{ name: 'codemode', args: 'return 42', hi: 50 },
		{ callId: 'a', parent: 'program', childIndex: 0, hi: 50, ok: true },
		{ callId: 'b', parent: 'program', childIndex: 1, hi: 50, ok: false },
	]);
	renderWithProviders(
		<ChatStream view={view} workspaceRoot="/project" sessionKey="/project:7" />
	);
	fireEvent.click(
		screen.getByRole('button', { name: /2 次工具调用.*1 个失败/ })
	);
	fireEvent.click(
		screen.getByRole('button', { name: /^Code Mode.*调用工具 2 次.*1 个失败/ })
	);
	expect(screen.getByRole('button', { name: 'screen.png' })).toBeVisible();
	expect(document.querySelector('[data-code-line]')).toHaveTextContent(
		'return 42'
	);
	fireEvent.click(screen.getByRole('button', { name: /b.rs.*已中断/ }));
	expect(document.body).toHaveTextContent('second result');
	expect(document.body).not.toHaveTextContent('first result');
});

test('only confirmed placeholder executions fail on replay, even across pages', () => {
	const view = viewFromHistory(
		['/* archived program */', "store('count', 1)", undefined].map(
			(source, i) => ({
				role: 'tool' as const,
				tool_call_id: String(i),
				content: 'Script completed\nWall time: 0.05s',
				script_replay: source ? { source, calls: [] } : undefined,
			})
		),
		null,
		0
	);
	expect(view.items.filter((item) => item.kind === 'tool')).toMatchObject([
		{ args: '', ok: false, content: expect.stringContaining('未执行有效脚本') },
		{ args: "store('count', 1)", ok: true },
		{ args: '', ok: true },
	]);
});
