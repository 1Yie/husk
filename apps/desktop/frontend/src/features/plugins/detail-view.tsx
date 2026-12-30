import { useState } from 'react';
import {
	ArrowLeft,
	ArrowUpRight,
	Bot,
	Check,
	Copy,
	Globe,
	Layers,
	Plus,
	Terminal,
	Sparkles,
	Wrench,
	Zap,
} from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { TooltipSimple } from '@/components/ui/tooltip';
import {
	Chip,
	ChipGroup,
	ItemIcon,
	SettingsSection,
	Tag,
} from '@/features/settings/components';
import type { PluginItem } from '@/lib/agent-ipc/sessions';
import { FOCUS_RING } from '@/lib/theme';
import { toast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { inspectManifest, pluginCategory, type Manifest } from './catalog';
import { CapabilityStats, PluginIcon } from './plugin-visual';
import { PluginSettings } from './settings-dialog';

function useCopyFlag() {
	const [copiedKey, setCopiedKey] = useState<string | null>(null);
	const copy = async (key: string, text: string) => {
		try {
			await navigator.clipboard.writeText(text);
			setCopiedKey(key);
			window.setTimeout(
				() => setCopiedKey((cur) => (cur === key ? null : cur)),
				1500
			);
		} catch {
			toast.error('复制失败');
		}
	};
	return { copiedKey, copy };
}

export function PluginDetailView({
	manifest,
	installed,
	origin,
	backLabel,
	actionLabel,
	actionDisabled,
	onBack,
	onAction,
	onReload,
}: {
	manifest?: Manifest;
	installed?: PluginItem;
	origin: string;
	backLabel: string;
	actionLabel: string;
	actionDisabled?: boolean;
	onBack: () => void;
	onAction: () => void;
	onReload?: () => void;
}) {
	const [brokenImage, setBrokenImage] = useState<string>();
	const { copiedKey, copy } = useCopyFlag();
	const details = manifest ? inspectManifest(manifest) : undefined;
	const id = manifest?.id ?? installed?.id ?? '';
	const name = manifest?.name ?? installed?.name ?? id;
	const version = details?.version ?? installed?.version ?? '1.0.0';
	const description = details?.description || '';
	const overview = details?.overview || description;
	const category = pluginCategory(id);
	const imageUrl =
		details?.image && details.image !== brokenImage ? details.image : undefined;

	const commands = details?.commands.length
		? details.commands.map((c) => ({
				name: c.name,
				qualified: `${id}:${c.name}`,
				description: c.description,
				action: c.action,
			}))
		: (installed?.commandList ?? []);
	const skills = details?.skills.length
		? details.skills
		: (installed?.pluginSkills ?? []).map((s) => ({
				name: s,
				path: `skills/${s}/SKILL.md`,
				description: '',
				body: '',
			}));
	const agents = details?.agents.length
		? details.agents
		: (installed?.pluginAgents ?? []).map((a) => ({
				name: a,
				path: `agents/${a}.md`,
				description: '',
				readonly: undefined as boolean | undefined,
				body: '',
			}));
	const hooks = details?.hooks.length
		? details.hooks
		: (installed?.hooks ?? []);
	const tools = details?.tools.length
		? details.tools
		: (installed?.tools ?? []);
	const contexts = details?.contexts.length
		? details.contexts
		: (installed?.providers ?? []);
	const contextCount = contexts.length || installed?.contexts || 0;
	const settingsEntries = installed?.pluginSettings
		? Object.entries(installed.pluginSettings).map(([key, value]) => ({
				key,
				value,
			}))
		: (details?.settings ?? []);

	const counts = {
		commands: commands.length,
		skills: skills.length,
		agents: agents.length,
		hooks: hooks.length,
		tools: tools.length,
		contexts: contextCount,
	};
	const hasCounts = Object.values(counts).some((n) => n > 0);

	const isPrimary = !installed || actionLabel === '检查更新';
	const hasDistinctOverview = !!overview && overview !== description;
	const subtitle = [
		details?.author ?? origin,
		hasDistinctOverview ? description : category,
	]
		.filter(Boolean)
		.join(' · ');

	return (
		<div className="flex flex-col gap-6">
			<div>
				<Button
					variant="ghost"
					size="sm"
					onClick={onBack}
					className="-ml-2 h-7 gap-1.5 px-2 text-xs text-neutral-500"
				>
					<ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
					{backLabel}
				</Button>
			</div>

			{/* Husk KvList hero card (matching AboutSettings grammar) */}
			<KvList>
				<div className="flex flex-wrap items-center gap-4 p-5 sm:p-6">
					<PluginIcon
						id={id}
						size="lg"
						status={
							installed ? (installed.enabled ? 'success' : 'idle') : undefined
						}
					/>
					<div className="flex min-w-0 flex-1 flex-col gap-1.5">
						<div className="flex flex-wrap items-center gap-2">
							<h2
								className="text-xl font-semibold tracking-tight
									text-neutral-900"
							>
								{name}
							</h2>
							<Tag mono>v{version}</Tag>
							{installed && (
								<Tag tone={installed.enabled ? 'success' : 'neutral'}>
									{installed.enabled ? '已启用' : '已安装'}
								</Tag>
							)}
						</div>
						{subtitle && (
							<p className="truncate text-xs text-neutral-500" title={subtitle}>
								{subtitle}
							</p>
						)}
					</div>
					<div className="flex shrink-0 items-center gap-2">
						{installed &&
							!!Object.keys(installed.pluginSettings ?? {}).length &&
							onReload && (
								<PluginSettings plugin={installed} onReload={onReload} />
							)}
						<Button
							size="sm"
							variant={isPrimary ? 'default' : 'outline'}
							className="h-7 gap-1.5 px-3.5 text-xs"
							disabled={actionDisabled}
							onClick={onAction}
						>
							{!installed && (
								<Plus className="h-3.5 w-3.5" aria-hidden="true" />
							)}
							{actionLabel}
						</Button>
					</div>
				</div>
				{(hasCounts || details?.homepage || settingsEntries.length > 0) && (
					<div
						className="border-hairline flex flex-wrap items-center
							justify-between gap-3 border-t bg-[var(--husk-subtle-surface)]
							px-5 py-3 sm:px-6"
					>
						<div className="flex flex-wrap items-center gap-x-3 gap-y-1">
							<CapabilityStats counts={counts} />
							{settingsEntries.length > 0 && (
								<span className="text-[11px] text-neutral-500 tabular-nums">
									{settingsEntries.length} 配置项
								</span>
							)}
						</div>
						{details?.homepage && (
							<a
								href={details.homepage}
								target="_blank"
								rel="noreferrer"
								className={cn(
									`inline-flex items-center gap-1 rounded-md text-[11px]
									font-medium text-neutral-600 transition-colors
									hover:text-neutral-900`,
									FOCUS_RING
								)}
							>
								访问主页
								<ArrowUpRight className="h-3 w-3" aria-hidden="true" />
							</a>
						)}
					</div>
				)}
			</KvList>

			{/* Optional preview image: shown only when manifest provides valid HTTPS URL */}
			{imageUrl && (
				<div
					className="border-hairline overflow-hidden rounded-2xl border
						bg-[var(--husk-subtle-surface)] shadow-2xs"
				>
					<img
						src={imageUrl}
						alt={`${name} 预览图`}
						referrerPolicy="no-referrer"
						onError={() => setBrokenImage(imageUrl)}
						className="max-h-72 w-full object-cover"
					/>
				</div>
			)}

			{overview && (
				<p className="text-[13px] leading-relaxed text-neutral-700">
					{overview}
				</p>
			)}

			{commands.length > 0 && (
				<SettingsSection
					title={
						<span className="inline-flex items-baseline gap-2">
							<span>快捷命令</span>
							<span
								className="text-xs font-normal text-neutral-400 tabular-nums"
							>
								{commands.length}
							</span>
						</span>
					}
				>
					<KvList>
						<KvListContent>
							{commands.map((cmd) => {
								const cmdText = `/${cmd.qualified}`;
								const isCopied = copiedKey === `cmd:${cmd.qualified}`;
								return (
									<div
										key={cmd.qualified}
										className="flex items-start gap-3.5 px-5 py-4"
									>
										<ItemIcon
											className="border-hairline mt-0.5 h-8 w-8 rounded-lg
												border bg-[var(--husk-panel)]"
										>
											<Terminal className="h-3.5 w-3.5" aria-hidden="true" />
										</ItemIcon>
										<div className="flex min-w-0 flex-1 flex-col gap-2">
											<div className="flex items-center justify-between gap-2">
												<code
													className="font-mono text-xs font-medium
														text-neutral-900"
												>
													{cmdText}
												</code>
												<TooltipSimple
													content={isCopied ? '已复制' : '复制命令'}
												>
													<Button
														variant="ghost"
														size="icon-sm"
														aria-label={`复制 ${cmdText}`}
														onClick={() =>
															void copy(`cmd:${cmd.qualified}`, cmdText)
														}
														className="h-6 w-6 text-neutral-400
															hover:text-neutral-900"
													>
														{isCopied ? (
															<Check className="h-3 w-3" aria-hidden="true" />
														) : (
															<Copy className="h-3 w-3" aria-hidden="true" />
														)}
													</Button>
												</TooltipSimple>
											</div>
											{cmd.description && (
												<p className="text-xs leading-relaxed text-neutral-500">
													{cmd.description}
												</p>
											)}
											{cmd.action && (
												<div
													className="border-hairline overflow-hidden rounded-xl
														border bg-[var(--husk-subtle-surface)]"
												>
													<div
														className="border-hairline flex items-center
															justify-between border-b px-3 py-1.5"
													>
														<span
															className="text-[10px] font-medium
																text-neutral-400"
														>
															执行指令
														</span>
													</div>
													<pre
														className="max-h-40 overflow-auto px-3 py-2.5
															font-mono text-[11px] leading-relaxed
															whitespace-pre-wrap text-neutral-600"
													>
														{cmd.action.replace(/^prompt:/, '')}
													</pre>
												</div>
											)}
										</div>
									</div>
								);
							})}
						</KvListContent>
					</KvList>
				</SettingsSection>
			)}

			{skills.length > 0 && (
				<SettingsSection
					title={
						<span className="inline-flex items-baseline gap-2">
							<span>内嵌技能</span>
							<span
								className="text-xs font-normal text-neutral-400 tabular-nums"
							>
								{skills.length}
							</span>
						</span>
					}
				>
					<KvList>
						<KvListContent>
							{skills.map((skill) => (
								<div
									key={skill.name}
									className="flex items-start gap-3.5 px-5 py-4"
								>
									<ItemIcon
										className="border-hairline mt-0.5 h-8 w-8 rounded-lg border
											bg-[var(--husk-panel)]"
									>
										<Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
									</ItemIcon>
									<div className="flex min-w-0 flex-1 flex-col gap-1.5">
										<div className="flex flex-wrap items-center gap-2">
											<span
												className="font-mono text-xs font-medium
													text-neutral-900"
											>
												${skill.name}
											</span>
											<Tag mono>{skill.path}</Tag>
										</div>
										{skill.description && (
											<p className="text-xs leading-relaxed text-neutral-500">
												{skill.description}
											</p>
										)}
										{skill.body && (
											<p
												className="border-hairline mt-1 rounded-xl border
													bg-[var(--husk-subtle-surface)] px-3 py-2.5 text-xs
													leading-relaxed whitespace-pre-wrap text-neutral-600"
											>
												{skill.body}
											</p>
										)}
									</div>
								</div>
							))}
						</KvListContent>
					</KvList>
				</SettingsSection>
			)}

			{agents.length > 0 && (
				<SettingsSection
					title={
						<span className="inline-flex items-baseline gap-2">
							<span>内嵌子代理</span>
							<span
								className="text-xs font-normal text-neutral-400 tabular-nums"
							>
								{agents.length}
							</span>
						</span>
					}
				>
					<KvList>
						<KvListContent>
							{agents.map((agent) => (
								<div
									key={agent.name}
									className="flex items-start gap-3.5 px-5 py-4"
								>
									<ItemIcon
										className="border-hairline mt-0.5 h-8 w-8 rounded-lg border
											bg-[var(--husk-panel)]"
									>
										<Bot className="h-3.5 w-3.5" aria-hidden="true" />
									</ItemIcon>
									<div className="flex min-w-0 flex-1 flex-col gap-1.5">
										<div className="flex flex-wrap items-center gap-2">
											<span
												className="font-mono text-xs font-medium
													text-neutral-900"
											>
												{agent.name}
											</span>
											{agent.readonly !== undefined && (
												<Tag>{agent.readonly ? '只读' : '可读写'}</Tag>
											)}
											<Tag mono>{agent.path}</Tag>
										</div>
										{agent.description && (
											<p className="text-xs leading-relaxed text-neutral-500">
												{agent.description}
											</p>
										)}
										{agent.body && (
											<p
												className="border-hairline mt-1 rounded-xl border
													bg-[var(--husk-subtle-surface)] px-3 py-2.5 text-xs
													leading-relaxed whitespace-pre-wrap text-neutral-600"
											>
												{agent.body}
											</p>
										)}
									</div>
								</div>
							))}
						</KvListContent>
					</KvList>
				</SettingsSection>
			)}

			{(hooks.length > 0 || tools.length > 0 || contextCount > 0) && (
				<SettingsSection title="扩展声明">
					<KvList>
						<KvListContent>
							<div className="flex flex-col gap-3 px-5 py-4">
								{hooks.length > 0 && (
									<ChipGroup label="钩子">
										{hooks.map((h, i) => (
											<Chip
												key={`${h.event}-${i}`}
												icon={<Zap className="h-3 w-3" />}
											>
												{h.event}
											</Chip>
										))}
									</ChipGroup>
								)}
								{tools.length > 0 && (
									<ChipGroup label="工具">
										{tools.map((t) => (
											<Chip key={t} icon={<Wrench className="h-3 w-3" />}>
												{t}
											</Chip>
										))}
									</ChipGroup>
								)}
								{contextCount > 0 && (
									<ChipGroup label="上下文">
										{contexts.length ? (
											contexts.map((c, i) => (
												<Chip key={i} icon={<Layers className="h-3 w-3" />}>
													{c}
												</Chip>
											))
										) : (
											<Chip>{contextCount} 项</Chip>
										)}
									</ChipGroup>
								)}
							</div>
						</KvListContent>
					</KvList>
				</SettingsSection>
			)}

			{settingsEntries.length > 0 && (
				<SettingsSection
					title={
						<span className="inline-flex items-baseline gap-2">
							<span>可配置项</span>
							<span
								className="text-xs font-normal text-neutral-400 tabular-nums"
							>
								{settingsEntries.length}
							</span>
						</span>
					}
				>
					<KvList>
						<KvListContent>
							{settingsEntries.map((item) => (
								<div
									key={item.key}
									className="flex items-center justify-between gap-4 px-5 py-3
										text-xs"
								>
									<span className="font-mono text-neutral-600">{item.key}</span>
									<span className="truncate text-neutral-900">
										{item.value || '未填写'}
									</span>
								</div>
							))}
						</KvListContent>
					</KvList>
				</SettingsSection>
			)}

			<SettingsSection title="信息">
				<KvList>
					<KvListContent>
						{details?.author && (
							<InfoRow label="开发者" value={details.author} />
						)}
						<InfoRow label="类别" value={category} />
						<InfoRow label="版本" value={`v${version}`} mono />
						<InfoRow label="标识符" value={id} mono />
						<InfoRow label="来源" value={origin} />
						{installed && (
							<InfoRow
								label="安装位置"
								value={installed.repoLocal ? '当前仓库' : '全局'}
							/>
						)}
						{details?.homepage && (
							<div
								className="flex items-center justify-between gap-4 px-5 py-3
									text-xs"
							>
								<span className="shrink-0 text-neutral-500">网站</span>
								<a
									href={details.homepage}
									target="_blank"
									rel="noreferrer"
									className="inline-flex min-w-0 items-center gap-1.5
										text-neutral-700 hover:text-neutral-900 hover:underline"
								>
									<Globe className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
									<span className="truncate">{details.homepage}</span>
									<ArrowUpRight
										className="h-3 w-3 shrink-0 opacity-60"
										aria-hidden="true"
									/>
								</a>
							</div>
						)}
					</KvListContent>
				</KvList>
			</SettingsSection>
		</div>
	);
}

function InfoRow({
	label,
	value,
	mono,
}: {
	label: string;
	value: string;
	mono?: boolean;
}) {
	return (
		<div className="flex items-center justify-between gap-4 px-5 py-3 text-xs">
			<span className="shrink-0 text-neutral-500">{label}</span>
			<span
				className={cn(
					'min-w-0 text-right break-all text-neutral-900',
					mono && 'font-mono text-[11px]'
				)}
				title={value}
			>
				{value}
			</span>
		</div>
	);
}
