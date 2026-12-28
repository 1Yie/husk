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

	test('folds both legacy and current expanded /computer preambles into a visual chip', async () => {
		for (const prompt of [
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
			expect(await screen.findByText('使用电脑控制执行任务')).toBeInTheDocument();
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
