import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { mockCommand, tauri } from '@/test/tauri';
import { Knowledge } from '../knowledge';
import type { MemoryPage } from '@/lib/agent-ipc/sessions';

const note: MemoryPage = {
	id: 1,
	version: 3,
	previous: 2,
	title: '发布流程',
	markdown: '先阅读 [[回滚手册]]',
	kind: 'note',
	review_days: 0,
	sources: [],
	updated: 1700000000,
	review_reason: null,
};
const wiki: MemoryPage = {
	...note,
	id: 4,
	version: 4,
	previous: 0,
	kind: 'wiki',
	title: '回滚手册',
	markdown: '## 回滚步骤',
	review_reason: '已到复核日期',
	review_days: 90,
};
function setup() {
	const changed = vi.fn();
	renderWithProviders(
		<Knowledge pages={[note, wiki]} workspace="large-id" onChange={changed} />
	);
	return { user: userEvent.setup(), changed };
}
test('wiki links work in both directions and retain review status', async () => {
	const { user } = setup();
	await user.click(screen.getByRole('button', { name: '打开 发布流程' }));
	await user.click(screen.getByRole('button', { name: '回滚手册 · 待复核' }));
	expect(screen.getByText(/已到复核日期 · 暂停召回/)).toBeVisible();
	expect(screen.getByText('反向链接')).toBeVisible();
	await user.click(
		within(screen.getByRole('dialog')).getByRole('button', { name: '发布流程' })
	);
	expect(screen.getByRole('dialog', { name: '发布流程' })).toBeVisible();
});
test('a historical version is reviewed before restoring against the current version', async () => {
	const { user, changed } = setup();
	mockCommand(
		'agent_session',
		() => ({
			...note,
			version: 2,
			previous: 0,
			markdown: '旧规则',
			review_reason: '历史版本',
		}),
		'memory_page_revision'
	);
	mockCommand('agent_session', () => note, 'memory_page_save');
	await user.click(screen.getByRole('button', { name: '打开 发布流程' }));
	await user.click(screen.getByText('上一版'));
	await user.click(await screen.findByText('检查并恢复'));
	expect(screen.getByLabelText('Markdown 正文')).toHaveValue('旧规则');
	expect(changed).not.toHaveBeenCalled();
	await user.click(screen.getByText('恢复为新版本'));
	expect(tauri.invoke).toHaveBeenCalledWith('agent_session', {
		op: 'memory_page_save',
		payload: {
			workspace: 'large-id',
			draft: expect.objectContaining({ id: 1, version: 3, markdown: '旧规则' }),
		},
	});
	expect(changed).toHaveBeenCalledOnce();
});
test('a failed save keeps the draft and requires confirmation before discarding it', async () => {
	const { user } = setup();
	mockCommand(
		'agent_session',
		() => {
			throw new Error('页面已更新');
		},
		'memory_page_save'
	);
	await user.click(screen.getByText('待复核'));
	await user.click(screen.getByRole('button', { name: '打开 回滚手册' }));
	await user.click(screen.getByText('开始复核'));
	await user.type(screen.getByLabelText('Markdown 正文'), '补充');
	await user.click(screen.getByText('确认有效并保存'));
	expect(await screen.findByRole('alert')).toHaveTextContent('页面已更新');
	await user.keyboard('{Escape}');
	await user.click(screen.getByText('取消'));
	expect(screen.getByLabelText('Markdown 正文')).toHaveValue('## 回滚步骤补充');
});
test('new wiki pages get a review interval, Markdown notes persist by default', async () => {
	const { user } = setup();
	await user.click(screen.getByText('新建 Markdown'));
	expect(screen.getByLabelText('复核间隔')).toHaveValue(0);
	await user.keyboard('{Escape}');
	await user.click(screen.getByText('Wiki'));
	await user.click(screen.getByText('新建 Wiki'));
	expect(screen.getByLabelText('复核间隔')).toHaveValue(90);
});

test('knowledge uses the shared empty states and shows only relevant actions', async () => {
	const user = userEvent.setup();
	renderWithProviders(
		<Knowledge pages={[]} workspace="demo" onChange={() => {}} />
	);
	expect(screen.getByText('暂无 Markdown 记忆')).toBeVisible();
	expect(screen.queryByRole('textbox')).not.toBeInTheDocument();
	expect(screen.getByRole('button', { name: '新建 Markdown' })).toBeVisible();
	await user.click(screen.getByText('Wiki'));
	expect(screen.getByText('暂无 Wiki 页面')).toBeVisible();
	expect(screen.getByRole('button', { name: '新建 Wiki' })).toBeVisible();
	await user.click(screen.getByText('待复核'));
	expect(screen.getByText('暂无待复核页面')).toBeVisible();
	expect(screen.queryByText('导入 .md')).not.toBeInTheDocument();
});

test('page lists reuse five-row paging and reset after filtering', async () => {
	const user = userEvent.setup();
	const pages = Array.from({ length: 8 }, (_, i) => ({
		...note,
		id: i + 1,
		title: '记录' + i,
	}));
	renderWithProviders(
		<Knowledge pages={pages} workspace="demo" onChange={() => {}} />
	);
	expect(screen.queryByText('记录6')).toBeNull();
	await user.click(screen.getByRole('button', { name: '显示更多知识库页面' }));
	expect(screen.getByText('记录6')).toBeVisible();
	await user.click(screen.getByRole('button', { name: '收起知识库页面' }));
	expect(screen.queryByText('记录6')).toBeNull();
	await user.type(
		screen.getByPlaceholderText('搜索标题、正文或来源'),
		'missing'
	);
	expect(screen.getByText('没有匹配的页面')).toBeVisible();
});

test('Markdown preview renders the draft without loading remote images or losing edits', async () => {
	const { user } = setup();
	await user.click(screen.getByText('新建 Markdown'));
	const text = '# 操作规程\n\n![外部图片](https://example.invalid/a.png)';
	await user.type(
		screen.getByLabelText('Markdown 正文'),
		text.replace('[', '[[')
	);
	await user.click(screen.getByRole('tab', { name: '预览' }));
	expect(screen.getByRole('heading', { name: '操作规程' })).toBeVisible();
	expect(screen.queryByRole('img')).toBeNull();
	await user.click(screen.getByRole('tab', { name: '撰写' }));
	expect(screen.getByLabelText('Markdown 正文')).toHaveValue(text);
});

test('generated text stays read-only while editing annotations', async () => {
	const user = userEvent.setup();
	const page = {
		...note,
		generated: '现场核实的事实',
		managed: {
			verified: 1700000000,
			locked: false,
			references: [{ id: 7, version: 1, note: null }],
		},
	};
	renderWithProviders(
		<Knowledge pages={[page]} workspace="ws" onChange={vi.fn()} />
	);
	await user.click(screen.getByRole('button', { name: '打开 发布流程' }));
	expect(screen.getByRole('button', { name: '查看依据 #7' })).toBeVisible();
	await user.click(screen.getByText('编辑'));
	expect(screen.getByText('现场核实的事实')).toBeVisible();
	expect(screen.getByLabelText('个人批注')).toHaveValue(note.markdown);
	await user.clear(screen.getByLabelText('个人批注'));
	expect(screen.getByText('保存批注')).toBeEnabled();
});
