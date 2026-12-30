import { describe, expect, it, vi } from 'vitest';
import { Activity, EyeOff } from '@keyline-icons/react';
import { useDockStore } from '@/features/chat/components/dock/state';

vi.mock('@/lib/appearance', () => ({
	useCurrencySymbol: () => '$',
	APPEARANCE_CHANGED: 'appearance://changed',
}));
vi.mock('@/components/window-controls', () => ({ WindowControls: () => null }));
vi.mock('@/features/chat/components/stream-health', () => ({
	StreamHealth: () => null,
}));
import {
	act,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from '@testing-library/react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { TitleBar } from '../index';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { mockCommand } from '@/test/tauri';
import { TestResizeObserver } from '@/test/dom';
import { useLayoutStore } from '@/app/layout/layout-store';
import { DEFAULT_STATUS_ITEMS } from '../strip';

function viewWith() {
	const v = emptyView();
	v.usage = {
		prompt: 100_000,
		completion: 2_000,
		contextWindow: 200_000,
		cachedTokens: 90_000,
		cacheWriteTokens: 0,
	};
	v.toksPerSec = 42;
	v.items = [
		{ kind: 'user', text: 'hi' },
		{ kind: 'tool', name: 'read', args: '{}', ok: true },
		{ kind: 'tool', name: 'bash', args: '{}', ok: false },
		{ kind: 'assistant', text: 'done', streaming: false },
	];
	return v;
}

function renderBar(
	view = viewWith(),
	gitInfo: { repo: boolean; branch: string | null; dirty: number } | null = {
		repo: true,
		branch: 'main',
		dirty: 2,
	},
	extra: { onCompact?: () => void; activityHost?: HTMLDivElement } = {}
) {
	return render(
		<TooltipProvider>
			<TitleBar
				title="t"
				view={view}
				contextWindowHint={200_000}
				gitInfo={gitInfo}
				{...extra}
			/>
		</TooltipProvider>
	);
}

function enableModules(...ids: string[]) {
	mockCommand(
		'agent_session',
		() => ({
			status_strip: { items: [...ids, ...DEFAULT_STATUS_ITEMS], hidden: [] },
		}),
		'get_appearance'
	);
}

describe('TitleBar stat chips', () => {
	it('shows the default four for a session with a known zero cost', () => {
		const { container } = render(
			<TooltipProvider>
				<TitleBar
					view={{ ...viewWith(), sessionCost: { total: 0, partial: false } }}
					gitInfo={{ repo: true, branch: 'main', dirty: 2 }}
					modelCost={{ input: 0, output: 0 }}
				/>
			</TooltipProvider>
		);
		const labels = [
			...container.querySelectorAll('button[aria-haspopup=dialog]'),
		].map((button) => button.getAttribute('aria-label')?.split(' ')[0]);
		expect(labels).toEqual(['Git', 'Token', '上下文窗口', '会话成本']);
		expect(screen.getByRole('button', { name: '会话成本 $0.00' })).toBeTruthy();
		expect(screen.queryByRole('button', { name: '生成活动' })).toBeNull();
		expect(
			screen.queryByRole('button', { name: /任务清单|子代理/ })
		).toBeNull();
	});

	it('summarises activity, tokens and context on the bar', async () => {
		enableModules('activity');
		renderBar();
		expect(
			(await screen.findByRole('button', { name: '生成活动' })).textContent
		).toContain('1 步 · 2 调用');
		const tokens = screen.getByRole('button', {
			name: 'Token 用量',
		}).textContent;
		expect(tokens).toContain('102K tok');
		expect(tokens).toContain('缓存 90%');
		expect(
			screen.getByRole('button', { name: '上下文窗口' }).textContent
		).toContain('50%');
	});

	it('opens the detail card on click', async () => {
		renderBar();
		fireEvent.click(screen.getByRole('button', { name: 'Token 用量' }));
		expect(await screen.findByText('未缓存输入')).toBeTruthy();
		expect(screen.getByText('90,000 tok')).toBeTruthy();
	});

	it('keeps a sub-100% cache rate from rounding up to 100%', () => {
		const v = viewWith();
		v.usage = { ...v.usage, prompt: 100_000, cachedTokens: 99_999 };
		renderBar(v);
		expect(
			screen.getByRole('button', { name: 'Token 用量' }).textContent
		).toContain('缓存 99.99%');
		fireEvent.click(screen.getByRole('button', { name: 'Token 用量' }));
		expect(screen.getByText('99.99%')).toBeTruthy();
	});

	it('lists failed tool calls in the activity card', async () => {
		enableModules('activity');
		renderBar();
		fireEvent.click(await screen.findByRole('button', { name: '生成活动' }));
		expect(await screen.findByText('工具失败')).toBeTruthy();
	});
});

describe('Git chip', () => {
	it('keeps the branch up while the tree is clean', async () => {
		renderBar(viewWith(), { repo: true, branch: 'main', dirty: 0 });
		const chip = screen.getByRole('button', { name: 'Git 分支 main' });
		expect(chip.textContent).toContain('main');
		// The cleanliness is detail, not a display gate.
		fireEvent.click(chip);
		expect(await screen.findByText('未提交修改')).toBeTruthy();
		expect(screen.getByText('无')).toBeTruthy();
	});

	it('stays off outside a repository', () => {
		renderBar(viewWith(), { repo: false, branch: null, dirty: 0 });
		expect(screen.queryByRole('button', { name: /Git 分支/ })).toBeNull();
	});
});

/** jsdom's PointerEvent drops `pointerType`; React's enter/leave derive
 * from over/out, so dispatch those with the field set by hand. */
function mousePointer(type: 'pointerover' | 'pointerout') {
	const e = new MouseEvent(type, {
		bubbles: true,
		relatedTarget: document.body,
	});
	Object.defineProperty(e, 'pointerType', { value: 'mouse' });
	return e;
}

describe('context card', () => {
	it('shows estimated occupancy after compaction without changing the actual request', () => {
		const view = viewWith();
		view.compactedPrompt = 20_000;
		view.contextBreakdown = {
			system: 100,
			tools: 0,
			user: 0,
			memory: 0,
			assistant: 0,
			reasoning: 0,
			tool_calls: 0,
			tool_results: 0,
			other: 0,
			sources: { system: 100 },
		};
		renderBar(view);
		const context = screen.getByRole('button', { name: '上下文窗口' });
		expect(context).toHaveTextContent('10%');
		fireEvent.click(context);
		const card = within(screen.getByRole('dialog'));
		expect(card.getByText('~20K / 200K')).toBeTruthy();
		expect(card.getByText('~180K')).toBeTruthy();
		expect(card.queryByText('来源明细')).toBeNull();
		expect(card.queryByText('系统提示词')).toBeNull();
		expect(card.queryByText(/90%/)).toBeNull();
		fireEvent.click(screen.getByRole('button', { name: 'Token 用量' }));
		const tokens = within(screen.getByRole('dialog'));
		expect(tokens.getByText('102,000 tok')).toBeTruthy();
		expect(tokens.getByText('90,000 tok')).toBeTruthy();
	});

	it('scales the estimated breakdown to the reported prompt', async () => {
		const v = viewWith();
		v.contextBreakdown = {
			system: 10,
			tools: 10,
			user: 5,
			memory: 0,
			assistant: 5,
			reasoning: 10,
			tool_calls: 10,
			tool_results: 50,
			other: 0,
		};
		renderBar(v);
		fireEvent.click(screen.getByRole('button', { name: '上下文窗口' }));
		expect(await screen.findByText('工具结果')).toBeTruthy();
		// 50% of 100K reported prompt tokens.
		expect(screen.getByText('~50K')).toBeTruthy();
		expect(screen.getByText('思考过程')).toBeTruthy();
		expect(screen.queryByText('记忆召回')).toBeNull();
	});

	it.each([
		['code_mode', null],
		['react', null],
		['react', 'office'],
		['react', 'runtime_path_conflict'],
		['react', 'runtime_unavailable'],
	] as const)(
		'keeps strategy %s and reason %s out of the context card',
		async (strategy, reason) => {
			const v = viewWith();
			v.codeMode = {
				root: '/project',
				session_id: 1,
				revision: 0,
				view_id: null,
				view: { publication: 'none' },
				drain_pending: false,
				execution_strategy: strategy,
				requested_strategy: reason ? 'code_mode' : strategy,
				runtime_available: !reason || reason === 'office',
				fallback_reason: reason,
				fallback_detail:
					reason === 'runtime_unavailable' ? '需要委派 cgroup v2 子树。' : null,
			};
			renderBar(v);
			fireEvent.click(screen.getByRole('button', { name: '上下文窗口' }));
			expect(await screen.findByText('剩余空间')).toBeTruthy();
			expect(screen.getByRole('dialog').textContent).not.toMatch(
				/当前执行策略|Code Mode|ReAct|已切换到|需要委派 cgroup v2 子树/
			);
		}
	);

	it('keeps live source estimates separate from the scaled totals', async () => {
		const v = viewWith();
		v.contextBreakdown = {
			system: 50,
			tools: 50,
			user: 0,
			memory: 0,
			assistant: 0,
			reasoning: 0,
			tool_calls: 0,
			tool_results: 0,
			other: 0,
			message_count: 6,
			tool_count: 12,
			sources: {
				project_instructions: 37,
				runtime: 8,
				plugins: 2,
				tool_guidance: 3,
				conversation: 0,
			},
			changed_sources: ['runtime', 'git'],
		};
		renderBar(v);
		fireEvent.click(screen.getByRole('button', { name: '上下文窗口' }));
		fireEvent.click(await screen.findByText('来源明细'));
		expect(screen.getByText('2 项变化')).toBeTruthy();
		expect(screen.getByText('本次请求含 6 条消息、12 个工具定义')).toBeTruthy();
		expect(screen.getByText('工具使用指引')).toBeTruthy();
		expect(screen.getByText('插件上下文')).toBeTruthy();
		expect(screen.getByText('50 tokens')).toBeTruthy();
		expect(screen.getByText('37')).toBeTruthy();
		for (const label of ['指令与环境', '工作区与能力']) {
			expect(screen.getByText(label).closest('details')?.open).toBe(true);
		}
		const history = screen.getByText('记忆与对话');
		expect(history.closest('details')?.open).toBe(false);
		fireEvent.click(history);
		expect(history.closest('details')?.open).toBe(true);
		expect(screen.getByText('对话').parentElement?.textContent).toBe('对话0');
		expect(screen.getByText('实时状态').parentElement?.textContent).toContain(
			'已变化'
		);
		expect(
			screen.getByText('Git 开场摘要').parentElement?.textContent
		).toContain('已移除');
		expect(screen.getAllByText('~50K')).toHaveLength(2);
	});

	function setupCodeMode(v: ReturnType<typeof viewWith>, sessionId: number) {
		const execution = {
			root: '/toggle',
			session_id: sessionId,
			revision: 0,
			view_id: null,
			view: { publication: 'none' as const },
			runtime_available: true,
			script_tool_requested: false,
			script_tool_enabled: false,
			drain_pending: false,
		};
		v.codeMode = execution;
	}

	it.each([false, true])(
		'hides the inspector without request records (compacted=%s)',
		async (compacted) => {
			const v = emptyView();
			if (compacted) v.compactedPrompt = 20_000;
			setupCodeMode(v, compacted ? 18 : 17);
			renderBar(v);
			fireEvent.click(screen.getByRole('button', { name: '上下文窗口' }));
			expect(screen.queryByText('工具检查器')).toBeNull();
		}
	);

	it('inspects only the last live schema and searches across loading states', async () => {
		const v = viewWith();
		v.contextBreakdown = {
			system: 0,
			tools: 20,
			user: 0,
			memory: 0,
			assistant: 0,
			reasoning: 0,
			tool_calls: 0,
			tool_results: 0,
			other: 0,
			child_tool_inspections: {
				'23': {
					sent: {},
					omitted: { bash: 'scope' },
					excluded: { bash: 'role' },
					deferred: [],
					external: 1,
					external_tokens: 33,
				},
			},
			child_tool_inspection: {
				sent: {
					ask_parent: {
						description: 'Ask the parent',
						parameters: {},
						tokens: 5,
					},
				},
				deferred: [],
				omitted: {},
				external: 0,
			},
			tool_inspection: {
				sent: {
					smart_read: {
						description: 'Read one file',
						parameters: { required: ['path'] },
						tokens: 20,
					},
				},
				deferred: ['serena'],
				omitted: { submit_plan: 'plan' },
				external: 1,
			},
		};
		setupCodeMode(v, 16);
		renderBar(v);
		fireEvent.click(screen.getByRole('button', { name: '上下文窗口' }));
		fireEvent.click(await screen.findByText('工具检查器'));
		const scope = await screen.findByRole('combobox', { name: '检查请求' });
		expect(screen.queryByRole('switch', { name: /脚本工具/ })).toBeNull();
		fireEvent.change(scope, { target: { value: '23' } });
		expect(screen.getByText(/编排角色已过滤/)).toBeTruthy();
		expect(screen.getByText(/33 tokens/)).toBeTruthy();
		fireEvent.change(scope, { target: { value: 'child' } });
		expect(screen.getByText('向父代理提问')).toBeTruthy();
		expect(screen.queryByText('smart_read')).toBeNull();
		expect(screen.queryByRole('switch')).toBeNull();
		fireEvent.change(scope, { target: { value: 'main' } });
		expect(await screen.findByText('smart_read')).toBeTruthy();
		fireEvent.click(screen.getByText('读取文件'));
		expect(screen.getByText('Read one file')).toBeTruthy();
		fireEvent.click(screen.getByText('参数定义'));
		expect(screen.getByText(/"path"/)).toBeTruthy();
		expect(screen.getByText('serena')).toBeTruthy();
		expect(screen.getByText('语义代码分析')).toBeTruthy();
		fireEvent.change(screen.getByRole('searchbox'), {
			target: { value: '提交计划' },
		});
		expect(screen.getByText('submit_plan')).toBeTruthy();
		expect(screen.queryByText('serena')).toBeNull();
		fireEvent.change(screen.getByRole('searchbox'), {
			target: { value: 'plan' },
		});
		expect(screen.queryByText('smart_read')).toBeNull();
		expect(screen.getByText('条件 · 计划模式')).toBeTruthy();
	});

	it('falls back to the cache split without a breakdown', async () => {
		renderBar();
		fireEvent.click(screen.getByRole('button', { name: '上下文窗口' }));
		expect(await screen.findByText('缓存前缀')).toBeTruthy();
	});

	it('offers a compact button that calls onCompact', async () => {
		const onCompact = vi.fn();
		renderBar(viewWith(), undefined, { onCompact });
		fireEvent.click(screen.getByRole('button', { name: '上下文窗口' }));
		fireEvent.click(await screen.findByRole('button', { name: '压缩上下文' }));
		expect(onCompact).toHaveBeenCalledTimes(1);
	});

	it('disables compact while a turn is streaming', async () => {
		const v = viewWith();
		v.streaming = true;
		renderBar(v, undefined, { onCompact: vi.fn() });
		fireEvent.click(screen.getByRole('button', { name: '上下文窗口' }));
		const button = (await screen.findByRole('button', {
			name: '压缩上下文',
		})) as HTMLButtonElement;
		expect(button.disabled).toBe(true);
	});

	it('hides the compact button without an onCompact handler', async () => {
		renderBar();
		fireEvent.click(screen.getByRole('button', { name: '上下文窗口' }));
		expect(await screen.findByText('缓存前缀')).toBeTruthy();
		expect(screen.queryByRole('button', { name: '压缩上下文' })).toBeNull();
	});
});

describe('StatPopover focus', () => {
	it('replaces a pinned card when another status chip is hovered', async () => {
		enableModules('activity');
		renderBar();
		fireEvent.click(screen.getByRole('button', { name: 'Git 分支 main' }));
		expect(await screen.findByText('未提交修改')).toBeTruthy();
		fireEvent(
			await screen.findByRole('button', { name: '生成活动' }),
			mousePointer('pointerover')
		);
		expect(await screen.findByText('用户轮次')).toBeTruthy();
		await waitFor(() => expect(screen.getAllByRole('dialog')).toHaveLength(1));
		expect(screen.queryByText('未提交修改')).toBeNull();
	});

	it('does not ring the chip when a hover card closes', async () => {
		renderBar();
		const chip = screen.getByRole('button', { name: 'Token 用量' });
		fireEvent(chip, mousePointer('pointerover'));
		await screen.findByText('未缓存输入');
		fireEvent(chip, mousePointer('pointerout'));
		await waitFor(() => expect(screen.queryByText('未缓存输入')).toBeNull());
		expect(document.activeElement).not.toBe(chip);
	});

	it('returns focus on Esc after a hover card is pinned by clicking its trigger', async () => {
		renderBar();
		const chip = screen.getByRole('button', { name: 'Token 用量' });
		fireEvent(chip, mousePointer('pointerover'));
		await screen.findByText('未缓存输入');
		fireEvent.pointerDown(chip, { button: 0 });
		fireEvent.click(chip);
		fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });
		await waitFor(() => expect(screen.queryByText('未缓存输入')).toBeNull());
		await waitFor(() => expect(document.activeElement).toBe(chip));
	});
});

describe('TitleBar status strip order', () => {
	it('updates mounted chips when a saved appearance layout changes', async () => {
		const { emitTauriEvent, listenerCount, mockCommand } =
			await import('@/test/tauri');
		let config = {
			status_strip: {
				items: ['context', 'git', 'activity', 'tokens'],
				hidden: [] as string[],
			},
		};
		mockCommand('agent_session', () => config, 'get_appearance');
		const { container, unmount } = renderBar();
		const labels = () =>
			[...container.querySelectorAll('button[aria-label]')]
				.map((button) => button.getAttribute('aria-label') ?? '')
				.filter((label) =>
					/^(上下文窗口|Git 分支|生成活动|Token 用量)/.test(label)
				);
		await waitFor(() => expect(labels()[0]).toBe('上下文窗口'));
		config = {
			status_strip: {
				items: ['tokens', 'activity', 'context', 'git'],
				hidden: ['git', 'activity'],
			},
		};
		await act(async () => {
			emitTauriEvent('appearance://changed', {});
		});
		await waitFor(() =>
			expect(screen.queryByRole('button', { name: 'Git 分支 main' })).toBeNull()
		);
		expect(screen.queryByRole('button', { name: '生成活动' })).toBeNull();
		expect(labels()).toEqual(['Token 用量', '上下文窗口']);

		config = { status_strip: { ...config.status_strip, hidden: [] } };
		await act(async () => {
			emitTauriEvent('appearance://changed', {});
		});
		expect(
			await screen.findByRole('button', { name: 'Git 分支 main' })
		).toBeTruthy();
		expect(labels()[0]).toBe('Token 用量');
		await act(async () => {
			unmount();
		});
		expect(listenerCount('appearance://changed')).toBe(0);
	});

	it('respects an explicitly empty strip instead of restoring default chips', async () => {
		const { STATUS_MODULES } = await import('../strip');
		const { mockCommand } = await import('@/test/tauri');
		const ids = STATUS_MODULES.map((module) => module.id);
		mockCommand(
			'agent_session',
			() => ({
				status_strip: { items: ids, hidden: ids },
			}),
			'get_appearance'
		);
		renderBar();
		await waitFor(() =>
			expect(screen.queryByRole('button', { name: 'Git 分支 main' })).toBeNull()
		);
		expect(screen.queryByRole('button', { name: 'Token 用量' })).toBeNull();
		expect(screen.queryByRole('button', { name: '上下文窗口' })).toBeNull();
	});

	it('keeps a newer saved layout when the initial read resolves late', async () => {
		const { emitTauriEvent, listenerCount, mockCommand } =
			await import('@/test/tauri');
		const oldConfig = {
			status_strip: { items: ['git', 'tokens'], hidden: [] as string[] },
		};
		const newConfig = {
			status_strip: { items: ['tokens', 'git'], hidden: ['git'] },
		};
		let finishInitial!: (value: typeof oldConfig) => void;
		const initial = new Promise<typeof oldConfig>((resolve) => {
			finishInitial = resolve;
		});
		let calls = 0;
		mockCommand(
			'agent_session',
			() => (calls++ === 0 ? initial : newConfig),
			'get_appearance'
		);
		renderBar();
		await waitFor(() => expect(listenerCount('appearance://changed')).toBe(1));
		await act(async () => {
			emitTauriEvent('appearance://changed', {});
		});
		await waitFor(() =>
			expect(screen.queryByRole('button', { name: 'Git 分支 main' })).toBeNull()
		);
		await act(async () => {
			finishInitial(oldConfig);
		});
		expect(screen.queryByRole('button', { name: 'Git 分支 main' })).toBeNull();
	});

	it('renders the stored order and drops a hidden module', async () => {
		const { mockCommand } = await import('@/test/tauri');
		mockCommand(
			'agent_session',
			() => ({
				theme_mode: 'system',
				accent: '#339CFF',
				background: '#FFFFFF',
				foreground: '#1A1C1F',
				ui_font: 'system-ui',
				code_font: 'monospace',
				contrast: 45,
				status_strip: {
					items: ['context', 'git', 'activity', 'tokens', 'stream-health'],
					hidden: ['tokens'],
				},
			}),
			'get_appearance'
		);
		renderBar();
		await waitFor(() => {
			const chips = [...document.querySelectorAll('button[aria-label]')]
				.map((b) => b.getAttribute('aria-label') ?? '')
				.filter((l) => /^(上下文窗口|Git 分支|生成活动|Token 用量)/.test(l));
			expect(chips[0]).toMatch(/^上下文窗口/);
			expect(chips[1]).toMatch(/^Git 分支/);
			expect(chips.some((l) => l.startsWith('Token 用量'))).toBe(false);
		});
	});
});

describe('session activity', () => {
	const host = document.createElement('div');
	const activityBar = (view = activityView()) =>
		renderBar(view, null, { activityHost: host });

	it('stays collapsed while empty on a wide chat, auto-expands on activity, and uses a popover when narrow', () => {
		const room = document.createElement('div');
		const size = vi.spyOn(room, 'clientWidth', 'get').mockReturnValue(1034);
		document.documentElement.style.fontSize = '16px';
		const { unmount, rerender } = renderBar(emptyView(), null, {
			activityHost: room,
		});
		const update = (view: ReturnType<typeof emptyView>) =>
			rerender(
				<TooltipProvider>
					<TitleBar view={view} activityHost={room} />
				</TooltipProvider>
			);
		try {
			const trigger = screen.getByRole('button', { name: '会话活动' });
			// Empty wide sessions start collapsed so chat width is not eaten by an empty card.
			expect(trigger.getAttribute('aria-expanded')).toBe('false');
			expect(within(room).queryByRole('complementary')).toBeNull();
			const slot = room.firstElementChild as HTMLDivElement;
			expect(slot).toHaveClass('order-last');
			const animate = vi.fn((_keyframes: Keyframe[]) => ({ cancel: vi.fn() }));
			Object.defineProperty(slot, 'animate', { value: animate });

			// Incoming activity auto-expands the sidebar slot using resolved px keyframes.
			update(activityView());
			expect(trigger.getAttribute('aria-expanded')).toBe('true');
			const card = within(room).getByRole('complementary');
			expect(card.style.width).toBe('');
			expect(within(room).getByText('test')).toBeTruthy();
			expect(screen.queryByRole('dialog', { name: '会话活动' })).toBeNull();
			expect(animate).toHaveBeenCalledTimes(1);
			const [autoShow] = animate.mock.calls;
			expect(autoShow?.[0][0]?.width).toBe('0px');
			expect(autoShow?.[0][1]?.width).toBe('274.5px');

			// Manual collapse and re-expand animate smoothly without losing content.
			fireEvent.click(trigger);
			expect(within(room).queryByRole('complementary')).toBeNull();
			fireEvent.click(trigger);
			expect(within(room).getByText('1 运行中')).toBeTruthy();
			expect(animate).toHaveBeenCalledTimes(3);

			// Expanding details attaches scroll-edge shadow management and carries across resize.
			fireEvent.click(
				within(room).getByRole('button', { name: '查看活动详情' })
			);
			const detailsRegion = within(room).getByRole('region', {
				name: '活动详情',
			});
			expect(detailsRegion.parentElement?.dataset.scrollShadow).toBe('both');

			size.mockReturnValue(927);
			act(() => TestResizeObserver.resize(room));
			expect(within(room).queryByRole('complementary')).toBeNull();
			expect(screen.queryByRole('dialog', { name: '会话活动' })).toBeNull();
			expect(openActivity().getByText('running checks')).toBeTruthy();

			size.mockReturnValue(928);
			act(() => TestResizeObserver.resize(room));
			expect(within(room).getByText('running checks')).toBeTruthy();
			expect(screen.queryByRole('dialog', { name: '会话活动' })).toBeNull();

			// Clearing the last activity in auto mode returns the slot width to the chat.
			update(emptyView());
			const wideTrigger = screen.getByRole('button', { name: '会话活动' });
			expect(wideTrigger.getAttribute('aria-expanded')).toBe('false');
			expect(within(room).queryByRole('complementary')).toBeNull();

			// Manually opening while empty pins the empty card visible until dismissed.
			fireEvent.click(wideTrigger);
			const empty = within(room).getByText('暂无会话活动');
			expect(empty.querySelector('svg[aria-hidden="true"]')).toBeTruthy();
			expect(within(room).getByRole('complementary').style.width).toBe('10rem');
			expect(slot.style.width).toBe('calc(11rem)');
		} finally {
			unmount();
			size.mockRestore();
			document.documentElement.style.removeProperty('font-size');
		}
	});

	it('keeps a stable trigger icon, shows status dots, and switches to EyeOff only when all activity is hidden', () => {
		const bar = activityBar(emptyView());
		const trigger = screen.getByRole('button', { name: '会话活动' });
		const expectIcon = (Icon: typeof Activity) => {
			const expected = render(<Icon className="h-4 w-4" aria-hidden="true" />);
			expect(trigger.querySelector('svg')).toEqual(
				expected.container.firstChild
			);
			expected.unmount();
		};
		const update = (view: ReturnType<typeof emptyView>) =>
			bar.rerender(
				<TooltipProvider>
					<TitleBar view={view} activityHost={host} />
				</TooltipProvider>
			);

		expectIcon(Activity);
		expect(trigger.querySelector('span[aria-hidden="true"]')).toBeNull();

		update(activityView());
		expectIcon(Activity);
		expect(
			trigger.querySelector('span[aria-hidden="true"]')?.className
		).toContain('bg-accent');

		// Jobs-only state keeps the Activity icon instead of morphing into Terminal.
		const failedJobView = {
			...activityView(),
			items: [],
			bgJobs: [
				{
					...activityView().bgJobs[0],
					state: {
						kind: 'done' as const,
						label: '退出码 1',
						code: 1,
						reason: 'exited' as const,
					},
				},
			],
		};
		update(failedJobView);
		expectIcon(Activity);
		expect(
			trigger.querySelector('span[aria-hidden="true"]')?.className
		).toContain('bg-error');

		const { setActivity } = useLayoutStore.getState();
		try {
			act(() => setActivity({ activityTodos: false, activityJobs: false }));
			expectIcon(EyeOff);
		} finally {
			act(() => setActivity({ activityTodos: true, activityJobs: true }));
		}
	});

	it('offers direct dock jump on jobs-only cards and avoids duplicating the dock in wide mode', () => {
		const room = document.createElement('div');
		const size = vi.spyOn(room, 'clientWidth', 'get').mockReturnValue(1034);
		document.documentElement.style.fontSize = '16px';
		const jobsOnly = { ...activityView(), items: [] };
		const dock = useDockStore.getState();
		dock.setOpen(false);
		const { unmount } = renderBar(jobsOnly, null, { activityHost: room });
		try {
			const openBtn = within(room).getByRole('button', { name: '打开后台' });
			fireEvent.click(openBtn);
			expect(useDockStore.getState().open).toBe(true);
			expect(useDockStore.getState().tab).toBe('jobs');
			expect(within(room).queryByRole('complementary')).toBeNull();
		} finally {
			dock.setOpen(false);
			unmount();
			size.mockRestore();
			document.documentElement.style.removeProperty('font-size');
		}
	});

	function activityView() {
		const view = emptyView();
		view.items = [
			{
				kind: 'tool',
				name: 'todo',
				args: '{}',
				ok: true,
				content: '1/2 done\n[x] #1 inspect\n  [~] #1-1 test — running checks',
			},
		];
		view.bgJobs = [
			{
				id: 'job-1',
				command: 'pnpm test',
				state: { kind: 'running' },
				started_at_ms: 1,
				elapsed_ms: 0,
				notify: false,
				has_own_sink: true,
			},
		];
		return view;
	}

	function openActivity() {
		fireEvent.click(screen.getByRole('button', { name: '会话活动' }));
		return within(screen.getByRole('dialog', { name: '会话活动' }));
	}

	it('follows the current list and jobs while open, including a cleared list', () => {
		const view = activityView();
		const bar = activityBar(view);
		const panel = openActivity();
		expect(panel.getByText('1/2')).toBeTruthy();
		expect(panel.getByText('test')).toBeTruthy();
		expect(panel.queryByText('pnpm test')).toBeNull();
		expect(panel.queryByText('running checks')).toBeNull();
		fireEvent.click(panel.getByRole('button', { name: '查看活动详情' }));
		expect(panel.getByText('#1-1')).toBeTruthy();
		expect(panel.getByText('running checks')).toBeTruthy();
		expect(panel.getByText('pnpm test')).toBeTruthy();
		expect(panel.getByText('运行中')).toBeTruthy();

		const updated = activityView();
		updated.items.push({
			kind: 'tool',
			name: 'todo',
			args: '{}',
			ok: true,
			content: 'Cleared 2 todos.',
		});
		updated.bgJobs[0].state = { kind: 'paused' };
		const update = (next: typeof view) =>
			bar.rerender(
				<TooltipProvider>
					<TitleBar view={next} activityHost={host} />
				</TooltipProvider>
			);
		update(updated);
		expect(panel.queryByText('running checks')).toBeNull();
		expect(panel.getByText('已暂停')).toBeTruthy();
		fireEvent.click(panel.getByRole('button', { name: '返回活动概况' }));
		expect(panel.queryByText('pnpm test')).toBeNull();
		expect(panel.getByText('1 已暂停')).toBeTruthy();
		update(emptyView());
		expect(panel.queryByText('pnpm test')).toBeNull();
		const empty = panel.getByText('暂无会话活动');
		expect(empty.querySelector('svg[aria-hidden="true"]')).toBeTruthy();
		const dialog = screen.getByRole('dialog', { name: '会话活动' });
		expect(dialog.style.width).toBe('10rem');
	});

	it('follows the section choices from Appearance without extra settings in the card', () => {
		const { setActivity } = useLayoutStore.getState();
		activityBar();
		const panel = openActivity();
		try {
			expect(panel.queryByRole('switch')).toBeNull();
			expect(panel.queryByText('自定义显示')).toBeNull();
			act(() => setActivity({ activityTodos: false }));
			expect(panel.queryByText('test')).toBeNull();
			expect(panel.getByText('1 运行中')).toBeTruthy();
			act(() => setActivity({ activityJobs: false }));
			expect(panel.getByText('已隐藏所有活动')).toBeTruthy();
			act(() => setActivity({ activityTodos: true }));
			expect(panel.getByText('test')).toBeTruthy();
			expect(panel.queryByText('后台任务')).toBeNull();
		} finally {
			act(() => setActivity({ activityTodos: true, activityJobs: true }));
		}
	});
});

describe('TitleBar new status modules', () => {
	it('shows the task list only when the session has one', async () => {
		enableModules('todos');
		const withTodos = viewWith();
		withTodos.items = [
			...withTodos.items,
			{
				kind: 'tool',
				name: 'todo',
				args: '{}',
				ok: true,
				content: '1/2 done\n[ ] #1 a\n[x] #2 b',
			},
		];
		const { unmount } = renderBar(withTodos);
		expect(
			await screen.findByRole('button', { name: /任务清单 1\/2/ })
		).toBeTruthy();
		unmount();
		// No list in the view → no chip at all, not an empty one.
		await act(async () => {
			renderBar(viewWith());
		});
		expect(screen.queryByRole('button', { name: /任务清单/ })).toBeNull();
	});

	it('counts the running subagents, and only while one is out', async () => {
		enableModules('subagents');
		const withChild = viewWith();
		withChild.items = [
			...withChild.items,
			{
				kind: 'tool',
				name: 'subagent',
				args: '检查鉴权',
				parent: 'delegate',
				childId: 7,
			},
		];
		const { unmount } = renderBar(withChild);
		expect(
			await screen.findByRole('button', { name: /子代理 1 个/ })
		).toBeTruthy();
		unmount();
		await act(async () => {
			renderBar(viewWith());
		});
		expect(screen.queryByRole('button', { name: /子代理/ })).toBeNull();
	});

	it('keeps prices and the session total out of the token chip and card', () => {
		const view = viewWith();
		view.sessionCost = { total: 1.25, partial: false };
		view.usage.cacheWriteTokens = 500;
		render(
			<TooltipProvider>
				<TitleBar view={view} modelCost={{ input: 0, output: 3.6 }} />
			</TooltipProvider>
		);
		const cost = screen.getByRole('button', { name: '会话成本 $1.25' });
		expect(cost.textContent).toBe('$1.25');
		const tokens = screen.getByRole('button', { name: 'Token 用量' });
		expect(tokens).not.toHaveTextContent('$');
		fireEvent.click(tokens);
		const dialog = screen.getByRole('dialog');
		expect(dialog).not.toHaveTextContent(
			/\$|会话累计|基础价|按最近一次请求统计/
		);
		const card = within(dialog);
		expect(card.getByText('102,000 tok')).toBeTruthy();
		expect(card.getByText('100,000 tok')).toBeTruthy();
		expect(card.getByText('2,000 tok')).toBeTruthy();
		expect(card.getByText('90,000 tok')).toBeTruthy();
		expect(card.getByText('500 tok')).toBeTruthy();
		expect(card.getByText('9,500 tok')).toBeTruthy();
	});

	it('shows one session total above the model rates without a footnote', () => {
		const view = viewWith();
		view.sessionCost = { total: 6.89, partial: true };
		render(
			<TooltipProvider>
				<TitleBar
					view={view}
					modelCost={{ input: 10, cache_read: 1, output: 50 }}
				/>
			</TooltipProvider>
		);
		fireEvent.click(screen.getByRole('button', { name: '会话成本 ≥$6.89' }));
		const card = within(screen.getByRole('dialog'));
		expect(card.getByText('≥$6.89')).toBeTruthy();
		expect(card.queryByText('会话累计')).toBeNull();
		expect(card.queryByText('仅统计有记录的费用')).toBeNull();
		expect(card.getByText('当前基础价')).toBeTruthy();
		expect(card.getByText('每百万 Token')).toBeTruthy();
		expect(card.getAllByRole('definition').map((d) => d.textContent)).toEqual([
			'$10',
			'$1',
			'$50',
		]);
	});

	it('keeps the partial amount alone when there are no current prices', () => {
		const view = viewWith();
		view.sessionCost = { total: 0.15, partial: true };
		renderBar(view);
		fireEvent.click(screen.getByRole('button', { name: '会话成本 ≥$0.150' }));
		const card = within(screen.getByRole('dialog'));
		expect(card.getByText('≥$0.150')).toBeTruthy();
		expect(card.queryByText('仅统计有记录的费用')).toBeNull();
		expect(card.queryByText('当前基础价')).toBeNull();
	});

	it('respects an explicitly unavailable total even with a model price', () => {
		const view = viewWith();
		view.sessionCost = { total: null, partial: true };
		render(
			<TooltipProvider>
				<TitleBar view={view} modelCost={{ input: 0, output: 3.6 }} />
			</TooltipProvider>
		);
		expect(screen.queryByRole('button', { name: /会话成本/ })).toBeNull();
	});

	it('never substitutes a legacy last request for the session total', () => {
		render(
			<TooltipProvider>
				<TitleBar view={viewWith()} modelCost={{ input: 0, output: 3.6 }} />
			</TooltipProvider>
		);
		expect(screen.queryByRole('button', { name: /会话成本/ })).toBeNull();
		expect(
			screen.getByRole('button', { name: 'Token 用量' })
		).not.toHaveTextContent('$');
	});

	it('keeps the cost chip hidden when the model declares no price', () => {
		const { unmount } = renderBar(viewWith());
		expect(screen.queryByRole('button', { name: /会话成本/ })).toBeNull();
		unmount();
		renderBar(viewWith(), { repo: true, branch: 'main', dirty: 0 }, {});
		// `modelCost` absent is the same as a model without a cost block.
		expect(screen.queryByRole('button', { name: /会话成本/ })).toBeNull();
	});

	it.each([false, true])(
		'uses a currency-neutral billing icon without repeating the amount unit (preview=%s)',
		(preview) => {
			const { container } = render(
				<TooltipProvider>
					<TitleBar
						view={{
							...viewWith(),
							sessionCost: { total: 0.0072, partial: false },
						}}
						modelCost={{ input: 0, output: 3.6 }}
						preview={
							preview
								? {
										order: ['cost'],
										hidden: new Set(),
										onCommit: vi.fn(),
										onToggle: vi.fn(),
										onReset: vi.fn(),
									}
								: undefined
						}
					/>
				</TooltipProvider>
			);
			const cost = container.querySelector(
				'button[aria-label^="会话成本 "]'
			) as HTMLButtonElement;
			expect(cost.textContent).toBe('$0.0072');
			expect(cost).toHaveAccessibleName('会话成本 $0.0072');
			expect(cost.querySelector('svg')).toHaveAttribute('aria-hidden', 'true');
			if (!preview) {
				fireEvent.click(cost);
				const card = screen.getByRole('dialog');
				expect(within(card).queryByText('$', { exact: true })).toBeNull();
				expect(card.querySelector('svg')).not.toBeNull();
			}
		}
	);
});

describe('TitleBar settings preview', () => {
	it('keeps customization in settings rather than on the workspace status bar', () => {
		renderBar();
		expect(screen.queryByRole('button', { name: '自定义状态栏' })).toBeNull();
		fireEvent.contextMenu(
			screen.getByRole('button', { name: 'Git 分支 main' })
		);
		expect(screen.queryByRole('dialog', { name: '自定义状态栏' })).toBeNull();
		expect(screen.queryByText('恢复默认')).toBeNull();
	});

	it('embeds the real stat chips in an editable window without opening their cards', () => {
		const onCommit = vi.fn();
		const onToggle = vi.fn();
		const { container } = render(
			<TooltipProvider>
				<TitleBar
					title="Husk"
					view={viewWith()}
					contextWindowHint={200_000}
					gitInfo={{ repo: true, branch: 'main', dirty: 2 }}
					preview={{
						order: ['git', 'activity', 'tokens', 'context'],
						hidden: new Set(),
						onCommit,
						onToggle,
						onReset: vi.fn(),
					}}
				/>
			</TooltipProvider>
		);
		expect(
			container.querySelector('[data-status-preview-desktop]')
		).toBeTruthy();
		expect(
			container.querySelector('[data-status-preview-window]')
		).toBeTruthy();
		expect(screen.queryByText('Husk')).toBeNull();
		expect(screen.getByText('102K tok')).toBeTruthy();
		const chip = screen.getByRole('group', { name: 'Git 分支' });
		fireEvent.keyDown(chip, { key: 'ArrowRight', altKey: true });
		expect(onCommit.mock.calls[0][0]).toEqual([
			'activity',
			'git',
			'tokens',
			'context',
		]);
		fireEvent.click(screen.getByRole('button', { name: '隐藏Git 分支' }));
		expect(onToggle).toHaveBeenCalledWith('git', false);
		expect(screen.queryByText('未缓存输入')).toBeNull();
	});
});
