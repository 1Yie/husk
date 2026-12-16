import { useEffect, useRef, useState } from 'react';
import {
	ArrowUp,
	ChevronDown,
	Coins,
	Hammer,
	ListCheck,
	Monitor,
	Moon,
	PanelBottom,
	PanelRight,
	Plus,
	Sun,
	Terminal,
	Zap,
} from '@keyline-icons/react';
import { Switch } from '@/components/ui/switch';
import { useLayoutStore } from '@/app/layout/layout-store';
import { Skeleton } from '@/components/ui/skeleton';
import { TitleBar } from '@/components/title-bar';
import { emptyView, type SessionView } from '@/features/chat/hooks/stream-view';
import {
	fullStripOrder,
	resolveStripOrder,
	toggleStatusItem,
} from '@/components/title-bar/strip';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { Button } from '@/components/ui/button';
import {
	EmptyState,
	SettingRow,
	SettingSelect,
	SettingsCards,
	SettingsSection,
} from '@/features/settings/components';
import {
	getAppearance,
	setAppearance,
	type AppearanceConfig,
} from '@/lib/agent-ipc/sessions';
import { applyAppearance, broadcastAppearance } from '@/lib/appearance';
import { cn } from '@/lib/utils';
import { toast } from 'sonner';

type ThemeMode = 'system' | 'light' | 'dark';

const STATUS_PREVIEW_VIEW: SessionView = {
	...emptyView(),
	streaming: true,
	turnTotal: 1,
	runTotal: 4,
	taskTotal: 7,
	toksPerSec: 42.6,
	usage: {
		prompt: 18_240,
		completion: 1_260,
		contextWindow: 128_000,
		cachedTokens: 12_160,
		cacheWriteTokens: 2_560,
	},
	items: [
		{
			kind: 'tool',
			name: 'todo',
			args: '{}',
			ok: true,
			content: '2/3 done\n[x] #1 检查改动\n[x] #2 运行测试\n[ ] #3 完成任务',
		},
		{
			kind: 'tool',
			name: 'subagent',
			args: '检查改动',
			parent: 'delegate',
			childId: 1,
		},
		{
			kind: 'tool',
			name: 'subagent',
			args: '运行测试',
			parent: 'delegate',
			childId: 2,
		},
	],
};

const THEMES = [
	{ value: 'system', label: '跟随系统', Icon: Monitor },
	{ value: 'light', label: '浅色', Icon: Sun },
	{ value: 'dark', label: '深色', Icon: Moon },
] as const;

/** Literal zinc colours depict each theme independently of the current one. */
function PreviewWindow({ dark }: { dark: boolean }) {
	return (
		<div
			className={cn(
				'flex h-full min-w-0 flex-1 p-2.5 pb-0',
				dark ? 'bg-zinc-800' : 'bg-zinc-100'
			)}
		>
			<div
				className={cn(
					'flex w-full overflow-hidden rounded-t-lg border border-b-0 shadow-sm',
					dark
						? 'border-zinc-600/50 bg-zinc-900'
						: 'border-zinc-300/70 bg-[#ffffff]'
				)}
			>
				<div
					className={cn(
						'flex w-[28%] flex-col gap-1.5 border-r p-2',
						dark ? 'border-zinc-700 bg-zinc-800' : 'border-zinc-200 bg-zinc-50'
					)}
				>
					<span
						className={cn(
							'mb-1 h-1 w-3/4 rounded-full',
							dark ? 'bg-zinc-500' : 'bg-zinc-300'
						)}
					/>
					<span
						className={cn(
							'h-1 w-full rounded-full',
							dark ? 'bg-zinc-600' : 'bg-zinc-200'
						)}
					/>
					<span
						className={cn(
							'h-1 w-2/3 rounded-full',
							dark ? 'bg-zinc-600' : 'bg-zinc-200'
						)}
					/>
				</div>
				<div className="flex min-w-0 flex-1 flex-col gap-2 p-2.5">
					<span
						className={cn(
							'h-1 w-1/2 rounded-full',
							dark ? 'bg-zinc-500' : 'bg-zinc-300'
						)}
					/>
					<span
						className={cn(
							'h-3 w-3/4 self-end rounded-md',
							dark ? 'bg-zinc-700' : 'bg-zinc-100'
						)}
					/>
					<div className="flex flex-col gap-1">
						<span
							className={cn(
								'h-1 w-full rounded-full',
								dark ? 'bg-zinc-700' : 'bg-zinc-200'
							)}
						/>
						<span
							className={cn(
								'h-1 w-2/3 rounded-full',
								dark ? 'bg-zinc-700' : 'bg-zinc-200'
							)}
						/>
					</div>
					<span
						className={cn(
							'mt-auto h-4 w-full rounded-md border',
							dark
								? 'border-zinc-700 bg-zinc-800'
								: 'border-zinc-200 bg-zinc-50'
						)}
					/>
				</div>
			</div>
		</div>
	);
}

function ThemePreview({ mode }: { mode: ThemeMode }) {
	return (
		<div
			aria-hidden="true"
			className="border-hairline flex h-28 w-full overflow-hidden rounded-xl
				border"
		>
			{mode === 'system' ? (
				<>
					<PreviewWindow dark={false} />
					<PreviewWindow dark />
				</>
			) : (
				<PreviewWindow dark={mode === 'dark'} />
			)}
		</div>
	);
}

function ActivityPreview({ sidebar }: { sidebar: boolean }) {
	const tasks = (
		<div className="flex min-w-0 flex-col gap-1.5 px-2 py-2">
			<div className="flex items-center gap-1">
				<ListCheck
					className="size-2.5 shrink-0 text-emerald-600 dark:text-emerald-400"
				/>
				<span className="h-1 w-5 rounded-full bg-neutral-500" />
				<span className="h-1 w-5 rounded-full bg-neutral-200">
					<span className="block h-full w-1/3 rounded-full bg-emerald-500" />
				</span>
				{!sidebar && (
					<ChevronDown className="ml-auto size-2.5 text-neutral-500" />
				)}
			</div>
			{['w-3/4', 'w-full', 'w-1/2'].map((width, index) => (
				<div key={width} className="flex items-center gap-1.5">
					<span
						className={cn(
							`flex size-1.5 shrink-0 items-center justify-center rounded-full
							border`,
							index === 0
								? 'border-emerald-500 bg-emerald-500'
								: index === 1
									? 'border-amber-500'
									: 'border-neutral-400'
						)}
					>
						{index === 1 && (
							<span className="size-0.5 rounded-full bg-amber-500" />
						)}
					</span>
					<span
						className={cn(
							'h-[3px] max-w-[80%] rounded-full bg-neutral-300',
							width
						)}
					/>
				</div>
			))}
		</div>
	);

	return (
		<div
			aria-hidden
			className="border-hairline bg-workspace flex h-32 w-full gap-2
				overflow-hidden rounded-xl border p-3"
		>
			<div className="flex min-w-0 flex-1 flex-col justify-end gap-2">
				{sidebar && (
					<div className="mb-auto flex flex-col gap-1.5 pt-1">
						<span className="bg-panel mb-1 h-3 w-3/5 self-end rounded-full" />
						<span className="h-[3px] w-11/12 rounded-full bg-neutral-300" />
						<span className="h-[3px] w-2/3 rounded-full bg-neutral-200" />
					</div>
				)}
				<div className="bg-panel rounded-xl shadow-sm">
					{!sidebar && tasks}
					<div
						className="border-hairline flex h-11 flex-col justify-between
							rounded-lg border bg-white p-1.5"
					>
						<span
							className="mt-0.5 ml-0.5 h-[3px] w-2/5 rounded-full
								bg-neutral-300"
						/>
						<div className="flex items-center gap-1 text-neutral-600">
							<Plus className="size-2.5 shrink-0" />
							<span
								className="bg-panel flex h-3 items-center gap-1 rounded-full
									px-1"
							>
								<Hammer className="size-2" />
								<span className="h-0.5 w-2 rounded-full bg-neutral-400" />
							</span>
							<span
								className="bg-panel flex h-3 items-center gap-1 rounded-full
									px-1"
							>
								<Zap className="size-2" />
								<span className="h-0.5 w-2 rounded-full bg-neutral-400" />
							</span>
							<span
								className="bg-panel ml-auto flex size-3 shrink-0 items-center
									justify-center rounded-full"
							>
								<ArrowUp className="size-2" />
							</span>
						</div>
					</div>
				</div>
			</div>
			{sidebar && (
				<div
					className="border-hairline w-[37%] min-w-0 self-start rounded-lg
						border bg-white shadow-sm"
				>
					{tasks}
				</div>
			)}
		</div>
	);
}

export function AppearanceSettings() {
	const placement = useLayoutStore((state) => state.activityPlacement);
	const setActivity = useLayoutStore((state) => state.setActivity);
	const todos = useLayoutStore((state) => state.activityTodos);
	const jobs = useLayoutStore((state) => state.activityJobs);
	const [themeMode, setThemeModeState] = useState<ThemeMode>('system');
	const [replyDisplay, setReplyDisplay] =
		useState<NonNullable<AppearanceConfig['reply_display']>>('auto');
	const [currency, setCurrency] = useState<'usd' | 'cny'>('usd');
	const [strip, setStrip] = useState<{ items: string[]; hidden: string[] }>({
		items: [],
		hidden: [],
	});
	const [loaded, setLoaded] = useState(false);
	const [loadError, setLoadError] = useState('');
	const [loadAttempt, setLoadAttempt] = useState(0);
	// Preserve the complete config when applying a theme preview.
	const cfgRef = useRef<AppearanceConfig | null>(null);

	useEffect(() => {
		let alive = true;
		setLoadError('');
		void getAppearance()
			.then((cfg) => {
				if (!alive) return;
				cfgRef.current = cfg;
				setThemeModeState(cfg.theme_mode);
				setReplyDisplay(cfg.reply_display ?? 'auto');
				setCurrency(cfg.currency === 'cny' ? 'cny' : 'usd');
				const items = fullStripOrder(cfg.status_strip);
				const visible = new Set(resolveStripOrder(cfg.status_strip));
				setStrip({ items, hidden: items.filter((id) => !visible.has(id)) });
				applyAppearance(cfg);
				setLoaded(true);
			})
			.catch((e) => {
				if (alive) setLoadError(String(e));
			});
		return () => {
			alive = false;
		};
	}, [loadAttempt]);

	const setThemeMode = (v: ThemeMode) => {
		if (!cfgRef.current) return;
		setThemeModeState(v);
		const cfg = { ...cfgRef.current, theme_mode: v };
		cfgRef.current = cfg;
		applyAppearance(cfg);
		void setAppearance({ theme_mode: v })
			.then(() => broadcastAppearance())
			.catch((e) => toast.error('保存外观失败', { description: String(e) }));
	};

	/** The title bar's status strip: same stored field the strip itself writes. */
	const saveStrip = (next: { items: string[]; hidden: string[] }) => {
		if (!cfgRef.current) return;
		setStrip(next);
		cfgRef.current = { ...cfgRef.current, status_strip: next };
		void setAppearance({ status_strip: next })
			.then(() => broadcastAppearance())
			.catch((e) => toast.error('保存状态栏失败', { description: String(e) }));
	};

	const setCurrencyMode = (v: 'usd' | 'cny') => {
		if (!cfgRef.current) return;
		setCurrency(v);
		cfgRef.current = { ...cfgRef.current, currency: v };
		void setAppearance({ currency: v })
			.then(() => broadcastAppearance())
			.catch((e) =>
				toast.error('保存货币单位失败', { description: String(e) })
			);
	};

	if (loadError) {
		return (
			<KvList>
				<EmptyState
					icon={<Monitor className="h-4 w-4" />}
					title="无法读取外观设置"
					description={<span className="break-all">{loadError}</span>}
					action={
						<Button
							size="sm"
							variant="outline"
							onClick={() => setLoadAttempt((n) => n + 1)}
						>
							重试
						</Button>
					}
				/>
			</KvList>
		);
	}

	return (
		<div className="flex w-full min-w-0 flex-col gap-8">
			<SettingsSection title="主题">
				{!loaded ? (
					<div
						className="grid animate-pulse
							grid-cols-[repeat(auto-fit,minmax(min(100%,160px),1fr))] gap-3"
						aria-busy="true"
					>
						{THEMES.map(({ value }) => (
							<Skeleton key={value} className="h-[178px] rounded-2xl" />
						))}
					</div>
				) : (
					<SettingsCards
						value={themeMode}
						onChange={(v) => setThemeMode(v as ThemeMode)}
						className="grid-cols-[repeat(auto-fit,minmax(min(100%,160px),1fr))]"
						options={THEMES.map(({ value, label, Icon }) => ({
							value,
							label,
							icon: <Icon className="h-4 w-4" />,
							preview: <ThemePreview mode={value} />,
						}))}
					/>
				)}
			</SettingsSection>

			<SettingsSection title="会话活动">
				<SettingsCards
					value={placement}
					onChange={(activityPlacement) => {
						if (
							activityPlacement === 'sidebar' ||
							activityPlacement === 'composer'
						)
							setActivity({ activityPlacement });
					}}
					className="grid-cols-[repeat(auto-fit,minmax(min(100%,160px),1fr))]"
					options={[
						{
							value: 'composer',
							label: '输入框内',
							icon: <PanelBottom className="h-4 w-4" />,
							preview: <ActivityPreview sidebar={false} />,
						},
						{
							value: 'sidebar',
							label: '侧边栏',
							icon: <PanelRight className="h-4 w-4" />,
							preview: <ActivityPreview sidebar />,
						},
					]}
				/>
				{placement === 'sidebar' && (
					<KvList>
						<KvListContent>
							<SettingRow
								title="任务清单"
								icon={<ListCheck className="h-4 w-4" />}
							>
								<Switch
									aria-label="任务清单"
									checked={todos}
									onCheckedChange={(activityTodos) =>
										setActivity({ activityTodos })
									}
								/>
							</SettingRow>
							<SettingRow
								title="后台任务"
								icon={<Terminal className="h-4 w-4" />}
							>
								<Switch
									aria-label="后台任务"
									checked={jobs}
									onCheckedChange={(activityJobs) =>
										setActivity({ activityJobs })
									}
								/>
							</SettingRow>
						</KvListContent>
					</KvList>
				)}
			</SettingsSection>

			<SettingsSection title="状态栏">
				{!loaded ? (
					<div className="p-4">
						<Skeleton className="h-24 w-full rounded-xl" />
					</div>
				) : (
					<TitleBar
						view={STATUS_PREVIEW_VIEW}
						gitInfo={{ repo: true, branch: 'main', dirty: 1 }}
						modelCost={{ input: 2.5, cache_read: 0.25, output: 10 }}
						preview={{
							order: fullStripOrder(strip),
							hidden: new Set(strip.hidden),
							onCommit: (items, shownId) =>
								saveStrip({
									items,
									hidden: shownId
										? toggleStatusItem(strip.hidden, shownId, true)
										: strip.hidden,
								}),
							onToggle: (id, visible) =>
								saveStrip({
									items: fullStripOrder(strip),
									hidden: toggleStatusItem(strip.hidden, id, visible),
								}),
							onReset: () => {
								const items = fullStripOrder(null);
								const visible = new Set(resolveStripOrder(null));
								saveStrip({
									items,
									hidden: items.filter((id) => !visible.has(id)),
								});
							},
						}}
					/>
				)}
			</SettingsSection>

			<SettingsSection title="显示">
				<KvList>
					<KvListContent>
						<SettingRow
							title="回答展示"
							description="自动模式下，工作模式优先用图表展示数据，其他对话按需使用"
							icon={<PanelRight className="h-4 w-4" />}
							wideControl
						>
							{!loaded ? (
								<Skeleton className="h-8 w-full rounded-xl" />
							) : (
								<SettingSelect
									ariaLabel="回答展示"
									value={replyDisplay}
									options={[
										{ value: 'auto', label: '自动' },
										{ value: 'visual', label: '优先可视化' },
										{ value: 'markdown', label: '仅 Markdown' },
									]}
									onChange={async (value) => {
										const reply_display = value as typeof replyDisplay;
										try {
											await setAppearance({ reply_display });
											setReplyDisplay(reply_display);
											if (cfgRef.current)
												cfgRef.current = { ...cfgRef.current, reply_display };
											await broadcastAppearance();
										} catch (e) {
											toast.error('保存回答展示失败', {
												description: String(e),
											});
										}
									}}
								/>
							)}
						</SettingRow>
						<SettingRow
							title="货币单位"
							description="仅更改金额符号，不进行汇率换算"
							icon={<Coins className="h-4 w-4" />}
							wideControl
						>
							{!loaded ? (
								<Skeleton className="h-8 w-full rounded-xl" />
							) : (
								<SettingSelect
									value={currency}
									onChange={(v) => setCurrencyMode(v as 'usd' | 'cny')}
									ariaLabel="货币单位"
									options={[
										{ value: 'usd', label: '$ 美元' },
										{ value: 'cny', label: '¥ 人民币' },
									]}
								/>
							)}
						</SettingRow>
					</KvListContent>
				</KvList>
			</SettingsSection>
		</div>
	);
}
