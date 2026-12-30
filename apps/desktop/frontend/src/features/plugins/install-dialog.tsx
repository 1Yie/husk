import { useState } from 'react';
import {
	Bot,
	Check,
	Folder,
	Globe,
	Layers,
	ShieldCheck,
	Terminal,
	Sparkles,
	Wrench,
	Zap,
} from '@keyline-icons/react';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { Switch } from '@/components/ui/switch';
import { ItemIcon, Tag } from '@/features/settings/components';
import { FormDialog } from '@/features/settings/components/form-dialog';
import { pluginError } from '@/features/settings/pages/agent/shared/plugin-grant';
import { installPlugin, type PluginInventory } from '@/lib/agent-ipc/plugins';
import { FOCUS_RING } from '@/lib/theme';
import { toast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { inspectManifest, pluginCategory, type Manifest } from './catalog';
import { CapabilityStats, PluginIcon } from './plugin-visual';

export function InstallDialog({
	manifest,
	origin,
	inventory,
	onClose,
	onInstalled,
}: {
	manifest: Manifest;
	origin?: string;
	inventory: PluginInventory;
	onClose: () => void;
	onInstalled: () => void;
}) {
	const [repo, setRepo] = useState(
		() =>
			inventory.workspaceAvailable &&
			!!inventory.plugins.find((p) => p.id === manifest.id && p.package)
				?.repoLocal
	);
	const [keep, setKeep] = useState(true);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState('');
	const previous = inventory.plugins.find(
		(p) => p.id === manifest.id && !!p.repoLocal === repo
	);
	const conflict =
		previous &&
		(!previous.package ||
			!previous.dir.replaceAll('\\', '/').endsWith('/plugins/' + manifest.id));
	const blocked =
		conflict || previous?.inUseElsewhere || previous?.oneShotInFlight;
	const settings = manifest.settings;
	const existing = previous?.pluginSettings;
	const shared =
		settings &&
		typeof settings === 'object' &&
		!Array.isArray(settings) &&
		existing
			? Object.keys(settings).filter(
					(key) =>
						Object.hasOwn(existing, key) &&
						typeof (settings as Record<string, unknown>)[key] === 'string'
				)
			: [];
	const preview =
		keep && existing && shared.length
			? {
					...manifest,
					settings: {
						...(settings as object),
						...Object.fromEntries(shared.map((key) => [key, existing[key]])),
					},
				}
			: manifest;
	const details = inspectManifest(preview);
	const sourceLabel = origin ?? '本地文件';

	const contents: {
		key: string;
		icon: typeof Terminal;
		title: string;
		subtitle?: string;
		badge?: string;
	}[] = [
		...details.commands.map((cmd) => ({
			key: `cmd:${cmd.name}`,
			icon: Terminal,
			title: `/${manifest.id}:${cmd.name}`,
			subtitle: cmd.description || undefined,
			badge: '命令',
		})),
		...details.skills.map((skill) => ({
			key: `skill:${skill.name}`,
			icon: Sparkles,
			title: `$${skill.name}`,
			subtitle: skill.description || undefined,
			badge: '技能',
		})),
		...details.agents.map((agent) => ({
			key: `agent:${agent.name}`,
			icon: Bot,
			title: agent.name,
			subtitle: agent.description || undefined,
			badge: agent.readonly ? '只读子代理' : '子代理',
		})),
		...details.tools.map((tool) => ({
			key: `tool:${tool}`,
			icon: Wrench,
			title: tool,
			badge: '工具',
		})),
		...details.hooks.map((hook, i) => ({
			key: `hook:${hook.event}-${i}`,
			icon: Zap,
			title: hook.event,
			badge: '钩子',
		})),
		...details.contexts.map((ctx, i) => ({
			key: `ctx:${i}`,
			icon: Layers,
			title: ctx,
			badge: '上下文',
		})),
	];

	const submit = async () => {
		if (busy || blocked) return;
		setBusy(true);
		try {
			await installPlugin(preview, repo, inventory.grantTarget, previous);
			toast.success(previous ? '已更新插件' : '已安装插件');
			onInstalled();
		} catch (e) {
			setError(pluginError(e));
		} finally {
			setBusy(false);
		}
	};

	return (
		<FormDialog
			open
			title={previous ? '更新插件' : '安装插件'}
			submitLabel={previous ? '确认更新' : '安装'}
			busyLabel="正在写入…"
			busy={busy}
			disabled={!!blocked}
			onOpenChange={(open) => {
				if (!open && !busy) onClose();
			}}
			onSubmit={() => void submit()}
		>
			<div className="flex min-w-0 flex-col gap-4 text-xs text-neutral-600">
				{/* Plugin identity card */}
				<KvList>
					<div className="flex items-start gap-3.5 p-4">
						<PluginIcon id={manifest.id} size="md" />
						<div className="flex min-w-0 flex-1 flex-col gap-1">
							<div className="flex flex-wrap items-center gap-2">
								<strong
									className="text-[15px] leading-tight font-semibold
										text-neutral-900"
								>
									{manifest.name}
								</strong>
								<Tag mono>
									{previous && !conflict
										? `v${previous.version} → v${details.version}`
										: `v${details.version}`}
								</Tag>
							</div>
							<div
								className="flex flex-wrap items-center gap-1.5 text-[11px]
									text-neutral-500"
							>
								<span>{pluginCategory(manifest.id)}</span>
								<span aria-hidden="true">·</span>
								<span className="font-mono">{manifest.id}</span>
							</div>
							{details.description && (
								<p
									className="mt-1 line-clamp-2 text-xs leading-relaxed
										text-neutral-500"
								>
									{details.description}
								</p>
							)}
						</div>
					</div>
					<div
						className="border-hairline flex flex-wrap items-center
							justify-between gap-2 border-t bg-[var(--husk-subtle-surface)]
							px-4 py-2.5"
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
						<span
							className="max-w-full truncate text-[11px] text-neutral-500"
							title={sourceLabel}
						>
							来源：{sourceLabel}
						</span>
					</div>
				</KvList>

				{/* Scope selection cards */}
				<div className="flex flex-col gap-2">
					<span className="text-xs font-medium text-neutral-700">安装位置</span>
					{inventory.workspaceAvailable ? (
						<div
							role="radiogroup"
							aria-label="安装位置"
							className="grid grid-cols-2 gap-2.5"
						>
							<ScopeCard
								selected={!repo}
								disabled={busy}
								icon={Globe}
								title="全局"
								description="所有项目可用"
								onSelect={() => {
									setRepo(false);
									setError('');
								}}
							/>
							<ScopeCard
								selected={repo}
								disabled={busy}
								icon={Folder}
								title="当前仓库"
								description="随仓库保存"
								onSelect={() => {
									setRepo(true);
									setError('');
								}}
							/>
						</div>
					) : (
						<KvList>
							<div
								className="flex items-center justify-between gap-3 px-4 py-3
									text-xs"
							>
								<div className="flex items-center gap-2.5">
									<ItemIcon
										className="border-hairline mt-0 h-7 w-7 rounded-lg border
											bg-[var(--husk-panel)]"
									>
										<Globe className="h-3.5 w-3.5" aria-hidden="true" />
									</ItemIcon>
									<span className="font-medium text-neutral-900">全局</span>
								</div>
								<span className="text-[11px] text-neutral-400">
									未打开工作区
								</span>
							</div>
						</KvList>
					)}
				</div>

				{/* Human-readable capability contents */}
				{contents.length > 0 && (
					<div className="flex flex-col gap-2">
						<div className="flex items-baseline gap-1.5">
							<span className="text-xs font-medium text-neutral-700">
								包含内容
							</span>
							<span className="text-[11px] text-neutral-400 tabular-nums">
								{contents.length}
							</span>
						</div>
						<KvList>
							<KvListContent className="max-h-44 overflow-y-auto">
								{contents.map(({ key, icon: Icon, title, subtitle, badge }) => (
									<div
										key={key}
										className="flex items-center gap-3 px-3.5 py-2.5"
									>
										<ItemIcon
											className="border-hairline mt-0 h-7 w-7 rounded-lg border
												bg-[var(--husk-panel)]"
										>
											<Icon className="h-3.5 w-3.5" aria-hidden="true" />
										</ItemIcon>
										<div className="min-w-0 flex-1">
											<div className="flex items-center gap-1.5">
												<span
													className="truncate font-mono text-xs font-medium
														text-neutral-900"
												>
													{title}
												</span>
											</div>
											{subtitle && (
												<p
													className="mt-0.5 truncate text-[11px]
														text-neutral-500"
												>
													{subtitle}
												</p>
											)}
										</div>
										{badge && <Tag>{badge}</Tag>}
									</div>
								))}
							</KvListContent>
						</KvList>
					</div>
				)}

				{/* Retained settings on update */}
				{!!shared.length && !conflict && (
					<KvList>
						<KvListContent>
							<div className="flex items-center justify-between gap-3 px-4 py-3">
								<div className="min-w-0">
									<div className="text-xs font-medium text-neutral-900">
										保留当前配置
									</div>
									<div className="mt-0.5 text-[11px] text-neutral-500">
										更新后继续使用同名配置项的现有值
									</div>
								</div>
								<Switch
									checked={keep}
									disabled={busy}
									aria-label="保留同名配置项的当前值"
									onCheckedChange={setKeep}
								/>
							</div>
							{keep &&
								existing &&
								shared.map((key) => (
									<div
										key={key}
										className="flex items-center justify-between gap-4
											bg-[var(--husk-subtle-surface)] px-4 py-2 text-xs"
									>
										<span className="font-mono text-neutral-500">{key}</span>
										<span className="truncate text-neutral-900">
											{existing[key]}
										</span>
									</div>
								))}
						</KvListContent>
					</KvList>
				)}

				{/* Concise security note */}
				<div
					className="flex items-start gap-2 rounded-xl
						bg-[var(--husk-subtle-surface)] px-3.5 py-2.5 text-[11px]
						leading-relaxed text-neutral-500"
				>
					<ShieldCheck
						className="mt-0.5 h-3.5 w-3.5 shrink-0 text-neutral-400"
						aria-hidden="true"
					/>
					<p>
						{manifest.files
							? '技能与子代理定义内嵌在插件包中。'
							: '仅写入清单文件，外部脚本和模块需已存在。'}
						启用时单独授权。
						{repo ? '写入仓库时请勿包含凭据。' : ''}
						{previous && !conflict
							? '将替换原清单，内容变更后需要重新授权。'
							: ''}
					</p>
				</div>

				{(blocked || error) && (
					<p role="alert" className="text-xs text-red-600">
						{conflict
							? '同名配置来自其他目录，请更换插件 ID。'
							: blocked
								? '插件正在使用，请先撤销临时授权。'
								: error}
					</p>
				)}
			</div>
		</FormDialog>
	);
}

function ScopeCard({
	selected,
	disabled,
	icon: Icon,
	title,
	description,
	onSelect,
}: {
	selected: boolean;
	disabled?: boolean;
	icon: typeof Globe;
	title: string;
	description: string;
	onSelect: () => void;
}) {
	return (
		<button
			type="button"
			role="radio"
			aria-checked={selected}
			disabled={disabled}
			onClick={onSelect}
			className={cn(
				`flex cursor-pointer items-center gap-2.5 rounded-xl border p-3
				text-left transition-colors disabled:cursor-default disabled:opacity-50`,
				selected
					? 'border-neutral-300 bg-[var(--husk-subtle-surface)] shadow-2xs'
					: 'border-hairline bg-card hover:border-neutral-300',
				FOCUS_RING
			)}
		>
			<ItemIcon
				className="border-hairline mt-0 h-8 w-8 rounded-lg border
					bg-[var(--husk-panel)]"
			>
				<Icon className="h-3.5 w-3.5" aria-hidden="true" />
			</ItemIcon>
			<div className="min-w-0 flex-1">
				<div className="text-xs font-medium text-neutral-900">{title}</div>
				<div className="mt-0.5 truncate text-[11px] text-neutral-500">
					{description}
				</div>
			</div>
			<span
				aria-hidden="true"
				className={cn(
					`flex h-4 w-4 shrink-0 items-center justify-center rounded-full border
					transition-colors`,
					selected
						? 'border-neutral-900 bg-neutral-900 text-neutral-50'
						: 'border-neutral-300'
				)}
			>
				{selected && <Check className="h-2.5 w-2.5" strokeWidth={2.5} />}
			</span>
		</button>
	);
}
