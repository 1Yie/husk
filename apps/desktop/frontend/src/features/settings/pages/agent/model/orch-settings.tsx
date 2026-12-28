import { useState } from 'react';
import { toast } from '@/lib/toast';
import {
	Brain,
	ChevronRight,
	Code,
	GitFork,
	Search,
	X,
} from '@keyline-icons/react';
import {
	Collapsible,
	CollapsibleContent,
	CollapsibleTrigger,
} from '@/components/ui/collapsible';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { TooltipSimple } from '@/components/ui/tooltip';
import { KvList, KvListContent, KvRow } from '@/components/ui/kv-list';
import {
	Field,
	SettingsSection,
	SettingSelect,
} from '@/features/settings/components';
import { DeleteButton } from '@/features/settings/components/delete-button';
import { THINKING_LEVELS } from '@/lib/thinking';

const roles = {
	browse: { label: '浏览', Icon: Search },
	reasoning: { label: '推理', Icon: Brain },
	execution: { label: '执行', Icon: Code },
	dispatch: { label: '调度', Icon: GitFork },
} as const;
type Role = keyof typeof roles;
const ids = Object.keys(roles) as Role[];
type Target = { provider: string; model: string };
type Model = {
	id: string;
	name?: string;
	reasoning?: boolean;
	thinking_level_map?: Record<string, string | null>;
};
type Profile = {
	target: Target;
	fallbacks?: Target[];
	effort?: string;
	tools: string;
};
export type Config = {
	roles: Record<Role, Profile>;
	delegation?: boolean;
};
const key = (t: Target) => JSON.stringify([t.provider, t.model]);
const options = (values: Record<string, string>) =>
	Object.entries(values).map(([value, label]) => ({ value, label }));
function roleConfig(config?: Config): Config {
	const entries = ids.map((id) => {
		const saved = config?.roles?.[id];
		const profile: Profile = {
			target: saved?.target ?? { provider: '', model: '' },
			tools:
				saved?.tools ??
				(id === 'dispatch'
					? 'none'
					: id === 'execution'
						? 'session'
						: 'read_only'),
		};
		if (saved?.effort) profile.effort = saved.effort;
		if (saved?.fallbacks?.length) profile.fallbacks = saved.fallbacks;
		return [id, profile];
	});
	const selected: Config = { roles: Object.fromEntries(entries) };
	if (config?.delegation && selected.roles.dispatch.tools === 'session')
		selected.delegation = true;
	return selected;
}

export function renameOrch(
	config: Config | undefined,
	from: Partial<Target>,
	to: Partial<Target>
) {
	if (!config) return undefined;
	const renamed = structuredClone(roleConfig(config));
	for (const profile of Object.values(renamed.roles)) {
		for (const t of [profile.target, ...(profile.fallbacks ?? [])]) {
			if (
				t.provider === from.provider &&
				(!from.model || t.model === from.model)
			)
				Object.assign(t, to);
		}
	}
	return renamed;
}

export function OrchSettings({
	providers,
	config,
	draft,
	setDraft,
	onShowModels,
	busy,
	save,
}: {
	providers: Record<string, any>;
	config?: Config;
	draft?: Config;
	setDraft: React.Dispatch<React.SetStateAction<Config | undefined>>;
	onShowModels: () => void;
	busy: boolean;
	save: (
		orch: Config | undefined,
		prepare: (providers: Record<string, any>) => Record<string, any>
	) => Promise<boolean>;
}) {
	const [expanded, setExpanded] = useState<Role | null>(null);
	const rows = Object.entries(providers).flatMap(([provider, p]) =>
		(p.models ?? []).map((raw: Model | string) => {
			const m = typeof raw === 'string' ? { id: raw } : raw;
			const model: Model = {
				...m,
				...(p.modelOverrides ?? p.model_overrides)?.[m.id],
			};
			const target = { provider, model: m.id };
			return {
				value: key(target),
				label: model.name || m.id,
				group: provider,
				model,
				target,
			};
		})
	) as {
		value: string;
		label: string;
		group: string;
		model: Model;
		target: Target;
	}[];
	const find = (target: Target) => rows.find((r) => r.value === key(target));
	const current = draft ?? roleConfig(config);
	const update = (v: Partial<Config>) => setDraft({ ...current, ...v });
	const levels = (t: Target) => {
		const m = find(t)?.model;
		return THINKING_LEVELS.filter(
			({ value }) =>
				value === 'off' ||
				(m?.reasoning !== false &&
					(m?.thinking_level_map
						? !!m.thinking_level_map[value]
						: !!m?.reasoning))
		);
	};
	const invalid = ids.filter((id) => {
		const p = current.roles[id];
		const all = [p.target, ...(p.fallbacks ?? [])];
		return (
			new Set(all.map(key)).size !== all.length ||
			all.some((t) => {
				const row = find(t);
				return (
					!row || (p.effort && !levels(t).some((l) => l.value === p.effort))
				);
			})
		);
	});
	const problem = invalid.length
		? '请检查' +
			invalid.map((id) => roles[id].label).join('、') +
			'的模型和推理等级。'
		: '';
	const submit = async (value: Config | undefined) => {
		const prepare = (providers: Record<string, any>) =>
			Object.fromEntries(
				Object.entries(providers).map(([name, p]) => [
					name,
					p.models
						? {
								...p,
								models: p.models.map((entry: unknown) => {
									if (!entry || typeof entry !== 'object') return entry;
									const model: Record<string, unknown> = { ...entry };
									delete model.orch_strategy;
									delete model.orch_candidate;
									delete model.orch_phases;
									return model;
								}),
							}
						: p,
				])
			);
		if (await save(value && roleConfig(value), prepare)) {
			// An edit made while the previous draft was saving is still unsaved.
			setDraft((latest) => (latest === draft ? undefined : latest));
			if (!value) setExpanded(null);
			toast.success(value ? '编排器配置已保存' : '已清除编排器配置');
		}
	};
	const filled = ids.filter((id) => find(current.roles[id].target)).length;
	const showProblem =
		!!config ||
		(draft &&
			(filled === ids.length ||
				invalid.some((id) => current.roles[id].target.model)));
	return (
		<div className="flex min-w-0 flex-col gap-6">
			<SettingsSection
				title="角色分配"
				actions={
					<>
						<span className="text-xs text-neutral-600 tabular-nums">
							{filled} / {ids.length} 已配置
						</span>
						<Button
							size="sm"
							className="h-7 px-3 text-xs"
							disabled={busy || !!problem || !draft}
							onClick={() => void submit(current)}
						>
							保存
						</Button>
					</>
				}
			>
				{!rows.length ? (
					<KvList>
						<div
							className="flex flex-wrap items-center justify-between gap-3 px-4
								py-4 text-xs text-neutral-600"
						>
							请先添加提供商和模型
							<Button size="sm" variant="outline" onClick={onShowModels}>
								前往模型
							</Button>
						</div>
					</KvList>
				) : (
					<KvList>
						<KvListContent>
							{ids.map((id) => {
								const { label, Icon } = roles[id];
								const profile = current.roles[id];
								const patch = (value: Partial<Profile>) =>
									setDraft({
										...current,
										...(id === 'dispatch' &&
										value.tools &&
										value.tools !== 'session'
											? { delegation: false }
											: {}),
										roles: { ...current.roles, [id]: { ...profile, ...value } },
									});
								const selected = find(profile.target);
								const fallbacks = profile.fallbacks ?? [];
								const targets = [profile.target, ...fallbacks];
								const available = rows.filter(
									(row) => !targets.some((t) => key(t) === row.value)
								);
								const supported = levels(profile.target).filter((l) =>
									fallbacks.every((t) =>
										levels(t).some((o) => o.value === l.value)
									)
								);
								const open = expanded === id;
								const warning = !!profile.target.model && invalid.includes(id);
								const value = selected
									? selected.group + ' / ' + selected.label
									: warning
										? profile.target.provider + ' / ' + profile.target.model
										: '未配置';
								return (
									<Collapsible
										key={id}
										open={open}
										onOpenChange={(v) => setExpanded(v ? id : null)}
									>
										<CollapsibleTrigger
											type="button"
											aria-label={label}
											aria-describedby={`orch-target-${id}`}
											className="group flex w-full min-w-0 cursor-pointer
												items-center gap-3 px-4 py-3 text-left transition-colors
												hover:bg-[color-mix(in_srgb,var(--husk-n50)_40%,transparent)]
												focus-visible:bg-[color-mix(in_srgb,var(--husk-n50)_40%,transparent)]
												motion-reduce:transition-none"
										>
											<Icon
												aria-hidden="true"
												className="size-4 shrink-0 text-neutral-600
													group-data-[state=open]:text-neutral-900"
											/>
											<span
												className="shrink-0 text-[13px] font-medium
													text-neutral-900"
											>
												{label}
											</span>
											<span
												id={`orch-target-${id}`}
												title={value}
												className="ml-auto min-w-0 truncate text-xs
													text-neutral-600"
											>
												{value}
											</span>
											{warning && (
												<span
													className="shrink-0 text-xs text-red-600
														dark:text-red-400"
												>
													需检查
												</span>
											)}
											<ChevronRight
												aria-hidden="true"
												className="size-3.5 shrink-0 text-neutral-600
													transition-transform group-data-[state=open]:rotate-90
													motion-reduce:transition-none"
											/>
										</CollapsibleTrigger>
										<CollapsibleContent
											className="motion-reduce:!animate-none"
											inert={!open}
										>
											<div
												className="flex min-w-0 flex-col gap-4 px-4 pt-3 pb-4"
											>
												{selected &&
													ids.some((id) => !current.roles[id].target.model) && (
														<Button
															size="sm"
															variant="ghost"
															className="h-7 self-start text-xs"
															onClick={() =>
																update({
																	roles: Object.fromEntries(
																		ids.map((id) => [
																			id,
																			current.roles[id].target.model
																				? current.roles[id]
																				: {
																						...current.roles[id],
																						target: profile.target,
																					},
																		])
																	) as Config['roles'],
																})
															}
														>
															为未配置角色使用此模型
														</Button>
													)}
												<div
													className="grid min-w-0
														grid-cols-[repeat(auto-fit,minmax(min(100%,15rem),1fr))]
														gap-3"
												>
													<Field label="模型提供商">
														<SettingSelect
															triggerClassName="w-full min-w-0"
															restoreKeyboardFocus
															ariaLabel="模型提供商"
															value={profile.target.provider}
															options={[
																...new Set(rows.map((r) => r.group)),
															].map((value) => ({ value, label: value }))}
															onChange={(provider) =>
																patch({
																	target: { provider, model: '' },
																	effort: undefined,
																})
															}
														/>
													</Field>
													<Field label="模型">
														<SettingSelect
															triggerClassName="w-full min-w-0"
															restoreKeyboardFocus
															ariaLabel="角色模型"
															value={key(profile.target)}
															options={rows.filter(
																(r) => r.group === profile.target.provider
															)}
															disabled={!profile.target.provider}
															onChange={(v) => {
																const row = rows.find((r) => r.value === v)!;
																patch({
																	target: row.target,
																	effort: undefined,
																	fallbacks: fallbacks.filter(
																		(t) => key(t) !== v
																	),
																});
															}}
														/>
													</Field>
													<Field label="推理等级">
														<SettingSelect
															triggerClassName="w-full min-w-0"
															restoreKeyboardFocus
															ariaLabel="推理等级"
															value={profile.effort ?? 'off'}
															options={supported.map((l) => ({
																value: l.value,
																label: l.value === 'off' ? '不指定' : l.label,
															}))}
															disabled={
																!profile.effort && supported.length <= 1
															}
															onChange={(v) =>
																patch({ effort: v === 'off' ? undefined : v })
															}
														/>
													</Field>
													<Field label="工具权限">
														<SettingSelect
															triggerClassName="w-full min-w-0"
															restoreKeyboardFocus
															ariaLabel="工具权限"
															value={profile.tools}
															options={options({
																none: '不使用工具',
																read_only: '只读',
																session: '跟随会话',
															})}
															onChange={(tools) => patch({ tools })}
														/>
													</Field>
												</div>
												<KvListContent
													className="border-hairline -mx-4 -mb-4 border-t
														dark:divide-[var(--husk-border)]"
												>
													<KvRow
														label="备用模型"
														className="min-h-12 flex-wrap gap-y-2 px-4 py-2.5
															text-[13px]"
													>
														<SettingSelect
															triggerClassName="w-48 max-w-full min-w-0"
															restoreKeyboardFocus
															ariaLabel="添加备用模型"
															value=""
															placeholder="选择备用模型"
															disabled={!available.length || !selected}
															options={available.map((r) => ({
																...r,
																label: r.group + ' / ' + r.label,
															}))}
															onChange={(v) => {
																const t = rows.find(
																	(r) => r.value === v
																)!.target;
																patch({
																	fallbacks: [...fallbacks, t],
																	effort: levels(t).some(
																		(l) => l.value === profile.effort
																	)
																		? profile.effort
																		: undefined,
																});
															}}
														/>
													</KvRow>
													{fallbacks.map((t, i) => (
														<KvRow
															key={key(t)}
															className="min-h-10 px-4 py-2 text-xs"
															label={
																<span
																	className="text-xs break-all text-neutral-700"
																>
																	{i + 1}. {t.provider} / {t.model}
																</span>
															}
														>
															<TooltipSimple content="移除">
																<Button
																	variant="ghost"
																	size="icon"
																	className="h-6 w-6"
																	aria-label={'移除备用模型 ' + t.model}
																	onClick={() =>
																		patch({
																			fallbacks: fallbacks.filter(
																				(x) => x !== t
																			),
																		})
																	}
																>
																	<X
																		className="h-3.5 w-3.5"
																		aria-hidden="true"
																	/>
																</Button>
															</TooltipSimple>
														</KvRow>
													))}
													{id === 'dispatch' && (
														<KvRow
															label="允许独立委派"
															description="需要跟随会话的工具权限，委派任务使用独立上下文"
															className="min-h-12 px-4 py-3 text-[13px]"
														>
															<Switch
																aria-label="允许独立委派"
																disabled={profile.tools !== 'session'}
																checked={!!current.delegation}
																onCheckedChange={(delegation) =>
																	update({ delegation })
																}
															/>
														</KvRow>
													)}
												</KvListContent>
											</div>
										</CollapsibleContent>
									</Collapsible>
								);
							})}
						</KvListContent>
					</KvList>
				)}
				{problem && showProblem && (
					<p role="status" className="text-xs text-red-600 dark:text-red-400">
						{problem}
					</p>
				)}
			</SettingsSection>
			{config && (
				<div className="flex justify-end">
					<DeleteButton
						variant="text"
						label="清除编排器配置"
						confirmLabel="清除"
						busy={busy}
						confirmDescription="确定清除编排器配置吗？模型和提供商会保留。"
						onConfirm={() => void submit(undefined)}
					/>
				</div>
			)}
		</div>
	);
}
