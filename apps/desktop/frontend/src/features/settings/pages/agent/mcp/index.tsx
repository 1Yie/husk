// Connectors pane — the protocol bridges: every manifest that declares an `entry`
// (a server to connect to), their connection state, plus add / edit / delete
// and an explicit reconnect. Host-side capabilities (hooks) are plugins —
// they live on the 插件 page.

import { SkeletonKvRows } from '@/components/ui/skeleton';
import { toast } from '@/lib/toast';
import { Fragment, useState } from 'react';
import {
	Plus,
	RefreshCw,
	Server,
	SquarePen,
	Wrench,
} from '@keyline-icons/react';
import { cn } from '@/lib/utils';
import { Collapsible, CollapsibleContent } from '@/components/ui/collapsible';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SettingSelect } from '@/features/settings/components/index';
import { DeleteButton } from '@/features/settings/components/delete-button';
import { FormDialog } from '@/features/settings/components/form-dialog';
import {
	addMcp,
	probeMcp,
	reloadMcp,
	removeMcp,
	type AgentOverview,
	type PluginItem,
} from '@/lib/agent-ipc/sessions';

/** `entry` is a raw manifest blob — a wasm manifest stores a bare string
 *  (the .wasm filename), only server bridges are objects. */
const entryObj = (p: PluginItem) =>
	p.entry && typeof p.entry === 'object' ? p.entry : null;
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
	Field,
	ItemDetail,
	ItemIcon,
	ItemRow,
	PaneToolbar,
	ScopeTabs,
	SearchBox,
	Tag,
	matchQuery,
} from '@/features/settings/pages/agent/shared/index';

type Transport = 'all' | 'stdio' | 'http';

function ReconnectButton({
	plugin,
	onReload,
}: {
	plugin: PluginItem;
	onReload: () => void;
}) {
	const [reconnecting, setReconnecting] = useState(false);
	const reconnect = async () => {
		setReconnecting(true);
		try {
			const r = await probeMcp(plugin);
			onReload();
			if (r.ok) toast.success(`已重连 ${plugin.id}`);
			else
				toast.error('连接失败', {
					description: pluginError(r.error, 'connect'),
				});
		} catch (e) {
			toast.error('连接失败', { description: pluginError(e, 'connect') });
		} finally {
			setReconnecting(false);
		}
	};

	return (
		<TooltipSimple content="重连">
			<Button
				variant="ghost"
				size="icon"
				className="h-6 w-6"
				aria-label="重连"
				disabled={reconnecting}
				onClick={() => void reconnect()}
			>
				<RefreshCw
					className={cn('h-3.5 w-3.5', reconnecting && 'animate-spin')}
				/>
			</Button>
		</TooltipSimple>
	);
}

/* ============================ MCP ============================ */

export function McpPane({
	ov,
	onReload,
}: {
	ov: AgentOverview | null;
	onReload: () => void;
}) {
	const [filter, setFilter] = useState<Transport>('all');
	const [query, setQuery] = useState('');
	const { rows, refresh } = usePluginRows(ov?.plugins, onReload);
	const [open, setOpen] = useState(false);
	// Freeze the version the form actually displays, even if another
	// window edits the same manifest while this dialog stays open.
	const [editSource, setEditSource] = useState<PluginItem | null>(null);
	const [target, setTarget] = useState<string>();
	/** Which card is expanded — clicking a row reveals the tools it serves. */
	const [expanded, setExpanded] = useState<string | null>(null);
	const [id, setId] = useState('');
	const [name, setName] = useState('');
	const [transport, setTransport] = useState<'stdio' | 'http'>('stdio');
	const [command, setCommand] = useState('');
	const [args, setArgs] = useState('');
	const [url, setUrl] = useState('');
	const [headers, setHeaders] = useState('');
	const [busy, setBusy] = useState(false);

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

	/** Prefill the dialog from the stored manifest and remember which plugin is
	 *  being edited (its id is the directory name, so it cannot change). */
	const startEdit = (p: PluginItem) => {
		const http = !!entryObj(p)?.url;
		setEditSource(p);
		setTarget(p.grantTarget);
		setId(p.id);
		setName(p.name);
		setTransport(http ? 'http' : 'stdio');
		setUrl(entryObj(p)?.url ?? '');
		setCommand(p.editEntry?.command ?? entryObj(p)?.command ?? '');
		setArgs(JSON.stringify(p.editEntry?.args ?? entryObj(p)?.args ?? []));
		setHeaders(
			Object.entries(entryObj(p)?.headers ?? {})
				.map(([k, v]) => `${k}: ${v}`)
				.join('\n')
		);
		setOpen(true);
	};

	const doDelete = async (plugin: PluginItem) => {
		try {
			await removeMcp(plugin);
			toast.success('已删除连接器');
			void reload(false);
		} catch (e) {
			toast.error('删除失败', { description: pluginError(e) });
		}
	};

	const submit = async () => {
		const isHttp = transport === 'http';
		if (!id.trim() || (!isHttp && !command.trim()) || (isHttp && !url.trim()))
			return;
		setBusy(true);
		try {
			const hdrs: Record<string, string> = Object.create(null);
			if (isHttp && headers.trim()) {
				for (const line of headers.split('\n')) {
					const i = line.indexOf(':');
					if (!line.trim()) continue;
					if (i < 1 || !line.slice(0, i).trim()) {
						toast.error('请求头请按每行「名称: 值」填写');
						return;
					}
					hdrs[line.slice(0, i).trim()] = line.slice(i + 1).trim();
				}
			}
			let argv: string[] = [];
			if (!isHttp && args.trim()) {
				try {
					argv = JSON.parse(args);
					if (
						!Array.isArray(argv) ||
						!argv.every((arg) => typeof arg === 'string')
					)
						throw new Error();
				} catch {
					toast.error('参数请填写 JSON 字符串数组');
					return;
				}
			}
			await addMcp({
				id: id.trim(),
				grantTarget: target,
				...(editSource
					? {
							source: editSource.dir,
							revision: editSource.revision,
							epoch: editSource.epoch,
						}
					: {}),
				name: name.trim() || id.trim(),
				transport,
				command: isHttp ? undefined : command.trim(),
				args: isHttp ? undefined : argv,
				url: isHttp ? url.trim() : undefined,
				headers: isHttp && Object.keys(hdrs).length ? hdrs : undefined,
			});
			toast.success(editSource ? '已更新连接器' : '已添加连接器');
			setOpen(false);
			setEditSource(null);
			setId('');
			setName('');
			setCommand('');
			setArgs('');
			setUrl('');
			setHeaders('');
			void reload(false);
		} catch (e) {
			toast.error(editSource ? '保存失败' : '添加失败', {
				description: pluginError(e),
			});
		} finally {
			setBusy(false);
		}
	};

	const servers =
		rows?.filter(
			(p) => p.kind === 'mcp' || entryObj(p)?.command || entryObj(p)?.url
		) ?? [];
	const isHttp = (p: PluginItem) => !!entryObj(p)?.url;
	const counts: Record<Transport, number> = {
		all: servers.length,
		stdio: servers.filter((p) => !isHttp(p)).length,
		http: servers.filter(isHttp).length,
	};
	const endpoint = (p: PluginItem) =>
		entryObj(p)?.url ??
		`${entryObj(p)?.command ?? ''} ${(entryObj(p)?.args ?? []).join(' ')}`.trim();
	const filtered = servers.filter(
		(p) =>
			(filter === 'all' || (filter === 'http') === isHttp(p)) &&
			matchQuery(query, p.id, p.name, endpoint(p))
	);

	const startCreate = () => {
		setTarget(ov?.grantTarget);
		setEditSource(null);
		setId('');
		setName('');
		setCommand('');
		setArgs('');
		setUrl('');
		setHeaders('');
		setTransport(filter === 'http' ? 'http' : 'stdio');
		setOpen(true);
	};

	return (
		<div className="flex flex-col gap-3">
			<PaneToolbar>
				<ScopeTabs
					value={filter}
					onChange={setFilter}
					options={[
						{ value: 'all', label: '全部', count: ov ? counts.all : undefined },
						{
							value: 'stdio',
							label: 'stdio',
							count: ov ? counts.stdio : undefined,
						},
						{
							value: 'http',
							label: 'HTTP',
							count: ov ? counts.http : undefined,
						},
					]}
				/>
				<SearchBox
					value={query}
					onChange={setQuery}
					placeholder="搜索名称、命令或 URL"
				/>
				<TooltipSimple content="重新读取连接器配置">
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
				</TooltipSimple>
				<Button
					size="sm"
					variant="outline"
					className="h-7 shrink-0 gap-1.5 text-xs"
					onClick={startCreate}
				>
					<Plus className="h-3.5 w-3.5" aria-hidden="true" /> 添加
				</Button>
			</PaneToolbar>
			<KvList>
				<KvListContent>
					{!ov ? (
						<SkeletonKvRows rows={2} />
					) : filtered.length ? (
						filtered.map((p) => {
							const live = {
								ok: p.connected,
								version: p.serverVersion ?? '',
								tools: p.tools ?? [],
								error: p.error ?? '',
							};
							const { enabled, pending } = pluginStatus(p);
							const canReconnect =
								(p.trusted || p.scope === 'workspace') &&
								p.supported !== false &&
								!p.inUseElsewhere &&
								!p.oneShotInFlight &&
								!(live.ok && live.tools.length);
							const error =
								live.error &&
								(enabled || p.supported === false) &&
								!live.ok &&
								!p.inUseElsewhere &&
								!p.oneShotInFlight
									? pluginError(live.error, 'connect')
									: null;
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
															: live.ok
																? 'success'
																: 'danger'
												}
											>
												<Server className="h-4 w-4" />
											</ItemIcon>
										}
										title={p.name}
										tags={
											<>
												<Tag mono>{isHttp(p) ? 'http' : 'stdio'}</Tag>
												{live.version && <Tag mono>v{live.version}</Tag>}
												{p.repoLocal && <Tag>仓库内</Tag>}
												{pending ? (
													<Tag tone="warn">待信任</Tag>
												) : !enabled ? (
													<Tag>已禁用</Tag>
												) : p.oneShotInFlight ? null : live.ok ? (
													<Tag tone="success" className="tabular-nums">
														{live.tools.length} 工具
													</Tag>
												) : (
													<Tag tone="danger">未连接</Tag>
												)}
											</>
										}
										description={
											error ? (
												<span className="text-red-500" title={error}>
													{error}
												</span>
											) : undefined
										}
										meta={endpoint(p)}
										actions={
											<Fragment
												key={JSON.stringify([p.grantTarget, p.revision, p.id])}
											>
												{canReconnect && (
													<ReconnectButton plugin={p} onReload={onReload} />
												)}
												<PluginGrant plugin={p} onReload={refresh} />
												<TooltipSimple content="编辑">
													<Button
														variant="ghost"
														size="icon"
														className="h-6 w-6"
														aria-label="编辑"
														disabled={p.inUseElsewhere || p.oneShotInFlight}
														onClick={() => startEdit(p)}
													>
														<SquarePen className="h-3.5 w-3.5" />
													</Button>
												</TooltipSimple>
												<DeleteButton
													confirmationKey={p.epoch}
													busy={p.inUseElsewhere || p.oneShotInFlight}
													confirmTitle="删除连接器"
													confirmDescription={`确定要删除「${p.id}」吗？其配置将被移除，此操作无法撤销。`}
													onConfirm={() => void doDelete(p)}
												/>
											</Fragment>
										}
									/>
									<CollapsibleContent>
										<ItemDetail>
											{live.tools.length ? (
												<ChipGroup label="工具">
													{live.tools.map((tool) => (
														<Chip
															key={tool}
															icon={<Wrench className="h-3 w-3" />}
														>
															{tool}
														</Chip>
													))}
												</ChipGroup>
											) : (
												<span className="text-[11px] text-neutral-500">
													{live.ok
														? '该服务没有提供工具'
														: canReconnect
															? '尚未连接，点右侧重连'
															: '尚未连接'}
												</span>
											)}
										</ItemDetail>
									</CollapsibleContent>
								</Collapsible>
							);
						})
					) : (
						<EmptyState
							icon={<Server className="h-4 w-4" />}
							title={
								query.trim() || filter !== 'all'
									? '没有匹配的连接器'
									: '暂无连接器'
							}
							description={
								query.trim() || filter !== 'all'
									? '调整搜索词或切换传输类型查看'
									: '接入本地进程或远程端点，把外部工具提供给模型'
							}
							action={
								!query.trim() &&
								filter === 'all' && (
									<Button
										size="sm"
										variant="outline"
										className="h-7 gap-1 text-xs"
										onClick={startCreate}
									>
										<Plus className="h-3.5 w-3.5" /> 添加连接器
									</Button>
								)
							}
						/>
					)}
				</KvListContent>
			</KvList>

			<FormDialog
				open={open}
				onOpenChange={(v: boolean) => {
					setOpen(v);
					if (!v) setEditSource(null);
				}}
				title={editSource ? '编辑连接器' : '添加连接器'}
				width="sm"
				submitLabel={editSource ? '保存' : '添加'}
				busy={busy}
				disabled={
					!id.trim() || (transport === 'stdio' ? !command.trim() : !url.trim())
				}
				onSubmit={() => void submit()}
			>
				<div className="flex flex-col gap-3 py-1">
					<div className="grid grid-cols-2 gap-3">
						<Field label="ID（小写 slug）">
							<Input
								value={id}
								onChange={(e) => setId(e.target.value)}
								placeholder="my-server"
								disabled={!!editSource}
								className="h-8 font-mono text-xs"
							/>
						</Field>
						<Field label="显示名">
							<Input
								value={name}
								onChange={(e) => setName(e.target.value)}
								placeholder="默认同 ID"
								className="h-8 text-xs"
							/>
						</Field>
					</div>
					<Field label="传输">
						<SettingSelect
							value={transport}
							onChange={(v) => setTransport(v as 'stdio' | 'http')}
							options={[
								{ value: 'stdio', label: 'stdio（本地进程）' },
								{ value: 'http', label: 'HTTP(S)（远程端点）' },
							]}
						/>
					</Field>
					{transport === 'stdio' ? (
						<>
							<Field label="命令">
								<Input
									value={command}
									onChange={(e) => setCommand(e.target.value)}
									placeholder="npx / uvx / node …"
									className="h-8 font-mono text-xs"
								/>
							</Field>
							<Field label="参数（JSON 字符串数组）">
								<Input
									value={args}
									onChange={(e) => setArgs(e.target.value)}
									placeholder='["-y", "@modelcontextprotocol/server-xxx"]'
									className="h-8 font-mono text-xs"
								/>
							</Field>
						</>
					) : (
						<>
							<Field label="端点 URL">
								<Input
									value={url}
									onChange={(e) => setUrl(e.target.value)}
									placeholder="https://mcp.example.com/mcp"
									className="h-8 font-mono text-xs"
								/>
							</Field>
							<Field label="请求头（每行一个 Key: value，可选）">
								<Textarea
									value={headers}
									onChange={(e) => setHeaders(e.target.value)}
									rows={3}
									placeholder={'Authorization: Bearer …\nX-Tenant: acme'}
									className="font-mono text-[12px] leading-relaxed"
								/>
							</Field>
						</>
					)}
				</div>
			</FormDialog>
		</div>
	);
}
