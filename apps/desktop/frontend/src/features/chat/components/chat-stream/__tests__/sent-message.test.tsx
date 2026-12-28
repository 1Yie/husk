import { fireEvent, screen } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { readAttachment, saveDownload } from '@/lib/agent-ipc/sessions';
import { buildPayload } from '../../composer-bar/queued-payload';
import { parseSentMessage, SentMessage } from '../sent-message';

vi.mock('@/lib/agent-ipc/sessions', () => ({
	readAttachment: vi.fn(),
	saveDownload: vi.fn(),
}));

const image = {
	path: '/project/.husk/attachments/abc.png',
	name: '设计图.png',
	kind: 'image',
} as const;

test('image-only messages preview the original name without an empty text bubble', async () => {
	vi.mocked(readAttachment).mockResolvedValueOnce({
		...image,
		data_url: 'data:image/png;base64,AA==',
	});
	const { container } = renderWithProviders(
		<SentMessage
			text={buildPayload('', [image]).trim()}
			workspaceRoot="/project"
		/>
	);
	const button = await screen.findByRole('button', {
		name: '查看图片 设计图.png',
	});
	expect(container.children).toHaveLength(1);
	fireEvent.click(button);
	expect(screen.getByRole('dialog', { name: '设计图.png' })).toBeVisible();
});

test('sent pictures share the lightbox and open at the clicked attachment without rereading', async () => {
	const second = {
		...image,
		path: '/project/.husk/attachments/def.png',
		name: '另一张.png',
	};
	vi.mocked(readAttachment)
		.mockClear()
		.mockResolvedValueOnce({ ...image, data_url: 'data:image/png;base64,AA==' })
		.mockResolvedValueOnce({
			...second,
			data_url: 'data:image/png;base64,AQ==',
		});
	renderWithProviders(
		<SentMessage
			text={buildPayload('看看', [image, second])}
			workspaceRoot="/project"
		/>
	);
	const button = await screen.findByRole('button', {
		name: '查看图片 另一张.png',
	});
	fireEvent.click(button);
	const dialog = screen.getByRole('dialog', { name: '另一张.png' });
	expect(dialog).toHaveAttribute('data-image-lightbox');
	const closeButton = screen.getByRole('button', { name: '关闭图片' });
	expect(closeButton.parentElement).toHaveAttribute(
		'data-tauri-drag-region',
		'deep'
	);
	expect(closeButton).toHaveAttribute('data-tauri-drag-region', 'false');
	expect(
		screen.getByRole('button', { name: '另存图片' })
	).toHaveAttribute('data-tauri-drag-region', 'false');
	expect(screen.getByRole('button', { name: '选择图像' })).toHaveAttribute(
		'data-tauri-drag-region',
		'false'
	);
	expect(screen.getByRole('button', { name: /缩放/ })).toHaveAttribute(
		'data-tauri-drag-region',
		'false'
	);
	expect(dialog).toHaveTextContent('第 2 张，共 2 张');
	fireEvent.click(screen.getByRole('button', { name: '另存图片' }));
	expect(saveDownload).toHaveBeenCalledWith('另一张.png', 'AQ==');
	fireEvent.keyDown(dialog, { key: 'ArrowLeft' });
	expect(dialog).toHaveAccessibleName('设计图.png');
	expect(dialog.querySelector('img')).toHaveAttribute(
		'src',
		'data:image/png;base64,AA=='
	);
	expect(readAttachment).toHaveBeenCalledTimes(2);
	fireEvent.click(screen.getByRole('button', { name: '关闭图片' }));
	expect(screen.queryByRole('dialog')).toBeNull();
	expect(screen.getByText('看看')).toBeVisible();
});

test('unavailable historical pictures keep their file name', async () => {
	vi.mocked(readAttachment).mockRejectedValueOnce(new Error('missing'));
	renderWithProviders(
		<SentMessage
			text={'说明\n\n[attached image: /project/old.png]'}
			workspaceRoot="/project"
		/>
	);
	expect(await screen.findByText('old.png')).toBeVisible();
	expect(screen.getByText('说明')).toBeVisible();
});

test('mixed composer attachments retain order and hide file contents', () => {
	const text = buildPayload('看图', [
		image,
		{
			kind: 'text',
			name: 'notes.txt',
			path: '/project/notes.txt',
			content: 'private',
		},
		{ ...image, name: '另一张.png', path: '/project/two.png' },
		{ kind: 'binary', path: '/project/sample.zip', name: 'sample.zip' },
	]);
	const { images, body } = parseSentMessage(text, '/project');
	expect(images.map((x) => x.name)).toEqual(['设计图.png', '另一张.png']);
	expect(body).toContain('@/project/notes.txt');
	expect(body).toContain('@/project/sample.zip');
	expect(body).not.toMatch(/private|attached|\.png/);
});

test('references stop at punctuation and leave code and absolute paths intact', () => {
	const code =
		'```txt\n<attached-image path="/project/no.png"/>\n/compact\n```';
	const text =
		'看 @src/index.ts，执行 /compact。 $review /usr/bin/git\n' + code;
	expect(parseSentMessage(text, '/project')).toEqual({
		body:
			'看 `@src/index.ts`，执行 `/compact`。 `$review` /usr/bin/git\n' + code,
		images: [],
	});
});

test('pasted external markers do not automatically stage local files', () => {
	for (const path of ['/project2/a.png', '/project/../a.png']) {
		expect(
			parseSentMessage(buildPayload('', [{ ...image, path }]), '/project')
				.images
		).toEqual([]);
	}
});

test('attached Markdown files containing code fences do not leak into user bubbles', () => {
	const text = buildPayload('请审阅', [
		{
			kind: 'text',
			name: 'README.md',
			path: '/project/README.md',
			content: 'Intro\n\n```ts\nconst secret = 42;\n```\n\nAfter fence',
		},
	]);
	const { body } = parseSentMessage(text, '/project');
	expect(body).toContain('请审阅');
	expect(body).toContain('@/project/README.md');
	expect(body).not.toContain('secret');
	expect(body).not.toContain('After fence');
});

test('image data_url cache avoids rereading the same attachment across remounts', async () => {
	vi.mocked(readAttachment)
		.mockClear()
		.mockResolvedValueOnce({
			...image,
			data_url: 'data:image/png;base64,AA==',
		});
	const text = buildPayload('看图', [image]);
	const first = renderWithProviders(
		<SentMessage text={text} workspaceRoot="/project" />
	);
	await screen.findByRole('button', { name: '查看图片 设计图.png' });
	expect(readAttachment).toHaveBeenCalledTimes(1);
	expect(readAttachment).toHaveBeenCalledWith(image.path, { readOnly: true });
	first.unmount();

	renderWithProviders(<SentMessage text={text} workspaceRoot="/project" />);
	expect(
		screen.getByRole('button', { name: '查看图片 设计图.png' })
	).toBeVisible();
	expect(readAttachment).toHaveBeenCalledTimes(1);
});
