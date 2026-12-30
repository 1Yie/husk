import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
	ArrowLeft,
	Check,
	Globe,
	ListFilter,
	MoreHorizontal,
	Plug,
	Plus,
	Search,
} from '@keyline-icons/react';
import { ManagementLayout } from '@/app/layout/management-layout';
import { Button } from '@/components/ui/button';
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
	EmptyState,
	SearchBox,
	Tag,
	matchQuery,
} from '@/features/settings/components';
import { PluginsPane } from '@/features/settings/pages/agent/plugins';
import { onCoreChange } from '@/lib/agent-ipc/events';
import { listPlugins, type PluginInventory } from '@/lib/agent-ipc/plugins';
import { FOCUS_RING } from '@/lib/theme';
import { toast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import {
	catalog,
	inspectManifest,
	parseManifest,
	pluginCategory,
	readPackage,
	type Manifest,
} from './catalog';
import { PluginDetailView } from './detail-view';
import { InstallDialog } from './install-dialog';
import { CapabilityStats, PluginIcon } from './plugin-visual';
import { SourceDialog } from './source-dialog';

const tabs = [
	{ key: 'discover', label: '发现插件', icon: <Search className="h-4 w-4" /> },
	{ key: 'installed', label: '已安装', icon: <Plug className="h-4 w-4" /> },
] as const;
type Tab = (typeof tabs)[number]['key'];
type DiscoverScope = 'all' | 'available' | 'installed';

const SCOPE_LABELS: Record<DiscoverScope, string> = {
	all: '全部',
	available: '未安装',
	installed: '已安装',
};

function catalogHost(url: string): string {
	try {
		return new URL(url).host || '第三方目录';
	} catch {
		return '第三方目录';
	}
}

export function PluginsPage({ onClose }: { onClose: () => void }) {
	const [tab, setTab] = useState<Tab>('installed');
	const [source, setSource] = useState<string>();
	const [inventory, setInventory] = useState<PluginInventory | null>(null);
	const [failure, setFailure] = useState(false);
	const [selected, setSelected] = useState<{
		manifest: Manifest;
		origin: string;
	}>();
	const [pending, setPending] = useState<{
		manifest: Manifest;
		origin?: string;
		inventory: PluginInventory;
	}>();
	const [discoverScope, setDiscoverScope] = useState<DiscoverScope>('all');
	const [query, setQuery] = useState('');
	const input = useRef<HTMLInputElement>(null);
	const folder = useRef<HTMLInputElement>(null);
	const [openSource, setOpenSource] = useState(false);
	const [external, setExternal] = useState<{ url: string; rows: Manifest[] }>();

	const serial = useRef(0);
	const reload = useCallback(() => {
		const id = ++serial.current;
		void listPlugins()
			.then((rows) => {
				if (id === serial.current) {
					setInventory(rows);
					setFailure(false);
				}
			})
			.catch(() => {
				if (id === serial.current) {
					setInventory(null);
					setFailure(true);
				}
			});
	}, []);
	useEffect(() => {
		reload();
		const off = onCoreChange(({ control }) => {
			if (control === 'workspace' || control === 'plugins') reload();
		});
		return () => {
			serial.current++;
			void off.then((stop) => stop());
		};
	}, [reload]);
	useEffect(() => {
		const key = (e: KeyboardEvent) => {
			if (
				e.key === 'Escape' &&
				!e.repeat &&
				!e.defaultPrevented &&
				!pending &&
				!openSource &&
				!document.querySelector(
					'[role="dialog"],[role="alertdialog"],[role="menu"]'
				)
			) {
				e.preventDefault();
				if (selected && tab === 'discover') setSelected(undefined);
				else onClose();
			}
		};
		window.addEventListener('keydown', key);
		return () => window.removeEventListener('keydown', key);
	}, [pending, openSource, selected, tab, onClose]);

	const navigate = (next: Tab, dir?: string) => {
		setSelected(undefined);
		setSource(dir);
		setTab(next);
	};

	const importFile = async (file: File) => {
		if (!inventory) return;
		if (file.size > 65536) {
			toast.error('清单不能超过 64 KiB');
			return;
		}
		try {
			setPending({ manifest: parseManifest(await file.text()), inventory });
		} catch (error) {
			toast.error(
				error instanceof Error &&
					error.message === '请在设置的连接器页面添加 MCP 服务'
					? error.message
					: '请选择有效的 manifest.json 文件'
			);
		}
	};

	const install = (
		<DropdownMenu>
			<DropdownMenuTrigger asChild>
				<Button
					size="sm"
					variant="outline"
					className="h-7 shrink-0 gap-1.5 text-xs"
					disabled={!inventory}
				>
					<Plus className="h-3.5 w-3.5" aria-hidden="true" />
					导入插件
				</Button>
			</DropdownMenuTrigger>
			<DropdownMenuContent align="end">
				<DropdownMenuItem onSelect={() => input.current?.click()}>
					从清单或插件包导入
				</DropdownMenuItem>
				<DropdownMenuItem onSelect={() => folder.current?.click()}>
					从本地目录导入
				</DropdownMenuItem>
				<DropdownMenuItem onSelect={() => setOpenSource(true)}>
					打开远程目录
				</DropdownMenuItem>
			</DropdownMenuContent>
		</DropdownMenu>
	);

	const items: Manifest[] = external?.rows ?? catalog;
	const installedFor = useCallback(
		(id: string) => inventory?.plugins.find((p) => p.id === id && p.package),
		[inventory]
	);

	const counts = useMemo(
		() => ({
			all: items.length,
			available: items.filter((m) => !installedFor(m.id)).length,
			installed: items.filter((m) => !!installedFor(m.id)).length,
		}),
		[items, installedFor]
	);

	const matches = useMemo(
		() =>
			items.filter((m) => {
				const installed = !!installedFor(m.id);
				if (discoverScope === 'available' && installed) return false;
				if (discoverScope === 'installed' && !installed) return false;
				const details = inspectManifest(m);
				return matchQuery(
					query,
					m.id,
					m.name,
					pluginCategory(m.id),
					details.description,
					...details.commands.map((c) => c.name),
					...details.skills.map((s) => s.name),
					...details.agents.map((a) => a.name)
				);
			}),
		[items, discoverScope, query, installedFor]
	);

	const originLabel = external?.url ?? '随 Husk 提供';
	const selectedInstalled = selected
		? installedFor(selected.manifest.id)
		: undefined;
	const selectedActionLabel = selectedInstalled
		? external || selectedInstalled.version !== selected?.manifest.version
			? '检查更新'
			: '查看插件'
		: '安装';

	return (
		<>
			<ManagementLayout<Tab>
				title="插件"
				heading={
					selected && tab === 'discover'
						? '插件详情'
						: tabs.find((v) => v.key === tab)!.label
				}
				navItems={tabs}
				tab={tab}
				setTab={(next) => navigate(next)}
				onClose={onClose}
				contentKey={
					selected && tab === 'discover'
						? `detail:${selected.manifest.id}`
						: tab
				}
				contentClassName="max-w-4xl"
			>
				<input
					hidden
					type="file"
					multiple
					aria-label="插件目录"
					ref={(node) => {
						folder.current = node;
						node?.setAttribute('webkitdirectory', '');
					}}
					onChange={(e) => {
						const files = Array.from(e.target.files ?? []);
						e.target.value = '';
						if (!files.length || !inventory) return;
						void readPackage(files)
							.then((manifest) => setPending({ manifest, inventory }))
							.catch((e) =>
								toast.error(e instanceof Error ? e.message : '无法导入插件目录')
							);
					}}
				/>
				<input
					hidden
					ref={input}
					aria-label="插件清单"
					type="file"
					accept=".json,application/json"
					onChange={(e) => {
						const file = e.target.files?.[0];
						e.target.value = '';
						if (file) void importFile(file);
					}}
				/>
				{failure ? (
					<div role="alert" className="text-xs text-neutral-600">
						插件列表加载失败{' '}
						<Button onClick={reload} variant="outline" size="sm">
							重试
						</Button>
					</div>
				) : (
					<>
						{inventory?.workspaceAvailable === false && (
							<p className="mb-4 text-xs text-neutral-500">
								当前仅显示全局配置。打开工作区后可授权并运行插件。
							</p>
						)}
						{tab === 'installed' && (
							<PluginsPane
								ov={inventory}
								onReload={reload}
								initialSource={source}
							/>
						)}
						{tab === 'discover' && selected ? (
							<PluginDetailView
								manifest={selected.manifest}
								installed={selectedInstalled}
								origin={selected.origin}
								backLabel="返回发现插件"
								actionLabel={selectedActionLabel}
								actionDisabled={!inventory}
								onBack={() => setSelected(undefined)}
								onReload={reload}
								onAction={() => {
									if (
										selectedInstalled &&
										!external &&
										selectedInstalled.version === selected.manifest.version
									) {
										navigate('installed', selectedInstalled.dir);
									} else if (inventory) {
										setPending({
											manifest: selected.manifest,
											inventory,
											origin: selected.origin,
										});
									}
								}}
							/>
						) : tab === 'discover' ? (
							<div className="flex flex-col gap-6">
								<div className="flex flex-wrap items-center gap-2">
									<SearchBox
										value={query}
										onChange={setQuery}
										placeholder="搜索插件..."
										className="ml-0 w-full sm:w-64"
									/>
									<DropdownMenu>
										<DropdownMenuTrigger asChild>
											<Button
												size="icon-sm"
												variant="outline"
												aria-label="筛选插件"
												title={`筛选：${SCOPE_LABELS[discoverScope]}`}
												className={cn(
													'shrink-0 text-neutral-600 hover:text-neutral-900',
													discoverScope !== 'all' &&
														'border-neutral-300 bg-neutral-100 text-neutral-900'
												)}
											>
												<ListFilter
													className="h-3.5 w-3.5"
													aria-hidden="true"
												/>
											</Button>
										</DropdownMenuTrigger>
										<DropdownMenuContent
											align="start"
											className="min-w-[140px]"
										>
											{(['all', 'available', 'installed'] as const).map(
												(scope) => (
													<DropdownMenuItem
														key={scope}
														onSelect={() => setDiscoverScope(scope)}
														className="flex items-center justify-between gap-4"
													>
														<span className="flex items-center gap-2">
															<Check
																aria-hidden="true"
																className={cn(
																	'h-3.5 w-3.5',
																	discoverScope === scope
																		? 'opacity-100'
																		: 'opacity-0'
																)}
															/>
															{SCOPE_LABELS[scope]}
														</span>
														<span
															className="text-[11px] text-neutral-400
																tabular-nums"
														>
															{counts[scope]}
														</span>
													</DropdownMenuItem>
												)
											)}
										</DropdownMenuContent>
									</DropdownMenu>
									<div className="ml-auto flex shrink-0 items-center">
										{install}
									</div>
								</div>

								<section className="flex flex-col gap-3">
									<div className="flex items-center justify-between gap-3">
										<div className="flex min-w-0 flex-wrap items-center gap-2">
											<h2 className="text-sm font-semibold text-neutral-900">
												{external ? catalogHost(external.url) : '内置插件'}
											</h2>
											{discoverScope !== 'all' && (
												<button
													type="button"
													onClick={() => setDiscoverScope('all')}
													className={cn(
														`border-hairline inline-flex h-5 cursor-pointer
															items-center gap-1 rounded-md border
															bg-[var(--husk-subtle-surface)] px-1.5 text-[11px]
															text-neutral-600 transition-colors
															hover:text-neutral-900`,
														FOCUS_RING
													)}
												>
													{SCOPE_LABELS[discoverScope]}
													<span aria-hidden="true" className="text-neutral-400">
														×
													</span>
												</button>
											)}
											{external && (
												<p
													className="flex w-full items-center gap-1.5 text-xs
														text-neutral-500"
												>
													<Globe
														className="h-3.5 w-3.5 shrink-0"
														aria-hidden="true"
													/>
													<span className="truncate" title={external.url}>
														{external.url}
													</span>
												</p>
											)}
										</div>
										{external && (
											<Button
												variant="ghost"
												size="sm"
												className="h-7 shrink-0 gap-1 px-2 text-xs"
												onClick={() => {
													setExternal(undefined);
													setSelected(undefined);
													setDiscoverScope('all');
													setQuery('');
												}}
											>
												<ArrowLeft className="h-3 w-3" aria-hidden="true" />
												返回内置目录
											</Button>
										)}
									</div>

									{matches.length ? (
										<div className="grid grid-cols-1 gap-3 md:grid-cols-2">
											{matches.map((m) => {
												const installed = installedFor(m.id);
												const details = inspectManifest(m);
												const hasUpdate =
													!!installed &&
													(!!external || installed.version !== m.version);
												const category = pluginCategory(m.id);
												const triggerAction = () => {
													if (
														installed &&
														!external &&
														installed.version === m.version
													) {
														navigate('installed', installed.dir);
													} else if (inventory) {
														setPending({
															manifest: m,
															inventory,
															origin: originLabel,
														});
													}
												};
												return (
													<article
														key={m.id}
														className="bg-card border-hairline relative flex
															flex-col gap-3 rounded-2xl border p-4 shadow-2xs
															transition-colors hover:border-neutral-300"
													>
														<button
															type="button"
															aria-label={`查看 ${m.name} 详情`}
															onClick={() =>
																setSelected({
																	manifest: m,
																	origin: originLabel,
																})
															}
															className={cn(
																`absolute inset-0 cursor-pointer rounded-2xl
																	focus-visible:outline-none`,
																FOCUS_RING
															)}
														/>
														<div className="flex items-start gap-3">
															<PluginIcon
																id={m.id}
																size="md"
																status={
																	hasUpdate
																		? 'warn'
																		: installed
																			? 'success'
																			: undefined
																}
															/>
															<div className="min-w-0 flex-1">
																<div className="flex items-center gap-2">
																	<h3
																		className="truncate text-sm font-semibold
																			text-neutral-900"
																	>
																		{m.name}
																	</h3>
																	{hasUpdate && <Tag tone="warn">可更新</Tag>}
																	{installed && !hasUpdate && (
																		<Tag tone="success">已安装</Tag>
																	)}
																</div>
																<p
																	className="mt-0.5 truncate text-[11px]
																		text-neutral-500"
																>
																	<span>{category}</span>
																	<span className="mx-1.5" aria-hidden="true">
																		·
																	</span>
																	<span className="font-mono">
																		v{details.version}
																	</span>
																</p>
															</div>
															<div
																className="relative z-10 flex shrink-0
																	items-center"
															>
																{hasUpdate ? (
																	<Button
																		size="sm"
																		variant="outline"
																		className="h-7 px-2.5 text-xs"
																		disabled={!inventory}
																		onClick={(e) => {
																			e.stopPropagation();
																			triggerAction();
																		}}
																	>
																		检查更新
																	</Button>
																) : installed ? (
																	<DropdownMenu>
																		<DropdownMenuTrigger asChild>
																			<Button
																				size="icon-sm"
																				variant="ghost"
																				aria-label={`${m.name} 操作`}
																				onClick={(e) => e.stopPropagation()}
																				className="text-neutral-500
																					hover:text-neutral-900"
																			>
																				<MoreHorizontal
																					className="h-4 w-4"
																					aria-hidden="true"
																				/>
																			</Button>
																		</DropdownMenuTrigger>
																		<DropdownMenuContent align="end">
																			<DropdownMenuItem
																				onSelect={() =>
																					setSelected({
																						manifest: m,
																						origin: originLabel,
																					})
																				}
																			>
																				查看详情
																			</DropdownMenuItem>
																			<DropdownMenuItem
																				onSelect={() =>
																					navigate('installed', installed.dir)
																				}
																			>
																				查看插件
																			</DropdownMenuItem>
																		</DropdownMenuContent>
																	</DropdownMenu>
																) : (
																	<Button
																		size="icon-sm"
																		variant="ghost"
																		aria-label="安装"
																		title="安装"
																		disabled={!inventory}
																		onClick={(e) => {
																			e.stopPropagation();
																			triggerAction();
																		}}
																		className="text-neutral-500
																			hover:text-neutral-900"
																	>
																		<Plus
																			className="h-4 w-4"
																			aria-hidden="true"
																		/>
																	</Button>
																)}
															</div>
														</div>

														<p
															className="line-clamp-2 min-h-[2.6em] text-xs
																leading-relaxed text-neutral-500"
														>
															{details.description || m.id}
														</p>

														<div
															className="border-hairline mt-auto flex
																items-center justify-between gap-2 border-t
																pt-2.5"
														>
															<CapabilityStats
																counts={{
																	commands: details.commands.length,
																	skills: details.skills.length,
																	agents: details.agents.length,
																	hooks: details.hooks.length,
																	tools: details.tools.length,
																	contexts: details.contexts.length,
																}}
															/>
															{details.commands[0] && (
																<span
																	className="shrink-0 font-mono text-[11px]
																		text-neutral-400"
																>
																	/{details.commands[0].name}
																</span>
															)}
														</div>
													</article>
												);
											})}
										</div>
									) : (
										<EmptyState
											icon={<Search className="h-4 w-4" />}
											title="没有匹配的插件"
											description="调整搜索词或切换筛选状态查看"
										/>
									)}
								</section>
							</div>
						) : null}
					</>
				)}
			</ManagementLayout>
			{openSource && (
				<SourceDialog
					onClose={() => setOpenSource(false)}
					onLoad={(url, rows) => {
						setOpenSource(false);
						setExternal({ url, rows });
						setSelected(undefined);
						setDiscoverScope('all');
						setQuery('');
						navigate('discover');
					}}
				/>
			)}
			{pending && (
				<InstallDialog
					{...pending}
					onClose={() => setPending(undefined)}
					onInstalled={() => {
						setPending(undefined);
						setSelected(undefined);
						reload();
						navigate('installed');
					}}
				/>
			)}
		</>
	);
}
