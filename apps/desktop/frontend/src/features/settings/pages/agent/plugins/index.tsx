// Plugins pane — the kernel's hook layer. A manifest counts as a plugin when
// it declares lifecycle hooks (`capabilities.hooks` — local commands the
// kernel runs on intercepted events) or has no `entry` at all. MCP is just a
// protocol bridge — a manifest's connection side lives on the connectors page
// (transport, reconnect, tools), its hooks live here.

import { SkeletonKvRows } from '@/components/ui/skeleton';
import { toast } from '@/lib/toast';
import { Fragment, useState } from 'react';
import { Plug, RefreshCw, Slash, Wrench, Zap } from '@keyline-icons/react';
import { cn } from '@/lib/utils';
import { Collapsible, CollapsibleContent } from '@/components/ui/collapsible';
import { Button } from '@/components/ui/button';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { DeleteButton } from '@/features/settings/components/delete-button';
import {
	reloadMcp,
	removeMcp,
	type AgentOverview,
	type PluginItem,
} from '@/lib/agent-ipc/sessions';
import {
	PluginGrant,
	pluginError,
	pluginStatus,
	usePluginRows,
} from '../shared/plugin-grant';
import { TooltipSimple } from '@/components/ui/tooltip';
import {
	Chip,
	ChipGroup,
	EmptyState,
	ItemDetail,
	ItemIcon,
	ItemRow,
	PaneToolbar,
	ScopeTabs,
	SearchBox,
	Tag,
	matchQuery,
} from '@/features/settings/pages/agent/shared/index';

type Scope = 'all' | 'global' | 'repo';

/* ============================ 插件 ============================ */

export function PluginsPane({
	ov,
	onReload,
}: {
	ov: AgentOverview | null;
	onReload: () => void;
}) {
	const [scope, setScope] = useState<Scope>('all');
	const [query, setQuery] = useState('');
	const { rows, refresh } = usePluginRows(ov?.plugins, onReload);
	/** Which card is expanded — reveals the hooks the plugin would run. */
	const [expanded, setExpanded] = useState<string | null>(null);
	const [reloading, setReloading] = useState(false);
	const reload = async (notify = true) => {
		setReloading(true);
		try {
			await reloadMcp();
			if (notify) toast.success('已重新加载');
			onReload();
		} catch (e) {
			toast.error('重新加载失败', { description: pluginError(e) });
		} finally {
			setReloading(false);
		}
	};

	const doDelete = async (plugin: PluginItem) => {
		try {
			await removeMcp(plugin);
			toast.success('已删除插件');
			void reload(false);
		} catch (e) {
			toast.error('删除失败', { description: pluginError(e) });
		}
	};

	/** Plugin = declares kernel hooks, or has no server entry at all. A bare
	 *  `entry` is just a bridge — it stays on the connectors page. */
	const isPlugin = (p: AgentOverview['plugins'][number]) => {
		const e = p.entry;
		const hasServer =
			typeof e === 'object' &&
			e !== null &&
			(p.kind === 'mcp' || !!e.command || !!e.url);
		return (p.hooks?.length ?? 0) > 0 || !hasServer;
	};

	const plugins = rows?.filter(isPlugin) ?? [];
	const counts: Record<Scope, number> = {
		all: plugins.length,
		global: plugins.filter((p) => !p.repoLocal).length,
		repo: plugins.filter((p) => p.repoLocal).length,
	};
	const filtered = plugins.filter(
		(p) =>
			(scope === 'all' || (scope === 'repo' ? p.repoLocal : !p.repoLocal)) &&
			matchQuery(query, p.id, p.name, p.dir)
	);

	return (
		<div className="flex flex-col gap-3">
			<PaneToolbar>
				<ScopeTabs
					value={scope}
					onChange={setScope}
					options={[
						{ value: 'all', label: '全部', count: ov ? counts.all : undefined },
						{
							value: 'global',
							label: '全局',
							count: ov ? counts.global : undefined,
						},
						{
							value: 'repo',
							label: '仓库内',
							count: ov ? counts.repo : undefined,
						},
					]}
				/>
				<SearchBox
					value={query}
					onChange={setQuery}
					placeholder="搜索名称或目录"
				/>
				<Button
					size="sm"
					variant="outline"
					className="h-7 shrink-0 gap-1.5 text-xs"
					disabled={reloading}
					onClick={() => void reload()}
				>
					<RefreshCw
						className={cn('h-3.5 w-3.5', reloading && 'animate-spin')}
						aria-hidden="true"
					/>
					重新加载
				</Button>
			</PaneToolbar>
			<KvList>
				<KvListContent>
					{!ov ? (
						<SkeletonKvRows rows={3} />
					) : filtered.length ? (
						filtered.map((p) => {
							const { enabled, pending } = pluginStatus(p);
							const hooks = p.hooks ?? [];
							const commands = p.commandList ?? [];
							return (
								<Collapsible
									key={p.dir}
									open={expanded === p.dir}
									onOpenChange={(v) => setExpanded(v ? p.dir : null)}
								>
									<ItemRow
										expanded={expanded === p.dir}
										icon={
											<ItemIcon
												status={
													pending
														? 'warn'
														: !enabled
															? 'idle'
															: p.error
																? 'danger'
																: 'success'
												}
											>
												<Plug className="h-4 w-4" />
											</ItemIcon>
										}
										title={p.name}
										tags={
											<>
												<Tag>{p.repoLocal ? '仓库内' : '全局'}</Tag>
												{p.kind && <Tag mono>{p.kind}</Tag>}
												{p.sandboxed && <Tag>沙箱</Tag>}
												{pending ? (
													<Tag tone="warn">待信任</Tag>
												) : !enabled && p.supported !== false ? (
													<Tag>已禁用</Tag>
												) : p.error || p.supported === false ? (
													<TooltipSimple content={pluginError(p.error)}>
														<span className="inline-flex">
															<Tag tone="danger">加载失败</Tag>
														</span>
													</TooltipSimple>
												) : null}
											</>
										}
										meta={p.dir}
										actions={
											<Fragment
												key={JSON.stringify([p.grantTarget, p.revision, p.id])}
											>
												<PluginGrant plugin={p} onReload={refresh} />
												<DeleteButton
													confirmationKey={p.epoch}
													busy={p.inUseElsewhere || p.oneShotInFlight}
													confirmTitle="删除插件"
													confirmDescription={`确定要删除插件「${p.id}」吗？其钩子与配置将被移除，此操作无法撤销。`}
													onConfirm={() => void doDelete(p)}
												/>
											</Fragment>
										}
									/>
									<CollapsibleContent>
										<ItemDetail>
											{hooks.length > 0 && (
												<ChipGroup label="钩子">
													{hooks.map((h, i) => (
														<TooltipSimple
															key={`${h.event}-${i}`}
															content={
																h.command
																	? [
																			h.command,
																			...(h.args ?? []).map((arg) =>
																				JSON.stringify(arg)
																			),
																		].join(' ')
																	: '钩子入口未通过校验'
															}
														>
															<span className="inline-flex">
																<Chip icon={<Zap className="h-3 w-3" />}>
																	{h.event}
																</Chip>
															</span>
														</TooltipSimple>
													))}
												</ChipGroup>
											)}
											{p.tools.length > 0 && (
												<ChipGroup label="工具">
													{p.tools.map((name) => (
														<Chip
															key={name}
															icon={<Wrench className="h-3 w-3" />}
														>
															{name}
														</Chip>
													))}
												</ChipGroup>
											)}
											{commands.length > 0 && (
												<ChipGroup label="命令">
													{commands.map((c) => (
														<TooltipSimple
															key={c.qualified}
															content={c.description || c.action}
														>
															<span className="inline-flex">
																<Chip icon={<Slash className="h-3 w-3" />}>
																	{c.name}
																</Chip>
															</span>
														</TooltipSimple>
													))}
												</ChipGroup>
											)}
											{!hooks.length && !p.tools.length && !commands.length && (
												<span className="text-[11px] text-neutral-500">
													该插件未声明钩子、工具或命令
												</span>
											)}
										</ItemDetail>
									</CollapsibleContent>
								</Collapsible>
							);
						})
					) : (
						<EmptyState
							icon={<Plug className="h-4 w-4" />}
							title={
								query.trim()
									? '没有匹配的插件'
									: scope === 'all'
										? '暂无插件'
										: scope === 'repo'
											? '仓库内暂无插件'
											: '全局暂无插件'
							}
							description={
								query.trim() || scope !== 'all'
									? '调整搜索词或切换范围查看'
									: '将插件放入插件目录后，点击「重新加载」'
							}
						/>
					)}
				</KvListContent>
			</KvList>
		</div>
	);
}
