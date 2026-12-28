import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Alert, CircleCheck, Cpu, Plus, RefreshCw } from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonKvList } from '@/components/ui/skeleton';
import {
	Field,
	ItemIcon,
	ItemRow,
	SettingSelect,
	SettingsCards,
	SettingsSection,
	Tag,
} from '@/features/settings/components';
import { ApiKeyInput } from '@/features/settings/pages/agent/model/api-key-input';
import {
	DEFAULT_BASES,
	PROVIDER_PRESETS,
	getPresetDefaultBaseUrl,
	getPresetKindOptions,
	uniqueProviderKey,
} from '@/features/settings/pages/agent/model/presets';
import {
	getAppConfig,
	getDefaultPrefs,
	getModelInfo,
	saveAppConfig,
	setDefaultPrefs,
	testProviderConfig,
	type ModelInfo,
	type ProviderProbeResult,
} from '@/lib/agent-ipc/sessions';
import { refreshAgentChips } from '@/stores/agent-store';
import { toast } from '@/lib/toast';
import { cn } from '@/lib/utils';

export interface ModelFooterState {
	showAddForm: boolean;
	canSave: boolean;
	saving: boolean;
	submit: () => void;
}

export function OnboardingStepModel({
	onNext,
	onConfigured,
	onFooterChange,
}: {
	onNext: () => void;
	onConfigured?: () => void;
	onFooterChange: (state: ModelFooterState) => void;
}) {
	const [cfg, setCfg] = useState<Record<string, any> | null>(null);
	const [cfgPath, setCfgPath] = useState('');
	const [configRevision, setConfigRevision] = useState('');
	const [loadError, setLoadError] = useState<string | null>(null);
	const [modelInfo, setModelInfo] = useState<ModelInfo | null>(null);
	const [showAddForm, setShowAddForm] = useState(false);

	const [presetId, setPresetId] = useState(PROVIDER_PRESETS[0].id);
	const [provKey, setProvKey] = useState(PROVIDER_PRESETS[0].defaultKey);
	const [provKind, setProvKind] = useState(PROVIDER_PRESETS[0].kind);
	const [provBase, setProvBase] = useState(PROVIDER_PRESETS[0].baseUrl);
	const [apiKey, setApiKey] = useState('');
	const [modelInput, setModelInput] = useState('');

	const [saving, setSaving] = useState(false);
	const [testing, setTesting] = useState(false);
	const [probe, setProbe] = useState<ProviderProbeResult | null>(null);
	const probeSeq = useRef(0);

	const preset = useMemo(
		() =>
			PROVIDER_PRESETS.find((p) => p.id === presetId) ?? PROVIDER_PRESETS[0],
		[presetId]
	);
	const kindOptions = useMemo(() => getPresetKindOptions(preset), [preset]);
	const protocolLocked = kindOptions.length <= 1;

	const invalidateProbe = () => {
		probeSeq.current += 1;
		setTesting(false);
		setProbe(null);
	};

	useEffect(() => {
		let alive = true;
		void Promise.all([
			getAppConfig().catch(() => null),
			getModelInfo().catch(() => null),
		]).then(([ac, info]) => {
			if (!alive) return;
			const nextCfg = (ac?.config as Record<string, any> | undefined) ?? {
				providers: {},
			};
			setCfg(nextCfg);
			setConfigRevision(ac?.revision ?? '');
			setCfgPath(ac?.path ?? '');
			setLoadError(ac?.load_error ?? null);
			setModelInfo(info);
			const existingCount = Object.keys(nextCfg.providers ?? {}).length;
			setShowAddForm(existingCount === 0);
			setProvKey(
				uniqueProviderKey(PROVIDER_PRESETS[0].defaultKey, nextCfg.providers)
			);
		});
		return () => {
			alive = false;
		};
	}, []);

	const existingProviders = Object.entries(cfg?.providers ?? {});
	const hasExisting = existingProviders.length > 0;

	const selectPreset = (id: string) => {
		const next =
			PROVIDER_PRESETS.find((p) => p.id === id) ?? PROVIDER_PRESETS[0];
		setPresetId(next.id);
		setProvKey(uniqueProviderKey(next.defaultKey, cfg?.providers));
		setProvKind(next.kind);
		setProvBase(next.baseUrl);
		setApiKey('');
		setModelInput('');
		invalidateProbe();
	};

	const parsedModels = useMemo(() => {
		const seen = new Set<string>();
		const out: string[] = [];
		for (const raw of modelInput.split(',')) {
			const id = raw.trim();
			if (!id || seen.has(id)) continue;
			seen.add(id);
			out.push(id);
		}
		return out;
	}, [modelInput]);

	const primaryModel = parsedModels[0] ?? '';
	const canTest = Boolean(provBase.trim() && primaryModel && !loadError);
	const canSave = Boolean(
		cfg &&
		provKey.trim() &&
		provBase.trim() &&
		parsedModels.length > 0 &&
		!loadError
	);

	const handleTest = async () => {
		if (!canTest || testing) return;
		const seq = ++probeSeq.current;
		setTesting(true);
		setProbe(null);
		try {
			const result = await testProviderConfig({
				provider: {
					kind: provKind,
					base_url: provBase.trim(),
					api_key: apiKey.trim(),
					models: parsedModels,
				},
				model: primaryModel,
			});
			if (probeSeq.current !== seq) return;
			setProbe(result);
		} catch (e) {
			if (probeSeq.current !== seq) return;
			setProbe({ ok: false, latency_ms: 0, error: String(e) });
		} finally {
			if (probeSeq.current === seq) setTesting(false);
		}
	};

	const handleSave = async () => {
		if (!canSave || !cfg || saving) return;
		const key = provKey.trim();
		const clash = Object.keys(cfg.providers ?? {}).some(
			(existing) => existing.toLowerCase() === key.toLowerCase()
		);
		if (clash) {
			toast.error(`提供商「${key}」已存在，请更换名称标识`);
			return;
		}
		setSaving(true);
		try {
			const provider: Record<string, unknown> = {
				kind: provKind,
				base_url: provBase.trim(),
				api_key: apiKey.trim(),
				models: parsedModels,
				default_model: primaryModel,
			};
			const next: Record<string, any> = {
				...cfg,
				active_provider: key,
				active_model: primaryModel,
				providers: {
					...(cfg.providers ?? {}),
					[key]: provider,
				},
			};
			const saved = await saveAppConfig(next, configRevision);
			setConfigRevision(saved.revision);
			setCfg(next);
			// Align default prefs if an older default model was previously pinned.
			const prefs = await getDefaultPrefs().catch(() => null);
			if (prefs?.active_provider || prefs?.active_model) {
				await setDefaultPrefs({
					active_provider: key,
					active_model: primaryModel,
				}).catch(() => {});
			}
			refreshAgentChips();
			onConfigured?.();
			toast.success(`已配置 ${key} / ${primaryModel}`);
			onNext();
		} catch (e) {
			toast.error('保存模型配置失败', { description: String(e) });
		} finally {
			setSaving(false);
		}
	};

	const handleSaveRef = useRef(handleSave);
	handleSaveRef.current = handleSave;
	useLayoutEffect(() => {
		onFooterChange({
			showAddForm: Boolean(cfg) && showAddForm,
			canSave,
			saving,
			submit: () => void handleSaveRef.current(),
		});
	}, [cfg, showAddForm, canSave, saving, onFooterChange]);

	if (!cfg) {
		return <SkeletonKvList rows={4} />;
	}

	return (
		<div className="flex min-w-0 flex-col gap-6">
			{loadError && (
				<div
					role="alert"
					className="rounded-xl border border-red-200 bg-red-50 px-4 py-3
						text-xs text-red-700 dark:border-red-900/60 dark:bg-red-950/40
						dark:text-red-300"
				>
					<div className="font-medium">配置文件无法解析，已禁止覆盖原文件</div>
					{cfgPath && (
						<div className="mt-1 font-mono text-[11px] opacity-80">
							{cfgPath}
						</div>
					)}
					<div className="mt-1 font-mono text-[11px] break-all">
						{loadError}
					</div>
				</div>
			)}

			{hasExisting && (
				<SettingsSection
					title="当前已配置模型"
					actions={
						!loadError && (
							<Button
								type="button"
								size="sm"
								variant="outline"
								className="h-7 gap-1 text-xs"
								onClick={() => setShowAddForm((open) => !open)}
							>
								<Plus className="size-3.5" />
								{showAddForm ? '收起表单' : '新增提供商'}
							</Button>
						)
					}
				>
					<KvList>
						<KvListContent>
							<ItemRow
								icon={
									<ItemIcon className="mt-0" status="success">
										<Cpu className="h-4 w-4" />
									</ItemIcon>
								}
								title={`已配置 ${existingProviders.length} 个提供商`}
								tags={
									modelInfo?.configured ? (
										<Tag tone="success">已就绪</Tag>
									) : undefined
								}
								description={
									modelInfo?.configured
										? `当前默认：${modelInfo.active_provider} / ${modelInfo.active_model}`
										: '可以在此新增提供商，或保留现有配置直接进入下一步'
								}
							/>
						</KvListContent>
					</KvList>
				</SettingsSection>
			)}

			{showAddForm && (
				<>
					<SettingsSection title="选择提供商预设">
						<SettingsCards
							value={presetId}
							onChange={selectPreset}
							options={PROVIDER_PRESETS.map((p) => ({
								value: p.id,
								label: p.label,
								description: p.description,
								icon: <Cpu className="h-4 w-4" />,
							}))}
						/>
					</SettingsSection>

					<SettingsSection
						title={<span title={cfgPath || undefined}>连接与模型</span>}
					>
						<KvList>
							<div className="flex flex-col gap-4 p-5">
								<div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
									<Field label="名称（唯一标识）">
										<Input
											value={provKey}
											onChange={(e) => {
												setProvKey(e.target.value);
												invalidateProbe();
											}}
											placeholder="openai / anthropic / …"
											className="h-8 font-mono text-xs"
											disabled={!!loadError || saving}
										/>
									</Field>
									<Field label="协议类型">
										<SettingSelect
											triggerClassName="w-full min-w-0"
											value={provKind}
											disabled={!!loadError || saving || protocolLocked}
											onChange={(v) => {
												const prevDefault = getPresetDefaultBaseUrl(
													preset,
													provKind
												);
												const nextDefault = getPresetDefaultBaseUrl(preset, v);
												setProvKind(v);
												if (
													!preset.customProtocol &&
													(!provBase.trim() || provBase.trim() === prevDefault)
												) {
													setProvBase(nextDefault);
												}
												invalidateProbe();
											}}
											options={kindOptions}
											ariaLabel="协议类型"
										/>
									</Field>
								</div>

								<Field label="Base URL">
									<Input
										value={provBase}
										onChange={(e) => {
											setProvBase(e.target.value);
											invalidateProbe();
										}}
										placeholder={
											getPresetDefaultBaseUrl(preset, provKind) ||
											DEFAULT_BASES[provKind] ||
											'https://api.openai.com/v1'
										}
										className="h-8 font-mono text-xs"
										disabled={!!loadError || saving}
									/>
								</Field>

								<Field label="API Key（支持 env:VAR 或 keyring: 引用）">
									<ApiKeyInput
										key={presetId}
										value={apiKey}
										placeholder={preset.apiKeyPlaceholder}
										onChange={(v) => {
											setApiKey(v);
											invalidateProbe();
										}}
									/>
								</Field>

								<Field label="模型 ID（支持逗号分隔添加多个，第一个设为默认）">
									<Input
										value={modelInput}
										onChange={(e) => {
											setModelInput(e.target.value);
											invalidateProbe();
										}}
										placeholder="输入模型 ID"
										className="h-8 font-mono text-xs"
										disabled={!!loadError || saving}
									/>
								</Field>

								<div className="flex flex-wrap items-center gap-3 pt-1">
									<Button
										type="button"
										variant="outline"
										size="sm"
										disabled={!canTest || testing || saving}
										onClick={() => void handleTest()}
										className="h-8 gap-1.5 text-xs"
									>
										<RefreshCw
											className={cn('size-3.5', testing && 'animate-spin')}
										/>
										{testing ? '测试中…' : '测试连接'}
									</Button>

									{probe && (
										<div
											role="status"
											className={cn(
												'flex min-w-0 flex-1 items-start gap-1.5 text-xs',
												probe.ok
													? 'text-emerald-700 dark:text-emerald-400'
													: 'text-red-700 dark:text-red-400'
											)}
										>
											{probe.ok ? (
												<CircleCheck className="mt-0.5 h-3.5 w-3.5 shrink-0" />
											) : (
												<Alert className="mt-0.5 h-3.5 w-3.5 shrink-0" />
											)}
											<span className="min-w-0 break-all">
												{probe.ok
													? `连接成功（${probe.latency_ms} ms）`
													: probe.error || '连接失败'}
											</span>
										</div>
									)}
								</div>
							</div>
						</KvList>
					</SettingsSection>
				</>
			)}
		</div>
	);
}
