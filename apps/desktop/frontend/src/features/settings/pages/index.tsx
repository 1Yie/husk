// Settings page — full-window takeover inside the main window (Zed-style):
// clicking the sidebar gear swaps the chat layout for a settings view with
// its own left nav + scrollable content, same window, same session running
// underneath. Esc or "返回工作区" goes back.

import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import {
	ArrowLeft,
	CursorSparkles,
	Bot,
	Brain,
	Cpu,
	FileText,
	FlaskConical,
	Info,
	ListCheck,
	Palette,
	Plug,
	SlidersHorizontal,
	Sparkles,
	Terminal,
	Wrench,
	ChartColumn,
	Keyboard,
} from '@keyline-icons/react';
import { SidebarScroll } from '@/components/sidebar-scroll';
import { cn } from '@/lib/utils';
import { FOCUS_RING } from '@/lib/theme';
import { WindowControls } from '@/components/window-controls';
import { framedShell, isMac } from '@/lib/platform';
import { GeneralPane } from '@/features/settings/pages/general/index';
import { DeveloperPane } from '@/features/settings/pages/general/developer';
import { AppearanceSettings } from '@/features/settings/pages/appearance/index';
import { TerminalSettings } from '@/features/settings/pages/terminal/index';
import { ShortcutsSettings } from '@/features/settings/pages/shortcuts/index';
import { StatsPane } from '@/features/settings/pages/stats/index';
import { AboutSettings } from '@/features/settings/pages/about/index';
import {
	AgentSettings,
	type AgentTab,
} from '@/features/settings/pages/agent/index';
import { getDevConfig } from '@/lib/agent-ipc/sessions';
import { onOpenSettings, type SettingsTarget } from '@/lib/settings-bus';

type SettingsTab =
	| 'general'
	| 'appearance'
	| 'terminal'
	| 'shortcuts'
	| 'developer'
	| 'stats'
	| AgentTab
	| 'about';

const NAV_GROUPS: {
	label: string;
	items: { key: SettingsTab; label: string; icon: React.ReactNode }[];
}[] = [
	{
		label: '基础设置',
		items: [
			{
				key: 'general',
				label: '常规',
				icon: <SlidersHorizontal className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'appearance',
				label: '外观',
				icon: <Palette className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'terminal',
				label: '终端',
				icon: <Terminal className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'shortcuts',
				label: '快捷键',
				icon: <Keyboard className="h-4 w-4 shrink-0" />,
			},
		],
	},
	{
		label: '智能体',
		items: [
			{
				key: 'instructions',
				label: '指令',
				icon: <FileText className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'rules',
				label: '规则',
				icon: <ListCheck className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'model',
				label: '模型',
				icon: <Cpu className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'memory',
				label: '记忆',
				icon: <Brain className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'skills',
				label: '技能',
				icon: <Sparkles className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'plugins',
				label: '插件',
				icon: <Plug className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'control',
				label: '操控',
				icon: <CursorSparkles className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'mcp',
				label: '连接器',
				icon: <Wrench className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'subagent',
				label: '子代理',
				icon: <Bot className="h-4 w-4 shrink-0" />,
			},
		],
	},
	{
		label: '系统',
		items: [
			{
				key: 'stats',
				label: '统计',
				icon: <ChartColumn className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'developer',
				label: '开发者选项',
				icon: <FlaskConical className="h-4 w-4 shrink-0" />,
			},
			{
				key: 'about',
				label: '关于',
				icon: <Info className="h-4 w-4 shrink-0" />,
			},
		],
	},
];

export function SettingsPage({
	onClose,
	initialTab = 'general',
}: {
	onClose: () => void;
	/** Where the overlay opens — a command can ask for 技能 / 记忆 directly. The
	 *  shell mounts this fresh on every open, so this is a starting point, not a
	 *  controlled value. */
	initialTab?: SettingsTab | SettingsTarget;
}) {
	const [target, setTarget] = useState(initialTab);
	const activeTab: SettingsTab =
		target === 'browser' || target === 'computer'
			? 'control'
			: target === 'orch'
				? 'model'
				: target;
	const [devUnlocked, setDevUnlocked] = useState(false);
	const contentRef = useRef<HTMLDivElement>(null);
	// Subscribe before the pane is visible. A second menu command may arrive
	// immediately after the first paint, before passive effects have run.
	useLayoutEffect(() => onOpenSettings(setTarget), []);
	// Esc goes back to the workspace — same reflex as every full-screen pane.
	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			if (e.key === 'Escape' && !e.defaultPrevented) onClose();
		};
		window.addEventListener('keydown', onKey);
		return () => window.removeEventListener('keydown', onKey);
	}, [onClose]);

	// Read the persisted unlock flag once on mount. The dev pane is hidden
	// by default — opting in is a manual edit of
	// the desktop's `settings.toml` (`developer_ui = true`), so a reload is
	// always required anyway; no event subscription needed.
	useEffect(() => {
		void getDevConfig()
			.then((c) => setDevUnlocked(c.developer_ui === true))
			.catch(() => {});
	}, []);

	// Old device links share a page. Keep its heading in view when the
	// requested section already fits, including on a full-height window.
	useLayoutEffect(() => {
		const content = contentRef.current;
		content?.scrollTo({ top: 0 });
		if (target === 'browser' || target === 'computer') {
			content
				?.querySelector(`#control-${target}`)
				?.scrollIntoView({ block: 'nearest' });
		}
	}, [target]);

	const tabMeta = NAV_GROUPS.flatMap((g) => g.items).find(
		(i) => i.key === activeTab
	);

	return (
		<div
			className={cn(
				`settings-layout relative flex h-full w-full overflow-hidden
				select-none`,
				framedShell ? 'main-workspace-frame bg-panel' : 'bg-white'
			)}
		>
			{/* Top draggable strip across the right area + window controls anchored at top-right */}
			<div
				data-tauri-drag-region="deep"
				className="absolute top-0 right-0 left-[240px] z-30 flex h-9
					items-center justify-end px-3 select-none"
			>
				<WindowControls />
			</div>

			{/* Left nav — same rail as session sidebar: panel bg, white active card */}
			<aside
				data-tauri-drag-region="deep"
				className={cn(
					'flex h-full w-[240px] flex-none flex-col justify-between select-none',
					framedShell ? 'bg-transparent' : 'border-hairline bg-panel border-r'
				)}
			>
				<div className="flex min-h-0 flex-1 flex-col">
					{/* Top title strip matching the main sidebar */}
					<div
						data-tauri-drag-region="deep"
						className={cn(
							`flex h-9 flex-none cursor-default items-center gap-2 px-3
							select-none`,
							framedShell ? 'bg-transparent' : 'bg-panel'
						)}
					>
						{/* The traffic lights end near 72px; this leaves a small gap before the title. */}
						{isMac && <div className="w-[68px] shrink-0" />}
						<span
							className="text-[12px] font-semibold tracking-tight
								text-neutral-700"
						>
							设置
						</span>
					</div>

					<div className="flex flex-none flex-col px-3 pt-3">
						<button
							type="button"
							onClick={onClose}
							className={cn(
								`flex h-8 cursor-pointer items-center gap-2 rounded-lg px-2
								text-[13px] font-medium text-neutral-500 transition-colors
								hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
								hover:text-neutral-800`,
								FOCUS_RING
							)}
						>
							<ArrowLeft className="h-4 w-4 shrink-0" />
							返回工作区
						</button>
					</div>

					{/* Same scroller rules as the session sidebar — `false` outer so a
              scrollbar drag can't move the window, `deep` inner so row gaps and
              the empty tail still drag it. */}
					<SidebarScroll
						data-settings-nav
						data-tauri-drag-region="false"
						className="min-h-0 flex-1 overflow-y-auto px-3 pt-3 pb-3"
					>
						<div
							data-tauri-drag-region="deep"
							className="flex min-h-full flex-col gap-4"
						>
							{NAV_GROUPS.map((g) => (
								<div key={g.label} className="flex flex-col gap-1">
									<span
										className="px-3 pb-1 text-[11px] font-medium tracking-wide
											text-neutral-500"
									>
										{g.label}
									</span>
									{g.items
										.filter((item) => item.key !== 'developer' || devUnlocked)
										.map((item) => (
											<button
												key={item.key}
												type="button"
												aria-current={
													activeTab === item.key ? 'page' : undefined
												}
												onClick={() => setTarget(item.key)}
												className={cn(
													`flex h-9 w-full cursor-pointer items-center gap-2.5
													rounded-lg px-3 text-[13px] transition-colors`,
													FOCUS_RING,
													activeTab === item.key
														? // Same recipe as the session sidebar's active row:
															// 6% black wash + bright text — the vars lift it in
															// both themes, no dark: override needed.
															`bg-[color-mix(in_srgb,var(--husk-black)_6%,transparent)]
																text-neutral-900`
														: `font-normal text-neutral-600
															hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
															hover:text-neutral-900`
												)}
											>
												{item.icon}
												<span>{item.label}</span>
											</button>
										))}
								</div>
							))}
						</div>
					</SidebarScroll>
				</div>
			</aside>

			{/* Content — big page title + grouped setting rows. */}
			<div
				className={cn(
					'relative min-h-0 min-w-0 flex-1 overflow-hidden bg-white',
					framedShell && 'border-hairline m-2 rounded-lg border'
				)}
			>
				<div
					ref={contentRef}
					data-settings-content
					className="no-scrollbar h-full overflow-y-auto"
				>
					<div className="mx-auto w-full max-w-3xl px-6 py-8 pb-16 sm:px-10">
						<h1
							className="mb-6 text-xl font-semibold tracking-tight
								text-neutral-900"
						>
							{tabMeta?.label}
						</h1>

						{activeTab === 'general' ? (
							<GeneralPane />
						) : activeTab === 'stats' ? (
							<StatsPane />
						) : activeTab === 'developer' ? (
							<DeveloperPane />
						) : activeTab === 'appearance' ? (
							<AppearanceSettings />
						) : activeTab === 'terminal' ? (
							<TerminalSettings />
						) : activeTab === 'shortcuts' ? (
							<ShortcutsSettings />
						) : activeTab === 'about' ? (
							<AboutSettings />
						) : (
							<AgentSettings
								tab={activeTab as AgentTab}
								initialModelTab={initialTab === 'orch' ? 'orch' : 'model'}
							/>
						)}
					</div>
				</div>
			</div>
		</div>
	);
}
