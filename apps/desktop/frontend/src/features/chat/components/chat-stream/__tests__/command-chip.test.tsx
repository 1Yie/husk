// A sent `/command` chip names itself from the same catalog the composer's
// panel lists — one set of descriptions, two surfaces.

import { fireEvent, screen } from '@testing-library/react';
import { describe, expect, test } from 'vitest';
import { ChatStream } from '@/features/chat/components/chat-stream';
import { cleanCopyText } from '@/features/chat/components/chat-stream/sent-message';
import { applyEvents } from '@/features/chat/hooks/apply-event';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { renderWithProviders } from '@/test/render';

describe('sent command chip', () => {
	test("its tooltip states the catalog's description", async () => {
		const view = applyEvents(emptyView(), [{ UserPrompt: '/compact' }]);
		renderWithProviders(<ChatStream view={view} sessionKey="/project:1" />);
		const chip = screen.getByText('压缩上下文');
		fireEvent.pointerEnter(chip);
		fireEvent.pointerMove(chip);
		expect(await screen.findByRole('tooltip')).toHaveTextContent('压缩上下文');
	});

	test('labels the sidebar-only command', () => {
		const view = applyEvents(emptyView(), [{ UserPrompt: '/browser 搜索' }]);
		renderWithProviders(<ChatStream view={view} sessionKey="/project:1" />);
		expect(screen.getByText('内置浏览器')).toBeVisible();
	});

	test('renders raw and legacy expanded /computer messages with the same chip', async () => {
		for (const prompt of [
			'/computer 打开系统设置',
			'/电脑控制 打开系统设置',
			'请使用电脑控制工具（`ui_snapshot`、`screenshot`、`computer`）完成以下桌面操作任务；先观察当前界面状态再操作，操作后验证结果。\n\n打开系统设置',
			'请使用电脑控制工具（`ui_snapshot`、`screenshot`、`computer`）完成以下桌面操作任务；先观察当前界面状态再操作。执行 `computer` 时优先传 `observe`（`"screenshot"` 或 `"snapshot"`）在同一回合里验收结果并拿到新的 `snapshot_id`；确定性的短连击（如点击输入框→输入→回车）可使用 `actions` 序列。\n\n打开系统设置',
		]) {
			const view = applyEvents(emptyView(), [{ UserPrompt: prompt }]);
			const { unmount } = renderWithProviders(
				<ChatStream view={view} sessionKey="/project:1" />
			);
			const chip = screen.getByText('电脑控制');
			expect(chip).toBeInTheDocument();
			expect(screen.queryByText('/computer')).toBeNull();
			expect(screen.getByText(/打开系统设置/)).toBeInTheDocument();
			expect(screen.queryByText(/请使用电脑控制工具/)).toBeNull();
			fireEvent.pointerEnter(chip);
			fireEvent.pointerMove(chip);
			expect(
				await screen.findByText('使用电脑控制执行任务')
			).toBeInTheDocument();
			unmount();
		}
	});
});

describe('cleanCopyText', () => {
	test('strips expanded /computer preamble and raw leading commands or skills', () => {
		const computerPrompt =
			'请使用电脑控制工具（`ui_snapshot`、`screenshot`、`computer`）完成以下桌面操作任务；先观察当前界面状态再操作，操作后验证结果。\n\n打开系统设置';
		expect(cleanCopyText(computerPrompt)).toBe('打开系统设置');
		expect(cleanCopyText('/computer 打开系统设置')).toBe('打开系统设置');
		expect(cleanCopyText('/电脑控制 打开系统设置')).toBe('打开系统设置');
		expect(cleanCopyText('/browser 搜索资料')).toBe('搜索资料');
		expect(cleanCopyText('/remember 用中文回答')).toBe('用中文回答');
		expect(cleanCopyText('$review 检查边界条件')).toBe('检查边界条件');
	});

	test('strips expanded skill preamble and keeps only skill arguments', () => {
		const withArgs =
			'The user invoked the `$review` skill. Follow its instructions exactly.\n\n---\n# Body\n\nSkill arguments: 检查 auth.ts';
		const withoutArgs =
			'The user invoked the `/review` skill. Follow its instructions exactly.\n\n---\n# Body';
		expect(cleanCopyText(withArgs)).toBe('检查 auth.ts');
		expect(cleanCopyText(withoutArgs)).toBe('');
	});

	test('collapses inlined workspace file blocks and drops local attached images', () => {
		const md =
			'看下这个 `<workspace-file path="src/main.rs">` ```\nfn main() {}\n```\n<attached-image path="/ws/.husk/shot.png" name="shot.png" />';
		expect(cleanCopyText(md, '/ws')).toBe('看下这个 @src/main.rs');
	});
});

test('live, restored and legacy plugin prompts show one badge and only the typed arguments', async () => {
	const { viewFromHistory } =
		await import('@/features/chat/hooks/view-from-history');
	const { catalog } = await import('@/features/plugins/catalog');
	const template = catalog
		.find((p) => p.id === 'meeting-brief')!
		.capabilities.commands[0].action.slice(7)
		.replace('{{settings.language}}', '中文');
	const snapshot =
		'The user invoked the `/meeting-brief:brief` plugin command. Follow these instructions:\n````\nprivate\n```\nbody\n````\n\n执行';
	for (const prompt of [
		snapshot,
		template + '\n\n执行',
		'/meeting-brief:brief 执行',
	]) {
		for (const view of [
			applyEvents(emptyView(), [{ UserPrompt: prompt }]),
			viewFromHistory([{ role: 'user', content: prompt }]),
		]) {
			expect(view.items[0]).toMatchObject({
				kind: 'user',
				text: '/meeting-brief:brief 执行',
			});
			const { container, unmount } = renderWithProviders(
				<ChatStream view={view} sessionKey="/project:1" />
			);
			expect(
				container.querySelector('[data-plugin-token="/meeting-brief:brief"]')
			).toHaveTextContent('会议纪要');
			expect(container).toHaveTextContent('执行');
			expect(container).not.toHaveTextContent(
				/private|本次对话提供|plugin command/
			);
			expect(cleanCopyText(prompt)).toBe('执行');
			unmount();
		}
	}
});

test('tool plugin references are not files and work beside plugin commands', () => {
	const view = applyEvents(emptyView(), [
		{ UserPrompt: '/demo:report 检查 @plugin:lookup @src/main.rs' },
	]);
	const { container } = renderWithProviders(
		<ChatStream view={view} sessionKey="/project:1" />
	);
	expect(container.querySelectorAll('[data-plugin-token]')).toHaveLength(2);
	expect(
		container
			.querySelector('[data-plugin-token="@plugin:lookup"]')
			?.closest('a')
	).toBeNull();
	expect(cleanCopyText('/demo:report 检查 @plugin:lookup')).toBe(
		'检查 @plugin:lookup'
	);
});
