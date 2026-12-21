import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, test, vi } from 'vitest';
import { ComposerBar } from '../index';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { useAgentStore } from '@/stores/agent-store';
import { renderWithProviders } from '@/test/render';
import {
	deferred,
	emitTauriEvent,
	emitWebviewDragDrop,
	mockCommand,
	tauri,
} from '@/test/tauri';
import type { Attachment } from '@/lib/agent-ipc/sessions';
import { toast } from '@/lib/toast';

vi.mock('@/lib/toast', () => ({
	toast: { error: vi.fn(), success: vi.fn(), info: vi.fn() },
}));

const platform = vi.hoisted(() => ({ linux: false }));
vi.mock('@/lib/platform', async (importOriginal) => ({
	...(await importOriginal<typeof import('@/lib/platform')>()),
	get isLinux() {
		return platform.linux;
	},
}));

const image = (path: string, name = 'clipboard.png'): Attachment => ({
	path,
	name,
	kind: 'image',
	data_url: 'data:image/png;base64,aW1hZ2U=',
});
const file = (name = 'clipboard.png') =>
	new File(['image'], name, { type: 'image/png' });
const dataTransfer = (files: File[]) => ({
	files,
	items: files.map((value) => ({
		kind: 'file',
		type: value.type,
		getAsFile: () => value,
	})),
	types: ['Files'],
	getData: () => '',
});
const calls = (command: string, op?: string) =>
	tauri.invoke.mock.calls.filter(
		([name, args]) => name === command && (!op || args?.op === op)
	);
const attachments = () => screen.queryAllByRole('button', { name: /^移除 / });

beforeEach(() => {
	platform.linux = false;
	useAgentStore.setState(useAgentStore.getInitialState(), true);
	let sequence = 0;
	mockCommand('paste_clipboard', () =>
		image('/ws/.husk/attachments/native.png')
	);
	mockCommand(
		'agent_session',
		(args) =>
			image(
				`/ws/.husk/attachments/paste-${++sequence}.png`,
				(args?.payload as { name: string }).name
			),
		'attach_bytes'
	);
});

async function input() {
	renderWithProviders(<ComposerBar view={emptyView()} sessionKey="/ws:1" />);
	await screen.findByRole('button', { name: /当前模型: Model A/ });
	return screen.getByRole('textbox');
}

describe('composer clipboard images', () => {
	test.each([
		['macOS', { metaKey: true }],
		['Windows', { ctrlKey: true }],
	])(
		'%s attaches one image for one shortcut and paste event',
		async (_, modifier) => {
			const field = await input();
			fireEvent.keyDown(field, { key: 'v', ...modifier });
			fireEvent.paste(field, {
				clipboardData: dataTransfer([file('pasted.png')]),
			});
			await screen.findByRole('button', { name: '移除 pasted.png' });
			expect(attachments()).toHaveLength(1);
			expect(calls('agent_session', 'attach_bytes')).toHaveLength(1);
			expect(calls('paste_clipboard')).toHaveLength(0);
		}
	);

	test('GTK retains native image paste when the event has no clipboard data', async () => {
		platform.linux = true;
		const field = await input();
		fireEvent.keyDown(field, { key: 'v', ctrlKey: true });
		fireEvent.paste(field, { clipboardData: null });
		await waitFor(() => expect(attachments()).toHaveLength(1));
		expect(calls('paste_clipboard')).toHaveLength(1);
		expect(calls('agent_session', 'attach_bytes')).toHaveLength(0);
	});

	test('a multi-image paste uses each file once even when items and files alias', async () => {
		const field = await input();
		fireEvent.keyDown(field, { key: 'v', metaKey: true });
		fireEvent.paste(field, {
			clipboardData: dataTransfer([file('first.png'), file('second.png')]),
		});
		await waitFor(() => expect(attachments()).toHaveLength(2));
		expect(calls('agent_session', 'attach_bytes')).toHaveLength(2);
		expect(calls('paste_clipboard')).toHaveLength(0);
	});

	test('separate paste operations can each attach the same image', async () => {
		const field = await input();
		for (let count = 1; count <= 2; count++) {
			fireEvent.keyDown(field, { key: 'v', metaKey: true });
			fireEvent.paste(field, { clipboardData: dataTransfer([file()]) });
			await waitFor(() => expect(attachments()).toHaveLength(count));
		}
		expect(calls('agent_session', 'attach_bytes')).toHaveLength(2);
		expect(calls('paste_clipboard')).toHaveLength(0);
	});

	test('plain text keeps the browser paste behavior without a native image read', async () => {
		mockCommand('paste_clipboard', () => null);
		const field = await input();
		const user = userEvent.setup();
		await user.click(field);
		fireEvent.keyDown(field, { key: 'v', metaKey: true });
		await user.paste('plain clipboard text');
		expect(field).toHaveValue('plain clipboard text');
		expect(attachments()).toHaveLength(0);
		expect(calls('paste_clipboard')).toHaveLength(0);
	});

	test('Linux does not double-attach when WebKitGTK delivers files on paste', async () => {
		platform.linux = true;
		const field = await input();
		fireEvent.keyDown(field, { key: 'v', ctrlKey: true });
		fireEvent.paste(field, {
			clipboardData: dataTransfer([file('linux.png')]),
		});
		await screen.findByRole('button', { name: '移除 linux.png' });
		await new Promise((r) => setTimeout(r, 80));
		expect(attachments()).toHaveLength(1);
		expect(calls('agent_session', 'attach_bytes')).toHaveLength(1);
		expect(calls('paste_clipboard')).toHaveLength(0);
	});

	test('malformed file:// URI paste does not throw and falls back to plain text', async () => {
		const field = await input();
		expect(() => {
			fireEvent.paste(field, {
				clipboardData: {
					files: [],
					items: [],
					types: ['text/plain'],
					getData: () => 'file:///tmp/100%bad.png',
				},
			});
		}).not.toThrow();
		expect(attachments()).toHaveLength(0);
	});

	test('paste failure surfaces a toast error to the user', async () => {
		vi.spyOn(console, 'error').mockImplementation(() => {});
		vi.mocked(toast.error).mockClear();
		mockCommand(
			'agent_session',
			() => Promise.reject(new Error('粘贴内容过大（上限 20 MB）')),
			'attach_bytes'
		);
		const field = await input();
		fireEvent.paste(field, {
			clipboardData: dataTransfer([file('huge.png')]),
		});
		await waitFor(() =>
			expect(toast.error).toHaveBeenCalledWith('粘贴内容过大（上限 20 MB）')
		);
		expect(attachments()).toHaveLength(0);
	});

	test('switching session clears draft attachments and drops late reads', async () => {
		const slow = deferred<Attachment>();
		mockCommand('agent_session', () => slow.promise, 'attach_bytes');
		const { rerender } = renderWithProviders(
			<ComposerBar
				view={emptyView()}
				workspaceRoot="/ws-a"
				sessionKey="/ws-a:1"
			/>
		);
		await screen.findByRole('button', { name: /当前模型: Model A/ });
		const field = screen.getByRole('textbox');
		fireEvent.paste(field, {
			clipboardData: dataTransfer([file('late.png')]),
		});
		await waitFor(() =>
			expect(calls('agent_session', 'attach_bytes')).toHaveLength(1)
		);

		rerender(
			<ComposerBar
				view={emptyView()}
				workspaceRoot="/ws-b"
				sessionKey="/ws-b:2"
			/>
		);
		await act(async () =>
			slow.resolve(image('/ws-a/.husk/attachments/late.png', 'late.png'))
		);
		expect(attachments()).toHaveLength(0);
	});

	test('native webview drag-drop shows prominent guide, attaches files, and chips open lightbox', async () => {
		mockCommand(
			'agent_session',
			() => ({
				...image('/ws/.husk/attachments/dropped.png', 'dropped.png'),
				size: 2048,
			}),
			'read_attachment'
		);
		await input();
		act(() =>
			emitWebviewDragDrop('tauri://drag-enter', {
				paths: ['/tmp/dropped.png'],
				position: { x: 100, y: 100 },
			})
		);
		expect(screen.getByText('松开以添加图片')).toBeVisible();
		expect(screen.getByText('dropped.png')).toBeVisible();
		act(() =>
			emitWebviewDragDrop('tauri://drag-drop', {
				paths: ['/tmp/dropped.png'],
				position: { x: 100, y: 100 },
			})
		);
		const previewBtn = await screen.findByRole('button', {
			name: '预览图片 dropped.png',
		});
		expect(screen.queryByText('松开以添加图片')).toBeNull();
		expect(screen.getByText('2.0 KB')).toBeVisible();
		fireEvent.click(previewBtn);
		expect(screen.getByRole('dialog', { name: 'dropped.png' })).toBeVisible();
	});

	test('HTML5 file drag-drop works anywhere on the main surface, not only on the composer bar', async () => {
		await input();
		const dropped = file('body-drop.png');
		fireEvent.dragEnter(window, {
			dataTransfer: dataTransfer([dropped]),
		});
		expect(screen.getByText('松开以添加图片')).toBeVisible();
		fireEvent.drop(window, {
			dataTransfer: dataTransfer([dropped]),
		});
		await screen.findByRole('button', { name: '移除 body-drop.png' });
		expect(screen.queryByText('松开以添加图片')).toBeNull();
		expect(calls('agent_session', 'attach_bytes')).toHaveLength(1);
	});

	test('native macOS drag-drop handles raw/promised image drops and errors cleanly', async () => {
		vi.mocked(toast.error).mockClear();
		await input();
		act(() =>
			emitTauriEvent('husk://file-drag-enter', {
				count: 1,
				names: [],
				allImages: true,
			})
		);
		expect(screen.getByText('松开以添加图片')).toBeVisible();

		act(() =>
			emitTauriEvent('husk://file-drag-attached', {
				attachment: {
					...image('/ws/.husk/attachments/dropped-image.png', 'dropped-image.png'),
					size: 4096,
				},
			})
		);
		expect(screen.queryByText('松开以添加图片')).toBeNull();
		expect(
			await screen.findByRole('button', {
				name: '预览图片 dropped-image.png',
			})
		).toBeVisible();

		act(() =>
			emitTauriEvent('husk://file-drag-enter', {
				count: 2,
				names: ['a.png', 'b.png'],
				allImages: true,
			})
		);
		expect(screen.getByText('松开以添加 2 张图片')).toBeVisible();
		act(() => emitTauriEvent('husk://file-drag-leave', null));
		expect(screen.queryByText('松开以添加 2 张图片')).toBeNull();

		act(() =>
			emitTauriEvent('husk://file-drag-error', {
				error: '拖入的图片过大（上限 20 MB）',
			})
		);
		expect(toast.error).toHaveBeenCalledWith('拖入的图片过大（上限 20 MB）');
	});
});
