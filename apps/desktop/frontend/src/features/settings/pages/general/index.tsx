// 「通用」pane — the default permission / thinking / agent-mode / sandbox
// cards. Owns the prefs it edits; the shell only routes to it.

import { useEffect, useMemo, useState } from 'react';
import { create } from 'zustand';
import {
	Activity,
	Archive,
	Bell,
	Bot,
	Cpu,
	FileText,
	Globe,
	Hourglass,
	Question,
	ShieldCheck,
	Sparkles,
	Volume,
} from '@keyline-icons/react';
import { availableModes } from '@/lib/permission-modes';
import { isMac } from '@/lib/platform';
import { toast } from '@/lib/toast';
import { Switch } from '@/components/ui/switch';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonControl } from '@/components/ui/skeleton';
import {
	SettingSelect,
	SettingRow,
	SettingsCards,
	SettingsSection,
	type SettingsCardOption,
	type SettingSelectOption,
} from '@/features/settings/components';
import { THINKING_LEVELS } from '@/lib/thinking';
import { sandboxStatusMeta } from '@/features/settings/lib/sandbox-status';
import {
	getDefaultPrefs,
	notificationPermission,
	getSandboxInfo,
	type SandboxInfo,
	setDefaultPrefs,
	getAppConfig,
	type DefaultPrefs,
} from '@/lib/agent-ipc/sessions';

function permissionOptions(modes?: string[]): SettingsCardOption[] {
	return availableModes(modes).map(
		({ value, label, desc, icon: Icon, tone }) => ({
			value,
			label,
			description: desc,
			icon: <Icon className="h-4 w-4" />,
			iconTone: tone,
		})
	);
}

const THINKING_OPTIONS = THINKING_LEVELS.map((l) => ({
	value: l.value,
	label: l.label,
}));

const AGENT_MODE_OPTIONS = [
	{ value: 'build', label: '构建' },
	{ value: 'plan', label: '计划' },
	{ value: 'goal', label: '目标' },
];

const WORKSPACE_MODE_OPTIONS = [
	{ value: 'last', label: '上次使用' },
	{ value: 'build', label: '编程' },
	{ value: 'office', label: '工作' },
];

const COMPACT_AT_OPTIONS = [
	{ value: '70', label: '70%' },
	{ value: '80', label: '80%' },
	{ value: '90', label: '90%' },
];

/** One list for both waiting bounds — the backend reads them as seconds,
 *  where 0 means the card may wait forever. */
const TIMEOUT_OPTIONS = [
	{ value: '60', label: '1 分钟' },
	{ value: '120', label: '2 分钟' },
	{ value: '300', label: '5 分钟' },
	{ value: '600', label: '10 分钟' },
	{ value: '1800', label: '30 分钟' },
	{ value: '0', label: '永不' },
];

const SANDBOX_NETWORK_OPTIONS = [
	{ value: 'auto', label: '自动' },
	{ value: 'allow', label: '始终允许' },
	{ value: 'deny', label: '始终禁止' },
];

const SANDBOX_MEMORY_OPTIONS = [
	{ value: 'default', label: '默认（不限制）' },
	{ value: '512', label: '512 MB' },
	{ value: '1024', label: '1 GB' },
	{ value: '4096', label: '4 GB' },
	{ value: '8192', label: '8 GB' },
];

const SANDBOX_PROCS_OPTIONS = [
	{ value: 'default', label: '默认（不限制）' },
	{ value: '64', label: '64' },
	{ value: '128', label: '128' },
	{ value: '512', label: '512' },
	{ value: '1024', label: '1024' },
];

/** Control values derived from stored prefs — absent fields fall back to
 * the same defaults the backend applies. */
function prefsToState(prefs: DefaultPrefs) {
	return {
		permission: prefs.permission_mode || 'default',
		activeModelKey:
			prefs.active_provider && prefs.active_model
				? `${prefs.active_provider}/${prefs.active_model}`
				: '__config__',
		subagentModelKey:
			prefs.subagent_provider && prefs.subagent_model
				? `${prefs.subagent_provider}/${prefs.subagent_model}`
				: '__parent__',
		// "" = no level of its own: children follow the parent session's.
		subagentThinking: prefs.subagent_thinking_level || '',
		thinking: prefs.thinking_level || 'medium',
		agentMode: prefs.agent_mode || 'build',
		workspaceMode: prefs.default_workspace_mode || 'last',
		compactAt: prefs.compact_at
			? String(Math.round(prefs.compact_at * 100))
			: '80',
		// Absent falls back to the bound the backend itself applies.
		approvalTimeout: String(prefs.approval_timeout_secs ?? 300),
		questionTimeout: String(prefs.question_timeout_secs ?? 600),
		// absent = default-off — only an explicit true turns it on.
		sandboxEnabled: prefs.sandbox_enabled === true,
		desktopNotify: prefs.desktop_notifications !== false,
		notificationSound: prefs.notification_sound !== false,
		sandboxNetwork: (prefs.sandbox_network || 'auto') as string,
		sandboxMem: prefs.sandbox_max_memory_mb
			? String(prefs.sandbox_max_memory_mb)
			: 'default',
		sandboxProcs: prefs.sandbox_max_processes
			? String(prefs.sandbox_max_processes)
			: 'default',
	};
}

interface GeneralCache {
	ready: boolean;
	prefs: DefaultPrefs;
	providers: Record<string, unknown>;
	sandboxInfo: SandboxInfo | null;
	refresh: () => () => void;
	save: (patch: DefaultPrefs) => void;
}

// Keep both the snapshot and in-flight edits across pane mounts. The host
// accepts field patches, so queue those rather than persisting a stale form.
const useGeneralCache = create<GeneralCache>((set, get) => {
	let saved: DefaultPrefs = {};
	const pending: DefaultPrefs[] = [];
	let savedWhileReading: DefaultPrefs | undefined;
	const visible = () =>
		pending.reduce((prefs, patch) => ({ ...prefs, ...patch }), saved);

	async function flush() {
		while (pending.length) {
			const patch = pending[0];
			try {
				await setDefaultPrefs(patch);
				saved = { ...saved, ...patch };
				if (savedWhileReading) Object.assign(savedWhileReading, patch);
			} catch (e) {
				const sandbox = Object.keys(patch).some((key) =>
					key.startsWith('sandbox_')
				);
				toast.error(sandbox ? '沙盒设置保存失败' : '保存失败', {
					description: String(e),
				});
			}
			// Dropping just this patch rolls back a failure without undoing later clicks.
			pending.shift();
			set({ prefs: visible() });
		}
	}

	return {
		ready: false,
		prefs: saved,
		providers: {},
		sandboxInfo: null,
		save(patch) {
			pending.push(patch);
			set({ prefs: visible() });
			if (pending.length === 1) void flush();
		},
		refresh() {
			// Preferences can arrive before the other reads. Keep only local saves
			// made during this request and rebase pending edits on the new snapshot.
			const changes: DefaultPrefs = {};
			savedWhileReading = changes;
			const stop = () => {
				if (savedWhileReading === changes) savedWhileReading = undefined;
			};
			void Promise.all([
				getDefaultPrefs(),
				getSandboxInfo().catch(() => null),
				getAppConfig()
					.then((r) => (r.config?.providers ?? {}) as Record<string, unknown>)
					.catch(() => get().providers),
			])
				.then(([prefs, sandboxInfo, providers]) => {
					if (savedWhileReading !== changes) return;
					saved = { ...prefs, ...changes };
					set({ ready: true, prefs: visible(), sandboxInfo, providers });
				})
				.catch((e) => {
					if (savedWhileReading !== changes) return;
					console.error('load settings error:', e);
					set({ ready: true, sandboxInfo: null });
				})
				.finally(stop);
			return stop;
		},
	};
});

export function GeneralPane() {
	const { ready, prefs, providers, sandboxInfo, refresh, save } =
		useGeneralCache();
	useEffect(refresh, [refresh]);
	const {
		permission,
		activeModelKey,
		subagentModelKey,
		subagentThinking,
		thinking,
		agentMode,
		workspaceMode,
		compactAt,
		approvalTimeout,
		questionTimeout,
		sandboxEnabled,
		desktopNotify,
		notificationSound,
		sandboxNetwork,
		sandboxMem,
		sandboxProcs,
	} = prefsToState(prefs);
	const [notifyPermission, setNotifyPermission] =
		useState<Awaited<ReturnType<typeof notificationPermission>>>();
	useEffect(() => {
		if (!isMac) return;
		let current = true;
		const check = () =>
			void notificationPermission()
				.then((value) => {
					if (current) setNotifyPermission(value);
				})
				.catch(() => {});
		check();
		window.addEventListener('focus', check);
		return () => {
			current = false;
			window.removeEventListener('focus', check);
		};
	}, []);

	const hasLimits = sandboxMem !== 'default' || sandboxProcs !== 'default';
	const {
		isolated,
		limitsSupported,
		status: sandboxStatus,
	} = sandboxStatusMeta(sandboxInfo, sandboxEnabled, hasLimits);
	const limitProps = (value: string, options: SettingSelectOption[]) => {
		const editable = sandboxEnabled && limitsSupported;
		// Keep the saved value visible and allow resetting it on a new backend.
		return {
			disabled: !sandboxInfo || (!editable && value === 'default'),
			options: editable
				? options
				: options.filter((o) => o.value === 'default' || o.value === value),
		};
	};

	// Flatten every provider's model list into one select — the value key
	// doubles as a lookup into `modelPairs` (model ids can contain `/`,
	// so never split the key back apart).
	const { modelOptions, modelPairs } = useMemo(() => {
		const opts: SettingSelectOption[] = [
			{
				value: '__config__',
				label: '跟随配置默认',
			},
		];
		const pairs = new Map<string, { provider: string; model: string }>();
		for (const [pname, p] of Object.entries(providers)) {
			for (const raw of ((p as any)?.models ?? []) as any[]) {
				const id = typeof raw === 'string' ? raw : raw?.id;
				if (!id) continue;
				const key = `${pname}/${id}`;
				const label = typeof raw === 'object' && raw?.name ? raw.name : id;
				pairs.set(key, { provider: pname, model: id });
				opts.push({ value: key, label, group: pname });
			}
		}
		return { modelOptions: opts, modelPairs: pairs };
	}, [providers]);
	// The list mirrors the provider config as it is now. A stored pair that no
	// longer names a configured model gets no row of its own — the select
	// reads as the config default.
	const shownModelKey = modelPairs.has(activeModelKey)
		? activeModelKey
		: '__config__';
	// Same list for delegated children; the empty choice means "the parent's
	// model", not the config default.
	const subagentOptions = useMemo(
		() => [
			{ value: '__parent__', label: '跟随主代理' },
			...modelOptions.slice(1),
		],
		[modelOptions]
	);
	const shownSubagentKey = modelPairs.has(subagentModelKey)
		? subagentModelKey
		: '__parent__';

	return (
		<div className="flex w-full min-w-0 flex-col gap-8" aria-busy={!ready}>
			<SettingsSection title="默认权限模式">
				<SettingsCards
					loading={!ready}
					value={permission}
					onChange={(v) => save({ permission_mode: v })}
					options={permissionOptions(prefs.permission_modes)}
				/>
			</SettingsSection>

			<SettingsSection title="启动与会话">
				<KvList>
					<KvListContent>
						<SettingRow
							title="启动模式"
							icon={<FileText className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={workspaceMode}
									onChange={(v) => save({ default_workspace_mode: v })}
									options={WORKSPACE_MODE_OPTIONS}
									ariaLabel="启动模式"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
						<SettingRow
							title="代理模式"
							description="仅用于编程模式，工作模式固定使用文档模式"
							icon={<Bot className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={agentMode}
									onChange={(v) => save({ agent_mode: v })}
									options={AGENT_MODE_OPTIONS}
									ariaLabel="代理模式"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
						<SettingRow
							title="默认模型"
							icon={<Cpu className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={shownModelKey}
									onChange={(v) => {
										const pair = modelPairs.get(v);
										save({
											active_provider: pair?.provider ?? '',
											active_model: pair?.model ?? '',
										});
									}}
									options={modelOptions}
									ariaLabel="默认模型"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
						<SettingRow
							title="子代理模型"
							description="委派任务默认使用的模型，子代理自身指定的模型优先"
							icon={<Bot className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={shownSubagentKey}
									onChange={(v) => {
										const pair = modelPairs.get(v);
										save({
											subagent_provider: pair?.provider ?? '',
											subagent_model: pair?.model ?? '',
										});
									}}
									options={subagentOptions}
									ariaLabel="子代理模型"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
						<SettingRow
							title="子代理思考等级"
							description="委派任务的思考强度，子代理自身指定的等级优先"
							icon={<Sparkles className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={subagentThinking}
									onChange={(v) => save({ subagent_thinking_level: v })}
									options={[
										{ value: '', label: '跟随主代理' },
										...THINKING_OPTIONS,
									]}
									ariaLabel="子代理思考等级"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
						<SettingRow
							title="思考深度"
							icon={<Sparkles className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={thinking}
									onChange={(v) => save({ thinking_level: v })}
									options={THINKING_OPTIONS}
									ariaLabel="思考深度"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
					</KvListContent>
				</KvList>
			</SettingsSection>

			<SettingsSection title="等待与超时">
				<KvList>
					<KvListContent>
						<SettingRow
							title="审批超时"
							description="未响应的权限请求将按拒绝处理"
							icon={<Hourglass className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={approvalTimeout}
									onChange={(v) => save({ approval_timeout_secs: Number(v) })}
									options={TIMEOUT_OPTIONS}
									ariaLabel="审批超时"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
						<SettingRow
							title="提问超时"
							description="未回答的提问将交由代理自行判断"
							icon={<Question className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={questionTimeout}
									onChange={(v) => save({ question_timeout_secs: Number(v) })}
									options={TIMEOUT_OPTIONS}
									ariaLabel="提问超时"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
					</KvListContent>
				</KvList>
			</SettingsSection>

			<SettingsSection title="上下文">
				<KvList>
					<KvListContent>
						<SettingRow
							title="自动压缩"
							description="上下文达到此比例时压缩历史消息"
							icon={<Archive className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={compactAt}
									onChange={(v) => save({ compact_at: Number(v) / 100 })}
									options={COMPACT_AT_OPTIONS}
									ariaLabel="自动压缩阈值"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
					</KvListContent>
				</KvList>
			</SettingsSection>

			<SettingsSection title="通知">
				<KvList>
					<KvListContent>
						<SettingRow
							title="系统通知"
							description={
								desktopNotify && notifyPermission === 'denied'
									? 'macOS 已阻止通知。请在系统设置 → 通知 → Husk 中允许通知。'
									: desktopNotify && notifyPermission === 'unavailable'
										? '当前运行环境无法发送 macOS 系统通知。'
										: '仅显示事件类型和会话编号，详细内容保留在应用内。'
							}
							icon={<Bell className="h-4 w-4" />}
						>
							{ready ? (
								<Switch
									checked={desktopNotify}
									aria-label="系统通知"
									onCheckedChange={(v) => save({ desktop_notifications: v })}
								/>
							) : (
								<SkeletonControl kind="switch" />
							)}
						</SettingRow>
						<SettingRow
							title="提示音"
							description="任务结束、等待确认或出错时播放提示音"
							icon={<Volume className="h-4 w-4" />}
						>
							{ready ? (
								<Switch
									checked={notificationSound}
									aria-label="提示音"
									onCheckedChange={(v) => save({ notification_sound: v })}
								/>
							) : (
								<SkeletonControl kind="switch" />
							)}
						</SettingRow>
					</KvListContent>
				</KvList>
			</SettingsSection>

			<SettingsSection title="沙盒">
				<KvList>
					<KvListContent>
						<SettingRow
							title="启用沙盒"
							description={ready ? sandboxStatus : undefined}
							icon={<ShieldCheck className="h-4 w-4" />}
						>
							{ready ? (
								<Switch
									checked={sandboxEnabled}
									disabled={!sandboxInfo || (!isolated && !sandboxEnabled)}
									aria-label="启用沙盒"
									onCheckedChange={(v) => save({ sandbox_enabled: v })}
								/>
							) : (
								<SkeletonControl kind="switch" />
							)}
						</SettingRow>
						<SettingRow
							title="网络访问"
							icon={<Globe className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={sandboxNetwork}
									disabled={!sandboxEnabled || !isolated}
									onChange={(v) =>
										save({ sandbox_network: v as 'auto' | 'allow' | 'deny' })
									}
									options={SANDBOX_NETWORK_OPTIONS}
									ariaLabel="沙盒网络访问"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
						<SettingRow
							title="内存上限"
							description={
								sandboxInfo && !limitsSupported
									? '当前后端不支持此上限'
									: undefined
							}
							icon={<Cpu className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={sandboxMem}
									{...limitProps(sandboxMem, SANDBOX_MEMORY_OPTIONS)}
									onChange={(v) =>
										save({
											sandbox_max_memory_mb: v === 'default' ? null : Number(v),
										})
									}
									ariaLabel="沙盒内存上限"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
						<SettingRow
							title="进程数上限"
							description={
								sandboxInfo && !limitsSupported
									? '当前后端不支持此上限'
									: undefined
							}
							icon={<Activity className="h-4 w-4" />}
							wideControl
						>
							{ready ? (
								<SettingSelect
									value={sandboxProcs}
									{...limitProps(sandboxProcs, SANDBOX_PROCS_OPTIONS)}
									onChange={(v) =>
										save({
											sandbox_max_processes: v === 'default' ? null : Number(v),
										})
									}
									ariaLabel="沙盒进程数上限"
								/>
							) : (
								<SkeletonControl />
							)}
						</SettingRow>
					</KvListContent>
				</KvList>
			</SettingsSection>
		</div>
	);
}
