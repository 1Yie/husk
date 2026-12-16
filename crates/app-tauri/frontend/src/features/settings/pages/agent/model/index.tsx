// 模型 pane — providers and their models (add / edit / delete).

import { SkeletonKvList } from '@/components/ui/skeleton';
import { toast } from 'sonner';
import { useEffect, useState } from 'react';
import {
	Bot,
	Brain,
	Cpu,
	FileText,
	GitFork,
	Image,
	Layers,
	Plus,
	SquarePen,
	Zap,
} from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { ScrollBody } from '@/components/ui/scroll-edges';
import { Input } from '@/components/ui/input';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { TruncatedText } from '@/components/ui/truncated-text';
import { TooltipSimple } from '@/components/ui/tooltip';
import { Textarea } from '@/components/ui/textarea';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SettingSelect } from '@/features/settings/components/index';
import { AdvancedFields } from '@/features/settings/components/advanced-fields';
import { DeleteButton } from '@/features/settings/components/delete-button';
import { FormDialog } from '@/features/settings/components/form-dialog';
import {
	getAppConfig,
	getDefaultPrefs,
	saveAppConfig,
	setDefaultPrefs,
	type AgentOverview,
} from '@/lib/agent-ipc/sessions';
import {
	EmptyState,
	Field,
	ItemIcon,
	Tag,
} from '@/features/settings/pages/agent/shared/index';
import { ApiKeyInput } from './api-key-input';
import { FallbackChain } from './fallback-chain';
import {
	OrchSettings,
	renameOrch,
	type Config as OrchConfig,
} from './orch-settings';
import { FastModeFields, fastModeDraft, validateFastMode } from './fast-mode';

/* ============================ 模型 ============================ */

/** Provider kinds the config schema accepts — labeled by their real API
 * names (openai_completions IS the Chat Completions API). */
const KIND_OPTIONS = [
	{ value: 'openai_completions', label: 'OpenAI Chat Completions' },
	{ value: 'openai_responses', label: 'OpenAI Responses' },
	{ value: 'openai_codex_responses', label: 'OpenAI Codex (WebSocket)' },
	{ value: 'anthropic', label: 'Anthropic (Claude)' },
	{ value: 'gemini', label: 'Google Gemini' },
];

const DEFAULT_BASES: Record<string, string> = {
	openai_completions: 'https://api.openai.com/v1',
	openai_responses: 'https://api.openai.com/v1',
	openai_codex_responses: 'https://chatgpt.com/backend-api/codex',
	anthropic: 'https://api.anthropic.com',
	// rig appends `/v1beta/models/...` itself; a `/v1beta` suffix here doubles it.
	gemini: 'https://generativelanguage.googleapis.com',
};
/** Session-affinity header dialect (`sessionAffinityFormat`) — the header names
 * a multi-node gateway expects for one conversation's routing key. */
const AFFINITY_FORMAT_OPTIONS = [
	{ value: 'default', label: '默认（通用组）' },
	{ value: 'openai', label: 'openai（含 session_id）' },
	{ value: 'openai-nosession', label: 'openai-nosession' },
	{ value: 'openrouter', label: 'openrouter（x-session-id）' },
	{ value: 'opencode', label: 'opencode（x-opencode-session）' },
	{ value: 'custom', label: '自定义…' },
];
/** The session-affinity switch. Unset sends to a gateway and not to a vendor's
 * own endpoint, so the default label says that instead of promising "send". */
const AFFINITY_SEND_OPTIONS = [
	{ value: 'default', label: '默认（网关发送，官方端点忽略）' },
	{ value: 'true', label: '发送' },
	{ value: 'false', label: '不发送' },
];

/** Write `value` into `obj` under whichever of `keys` already exists
 * (config files mix snake_case and camelCase aliases) — else canonical. */
function setAliased(obj: Record<string, any>, keys: string[], value: any) {
	const hit = keys.find((k) => k in obj) ?? keys[0];
	obj[hit] = value;
}

/** Normalize a model entry — `Simple` strings become `{id}` objects so the
 * editor always writes a rich entry. */
function normModel(m: any): Record<string, any> {
	return typeof m === 'string' ? { id: m } : (m ?? {});
}

/** Thinking tiers with a real wire mapping; null and blank entries are disabled. */
function mappedThinkingLevels(m: Record<string, any>) {
	const map = (m.thinking_level_map ?? m.thinkingLevelMap) as
		Record<string, unknown> | undefined;
	if (!map) return [];
	return THINKING_LEVELS.filter((level) => {
		const value = map[level.value];
		return typeof value === 'string' && value.trim() !== '';
	});
}

/** The 常规 default-model pair names a model by `provider/id`. A rename has to
 *  carry it along, or the pane loses the pick the user just made. Only a pair
 *  that actually pointed at the renamed entry is rewritten. */
async function followDefaultModelRename(
	from: { provider: string; model?: string },
	to: { provider: string; model?: string }
) {
	try {
		const prefs = await getDefaultPrefs();
		if (prefs.active_provider !== from.provider) return;
		if (from.model !== undefined && prefs.active_model !== from.model) return;
		await setDefaultPrefs({
			active_provider: to.provider,
			active_model: to.model ?? prefs.active_model ?? '',
		});
	} catch (e) {
		console.error('follow default model rename failed:', e);
	}
}

/** Split the custom header field — commas and whitespace both separate. */
const splitHeaderNames = (v: string) =>
	v
		.split(/[,\s]+/)
		.map((n) => n.trim())
		.filter(Boolean);

const numOr = (v: string) => {
	const n = Number(v);
	return v.trim() !== '' && !isNaN(n) ? n : undefined;
};
import { THINKING_LEVELS } from '@/lib/thinking';

const triOr = (v: string) =>
	v === 'true' ? true : v === 'false' ? false : undefined;

/** A titled group inside an editor dialog — keeps a long form scannable. */
function Group({
	title,
	hint,
	children,
}: {
	title: string;
	hint?: string;
	children: React.ReactNode;
}) {
	return (
		<section className="flex flex-col gap-2.5">
			<div className="flex items-baseline justify-between gap-2">
				<span
					className="text-[11px] font-semibold uppercase tracking-wide
						text-neutral-500"
				>
					{title}
				</span>
				{hint && <span className="text-[11px] text-neutral-400">{hint}</span>}
			</div>
			{children}
		</section>
	);
}

/** Scrolls inside the dialog instead of growing it past the window. */
const FORM = 'flex flex-col gap-5 p-1';

export function ModelPane({
	ov,
	reload,
	initialTab = 'model',
}: {
	initialTab?: 'model' | 'orch';
	ov: AgentOverview | null;
	reload: () => void;
}) {
	const [cfg, setCfg] = useState<Record<string, any> | null>(null);
	const [cfgPath, setCfgPath] = useState('');
	const [tab, setTab] = useState<string>(initialTab);
	const [draft, setDraft] = useState<OrchConfig>();
	// Set when the file exists but does not parse. Editing is disabled then:
	// the in-memory copy is empty, and saving it would replace the file.
	const [loadError, setLoadError] = useState<string | null>(null);
	const [busy, setBusy] = useState(false);

	// ---- add-provider dialog ----
	const [provOpen, setProvOpen] = useState(false);
	const [provKey, setProvKey] = useState('');
	const [provKind, setProvKind] = useState('openai_completions');
	const [provBase, setProvBase] = useState('');
	const [provKey_, setProvKey_] = useState(''); // api key (name clash w/ provKey)
	const [provModels, setProvModels] = useState('');
	const [provDefault, setProvDefault] = useState('');

	// ---- edit-provider dialog ----
	const [nStore, setNStore] = useState('default');
	const [nDev, setNDev] = useState('default');
	const [nEff, setNEff] = useState('default');
	const [nReplay, setNReplay] = useState('default');
	const [nTok, setNTok] = useState('');
	const [nAffinity, setNAffinity] = useState('default');
	const [nAffinityFmt, setNAffinityFmt] = useState('default');
	const [nAffinityCustom, setNAffinityCustom] = useState('');
	const [nUa, setNUa] = useState('');
	const [nHeaders, setNHeaders] = useState('');
	const [eHeaders, setEHeaders] = useState('');
	const [editProv, setEditProv] = useState<string | null>(null);
	const [eBase, setEBase] = useState('');
	const [eKind, setEKind] = useState('openai_completions');
	const [eName, setEName] = useState('');
	const [eKey, setEKey] = useState('');
	const [eDefault, setEDefault] = useState('');
	const [eStore, setEStore] = useState('default');
	const [eDevRole, setEDevRole] = useState('default');
	const [eEffort, setEEffort] = useState('default');
	const [eReplay, setEReplay] = useState('default');
	const [eMaxTok, setEMaxTok] = useState('');
	const [eAffinity, setEAffinity] = useState('default');
	const [eAffinityFmt, setEAffinityFmt] = useState('default');
	const [eAffinityCustom, setEAffinityCustom] = useState('');
	const [eUa, setEUa] = useState('');

	// ---- edit-model dialog ----
	const [editModel, setEditModel] = useState<{
		provider: string;
		index: number;
	} | null>(null);
	const [mId, setMId] = useState('');
	const [mName, setMName] = useState('');

	const [mCtx, setMCtx] = useState('');
	const [mReasoning, setMReasoning] = useState('default');
	const [mInput, setMInput] = useState('');
	const [mThink, setMThink] = useState<Record<string, string>>({});
	const [mFast, setMFast] = useState(() => fastModeDraft());
	const [mUltraFast, setMUltraFast] = useState(() => fastModeDraft());

	const loadCfg = () => {
		void getAppConfig()
			.then((ac) => {
				setCfg(ac.config as any);
				setCfgPath(ac.path ?? '');
				setLoadError(ac.load_error ?? null);
			})
			.catch(() => {});
	};
	useEffect(loadCfg, []);

	const persist = async (next: Record<string, any>) => {
		if (loadError) {
			toast.error('配置文件无法解析，已禁止保存', { description: loadError });
			return false;
		}
		setBusy(true);
		try {
			await saveAppConfig(next);
			setCfg(next);
			reload();
			return true;
		} catch (e) {
			toast.error('保存失败', { description: String(e) });
			return false;
		} finally {
			setBusy(false);
		}
	};

	/* ---------- provider: add ---------- */
	const submitAddProvider = async () => {
		if (!provKey.trim() || !provBase.trim() || !cfg) return;
		const k = provKey.trim();
		// Names keep the case they were typed in; only the clash check ignores it,
		// so `DeepSeek` and `deepseek` cannot both exist.
		if (
			Object.keys(cfg.providers ?? {}).some(
				(x) => x.toLowerCase() === k.toLowerCase()
			)
		) {
			toast.error('该提供商已存在');
			return;
		}
		const models = provModels
			.split(',')
			.map((m) => m.trim())
			.filter(Boolean);
		const p: Record<string, any> = {
			kind: provKind,
			base_url: provBase.trim(),
			api_key: provKey_.trim(),
			models,
		};
		if (provDefault.trim()) p.default_model = provDefault.trim();
		if (nUa.trim()) p.user_agent = nUa.trim();
		const customNames = splitHeaderNames(nAffinityCustom);
		if (nAffinityFmt === 'custom' && customNames.length) {
			p.session_affinity_headers = customNames;
		}
		const c: Record<string, unknown> = {};
		if (nStore !== 'default') c.supports_store = nStore === 'true';
		if (nDev !== 'default') c.supports_developer_role = nDev === 'true';
		if (nEff !== 'default') c.supports_reasoning_effort = nEff === 'true';
		if (nReplay !== 'default') {
			c.requires_reasoning_content_on_assistant_messages = nReplay === 'true';
		}
		if (nTok.trim()) c.max_tokens_field = nTok.trim();
		if (nAffinity !== 'default')
			c.send_session_affinity_headers = nAffinity === 'true';
		if (nAffinityFmt !== 'default' && nAffinityFmt !== 'custom') {
			c.session_affinity_format = nAffinityFmt;
		}
		if (Object.keys(c).length) p.compat = c;
		if (nHeaders.trim()) {
			try {
				p.headers = JSON.parse(nHeaders);
			} catch {
				toast.error('headers JSON 解析失败 — 已忽略');
			}
		}
		const next = { ...cfg, providers: { ...(cfg.providers ?? {}), [k]: p } };
		if (await persist(next)) {
			toast.success('已添加 API');
			setProvOpen(false);
			setProvKey('');
			setProvBase('');
			setProvKey_('');
			setProvModels('');
			setProvDefault('');
			setNStore('default');
			setNDev('default');
			setNEff('default');
			setNReplay('default');
			setNTok('');
			setNAffinity('default');
			setNAffinityFmt('default');
			setNAffinityCustom('');
			setNUa('');
			setNHeaders('');
		}
	};

	/* ---------- provider: edit ---------- */
	const openEditProv = (key: string) => {
		const p = cfg?.providers?.[key];
		if (!p) return;
		setEditProv(key);
		setEName(key);
		setEBase(p.base_url ?? p.baseUrl ?? '');
		setEKind(p.kind ?? p.type ?? p.api ?? 'openai_completions');
		setEKey(p.api_key ?? p.apiKey ?? '');
		setEDefault(p.default_model ?? p.defaultModel ?? '');
		const c = p.compat ?? {};
		const tri = (v: any) =>
			v === true ? 'true' : v === false ? 'false' : 'default';
		setEStore(tri(c.supports_store ?? c.supportsStore));
		setEDevRole(tri(c.supports_developer_role ?? c.supportsDeveloperRole));
		setEEffort(tri(c.supports_reasoning_effort ?? c.supportsReasoningEffort));
		setEReplay(
			tri(
				c.requires_reasoning_content_on_assistant_messages ??
					c.requiresReasoningContentOnAssistantMessages
			)
		);
		setEMaxTok(c.max_tokens_field ?? c.maxTokensField ?? '');
		setEAffinity(
			tri(c.send_session_affinity_headers ?? c.sendSessionAffinityHeaders)
		);
		// A provider that named its own headers gets the 自定义 row, however its
		// `sessionAffinityFormat` reads.
		const customNames: string[] =
			p.session_affinity_headers ?? p.sessionAffinityHeaders ?? [];
		setEAffinityFmt(
			customNames.length
				? 'custom'
				: (c.session_affinity_format ?? c.sessionAffinityFormat ?? 'default')
		);
		setEAffinityCustom(customNames.join(', '));
		setEUa(p.user_agent ?? p.userAgent ?? '');
		setEHeaders(p.headers ? JSON.stringify(p.headers) : '');
	};

	const submitEditProv = async () => {
		if (!editProv || !cfg) return;
		const oldKey = editProv;
		const newKey = eName.trim();
		if (!newKey) {
			toast.error('名称不能为空');
			return;
		}
		// Case-only renames (`deepseek` → `DeepSeek`) are allowed; any OTHER key
		// that differs only by case is a clash.
		const clash = Object.keys(cfg.providers ?? {}).some(
			(k) => k !== oldKey && k.toLowerCase() === newKey.toLowerCase()
		);
		if (clash) {
			toast.error('该名称已存在');
			return;
		}
		const p = { ...cfg.providers[oldKey] };
		setAliased(p, ['base_url', 'baseUrl'], eBase.trim());
		p.kind = eKind;
		setAliased(p, ['api_key', 'apiKey'], eKey.trim());
		setAliased(p, ['default_model', 'defaultModel'], eDefault.trim() || null);
		const compat = { ...(p.compat ?? {}) };
		const put = (k: string, ck: string, v: string) => {
			// Drop both spellings first: leaving the alias behind writes the same
			// compat key twice, and the loader rejects the duplicate.
			delete compat[k];
			delete compat[ck];
			const t = triOr(v);
			if (t !== undefined) compat[k] = t;
		};
		put('supports_store', 'supportsStore', eStore);
		put('supports_developer_role', 'supportsDeveloperRole', eDevRole);
		put('supports_reasoning_effort', 'supportsReasoningEffort', eEffort);
		put(
			'requires_reasoning_content_on_assistant_messages',
			'requiresReasoningContentOnAssistantMessages',
			eReplay
		);
		put(
			'send_session_affinity_headers',
			'sendSessionAffinityHeaders',
			eAffinity
		);
		const mt = eMaxTok.trim();
		delete compat.max_tokens_field;
		delete compat.maxTokensField;
		if (mt) compat.max_tokens_field = mt;
		const fmt = eAffinityFmt.trim();
		delete compat.session_affinity_format;
		delete compat.sessionAffinityFormat;
		if (fmt && fmt !== 'default' && fmt !== 'custom') {
			compat.session_affinity_format = fmt;
		}
		if (Object.keys(compat).length) p.compat = compat;
		else delete p.compat;
		setAliased(p, ['user_agent', 'userAgent'], eUa.trim() || null);
		delete p.session_affinity_headers;
		delete p.sessionAffinityHeaders;
		const customNames = splitHeaderNames(eAffinityCustom);
		if (fmt === 'custom' && customNames.length) {
			p.session_affinity_headers = customNames;
		}
		if (eHeaders.trim()) {
			try {
				p.headers = JSON.parse(eHeaders);
			} catch {
				toast.error('headers JSON 解析失败 — 已忽略');
			}
		} else {
			delete p.headers;
		}
		// Rename: rebuild the map in place so the provider keeps its position,
		// then rewrite every key reference (active provider, fallback chain).
		const providers: Record<string, any> = {};
		for (const [k, v] of Object.entries(cfg.providers ?? {})) {
			providers[k === oldKey ? newKey : k] = k === oldKey ? p : v;
		}
		// The api_key comes back masked; the backend restores it by id, so a
		// renamed provider has to name the id its key is stored under.
		if (newKey !== oldKey) p.renamed_from = oldKey;
		const renameRef = (k: string) => (k === oldKey ? newKey : k);
		const next: Record<string, any> = { ...cfg, providers };
		if (oldKey !== newKey && cfg.orch)
			next.orch = renameOrch(
				cfg.orch,
				{ provider: oldKey },
				{ provider: newKey }
			);
		if (typeof cfg.active_provider === 'string')
			next.active_provider = renameRef(cfg.active_provider);
		if (typeof cfg.activeProvider === 'string')
			next.activeProvider = renameRef(cfg.activeProvider);
		const chain = cfg.fallback_chain ?? cfg.fallbackChain;
		if (Array.isArray(chain)) {
			const renamed = chain.map(renameRef);
			if (cfg.fallback_chain !== undefined) next.fallback_chain = renamed;
			if (cfg.fallbackChain !== undefined) next.fallbackChain = renamed;
		}
		if (await persist(next)) {
			toast.success('已保存');
			setEditProv(null);
			if (newKey !== oldKey) {
				setDraft((value) =>
					renameOrch(value, { provider: oldKey }, { provider: newKey })
				);
				await followDefaultModelRename(
					{ provider: oldKey },
					{ provider: newKey }
				);
				// Re-read so the one-shot `renamed_from` marker never rides a later save.
				loadCfg();
			}
		}
	};

	const deleteProv = async () => {
		if (!editProv || !cfg) return;
		const providers = { ...cfg.providers };
		delete providers[editProv];
		if (await persist({ ...cfg, providers })) {
			toast.success('已删除提供商');
			setEditProv(null);
		}
	};

	/* ---------- model: edit ---------- */
	const openEditModel = (provider: string, index: number) => {
		// index == models.length → NEW model (empty form); existing → prefilled.
		const m = normModel(cfg?.providers?.[provider]?.models?.[index]);
		setEditModel({ provider, index });
		setMId(m.id ?? '');
		setMName(m.name ?? '');

		setMCtx(m.context_window != null ? String(m.context_window) : '');
		setMReasoning(
			m.reasoning === true
				? 'true'
				: m.reasoning === false
					? 'false'
					: 'default'
		);
		setMInput(Array.isArray(m.input) ? m.input.join(', ') : '');
		const t = m.thinking_level_map ?? m.thinkingLevelMap ?? {};
		const providerKind = cfg?.providers?.[provider]?.kind;
		setMThink(
			Object.fromEntries(
				THINKING_LEVELS.map((l) => [l.value, t[l.value] ?? ''])
			)
		);
		setMFast(fastModeDraft(m.fastMode ?? m.fast_mode, providerKind));
		setMUltraFast(
			fastModeDraft(
				m.ultraFastMode ?? m.ultra_fast_mode,
				providerKind,
				'ultra_fast'
			)
		);
	};

	const submitEditModel = async () => {
		if (!editModel || !cfg) return;
		const fast = validateFastMode(mFast);
		const ultra = validateFastMode(mUltraFast, 'Ultra Fast');
		if (fast.error || ultra.error) return;
		const p = { ...cfg.providers[editModel.provider] };
		const models = [...(p.models ?? [])];
		const m = { ...normModel(models[editModel.index]) };
		const oldId: string | undefined = m.id;
		const id = mId.trim();
		if (!id) return;
		m.id = id;
		for (const [primary, alias, profile] of [
			['fastMode', 'fast_mode', fast.config],
			['ultraFastMode', 'ultra_fast_mode', ultra.config],
		] as const) {
			if (profile) setAliased(m, [primary, alias], profile);
			else {
				delete m[primary];
				delete m[alias];
			}
		}
		if (mName.trim()) m.name = mName.trim();
		else delete m.name;

		const cw = numOr(mCtx);
		if (cw !== undefined) m.context_window = cw;
		else delete m.context_window;
		const r = triOr(mReasoning);
		if (r !== undefined) m.reasoning = r;
		else delete m.reasoning;
		const inputs = mInput
			.split(',')
			.map((x) => x.trim())
			.filter(Boolean);
		if (inputs.length) m.input = inputs;
		else delete m.input;
		const tlm: Record<string, string> = {};
		for (const l of THINKING_LEVELS) {
			const v = (mThink[l.value] ?? '').trim();
			if (v) tlm[l.value] = v;
		}
		if (Object.keys(tlm).length) m.thinking_level_map = tlm;
		else delete m.thinking_level_map;
		models[editModel.index] = m;
		const next = {
			...cfg,
			...(oldId && cfg.orch
				? {
						orch: renameOrch(
							cfg.orch,
							{ provider: editModel.provider, model: oldId },
							{ model: id }
						),
					}
				: {}),
			providers: { ...cfg.providers, [editModel.provider]: { ...p, models } },
		};
		if (await persist(next)) {
			if (oldId && oldId !== id) {
				setDraft((value) =>
					renameOrch(
						value,
						{ provider: editModel.provider, model: oldId },
						{ model: id }
					)
				);
				await followDefaultModelRename(
					{ provider: editModel.provider, model: oldId },
					{ provider: editModel.provider, model: id }
				);
			}
			toast.success('已保存');
			setEditModel(null);
		}
	};

	const isNewModel =
		editModel !== null &&
		editModel.index >=
			(cfg?.providers?.[editModel.provider]?.models ?? []).length;

	const deleteModel = async () => {
		if (!editModel || !cfg) return;
		const p = { ...cfg.providers[editModel.provider] };
		const models = [...(p.models ?? [])];
		models.splice(editModel.index, 1);
		const next = {
			...cfg,
			providers: { ...cfg.providers, [editModel.provider]: { ...p, models } },
		};
		if (await persist(next)) {
			toast.success('已删除模型');
			setEditModel(null);
		}
	};

	/* ---------- fallback chain ---------- */
	// Global, ordered degrade chain (config `fallback_chain`). Stored as plain
	// names. The picker offers configured providers not yet in the chain. The
	// backend additionally drops whichever entry equals the session's own
	// primary, so a listed primary is harmless: it is skipped at runtime.
	const chain: string[] = Array.isArray(cfg?.fallback_chain)
		? cfg!.fallback_chain
		: Array.isArray(cfg?.fallbackChain)
			? cfg!.fallbackChain
			: [];
	const chainKey =
		cfg?.fallback_chain !== undefined || cfg?.fallbackChain === undefined
			? 'fallback_chain'
			: 'fallbackChain';
	const saveChain = (next: string[]) => {
		if (!cfg || busy || loadError) return;
		void persist({ ...cfg, [chainKey]: next });
	};

	/* ---------- render ---------- */
	const active = ov?.model;
	const provEntries = Object.entries(cfg?.providers ?? {});
	const TRI_OPTS = [
		{ value: 'default', label: '默认（省略）' },
		{ value: 'true', label: '是' },
		{ value: 'false', label: '否' },
	];

	return (
		<Tabs value={tab} onValueChange={setTab} className="min-w-0">
			<TabsList aria-label="模型设置" className="text-neutral-600">
				<TabsTrigger value="model" className="gap-1.5 text-xs">
					<Bot aria-hidden="true" className="size-3.5" />
					模型
				</TabsTrigger>
				<TabsTrigger value="orch" className="gap-1.5 text-xs">
					<GitFork aria-hidden="true" className="size-3.5" />
					编排器
				</TabsTrigger>
			</TabsList>
			{loadError && (
				<div
					className="rounded-xl border border-red-200 bg-red-50 px-4 py-3
						text-xs text-red-700"
				>
					<div className="font-medium">
						配置文件无法解析，已禁止编辑以免覆盖原文件
					</div>
					<div className="mt-1 break-all font-mono text-[11px]">
						{loadError}
					</div>
				</div>
			)}
			<TabsContent value="model" className="mt-5 min-w-0 space-y-3">
				<div className="flex items-center justify-between gap-3">
					<span
						className="text-sm font-semibold text-neutral-900"
						title={cfgPath || undefined}
					>
						模型提供商
					</span>
					<Button
						size="sm"
						variant="outline"
						className="h-7 shrink-0 gap-1 text-xs"
						disabled={!!loadError || busy}
						onClick={() => setProvOpen(true)}
					>
						<Plus className="h-3.5 w-3.5" /> 添加 API
					</Button>
				</div>

				{!cfg ? (
					// Only the provider list waits on the config; the header above is
					// usable straight away.
					<SkeletonKvList rows={2} />
				) : provEntries.length ? (
					provEntries.map(([pk, p]: [string, any]) => {
						const models: any[] = p.models ?? [];
						const kind = p.kind ?? p.type ?? p.api ?? 'openai_completions';
						const protocol =
							KIND_OPTIONS.find((option) => option.value === kind)?.label ??
							kind;
						return (
							<KvList key={pk}>
								<div
									className="flex min-w-0 items-start gap-3 border-b
										border-hairline px-4 py-3.5"
								>
									<ItemIcon>
										<Cpu aria-hidden="true" className="size-4" />
									</ItemIcon>
									<div className="flex min-w-0 flex-1 flex-col gap-1">
										<div className="flex min-w-0 flex-wrap items-center gap-1.5">
											<TruncatedText
												className="min-w-0 truncate text-sm font-semibold
													text-neutral-900"
												text={pk}
											/>
											{pk === active?.active_provider && (
												<Tag tone="success">使用中</Tag>
											)}
										</div>
										<div className="flex min-w-0 items-center gap-2">
											<Tag>{protocol}</Tag>
											<Tag className="tabular-nums">{models.length} 个模型</Tag>
											{(p.base_url ?? p.baseUrl) && (
												<span
													className="min-w-0 flex-1 truncate font-mono
														text-[11px] text-neutral-500"
													title={p.base_url ?? p.baseUrl}
												>
													{p.base_url ?? p.baseUrl}
												</span>
											)}
										</div>
									</div>
									<TooltipSimple content="编辑提供商" side="top">
										<Button
											size="sm"
											variant="ghost"
											aria-label="编辑提供商"
											className="h-7 w-7 shrink-0 p-0 text-neutral-500"
											onClick={() => openEditProv(pk)}
										>
											<SquarePen className="h-3.5 w-3.5" />
										</Button>
									</TooltipSimple>
								</div>
								<KvListContent className="dark:divide-[var(--husk-border)]">
									{models.map((raw: any, i: number) => {
										const entry = normModel(raw);
										const m = {
											...entry,
											...(p.modelOverrides ?? p.model_overrides)?.[entry.id],
										};
										const isActive =
											pk === active?.active_provider &&
											m.id === active?.active_model;
										const thinkLvls = mappedThinkingLevels(m);
										const inputs: string[] = Array.isArray(m.input)
											? m.input.filter(
													(value: unknown): value is string =>
														typeof value === 'string' && value.trim() !== ''
												)
											: [];
										const supportsThinking =
											m.reasoning === true || thinkLvls.length > 0;
										const thinkingDescription = thinkLvls.length
											? `思考 ${thinkLvls.map((l) => l.label).join('/')}`
											: '支持思考';
										const fast = !!(m.fast_mode || m.fastMode);
										const ultraFast = !!(m.ultra_fast_mode || m.ultraFastMode);
										const meta = [
											m.name && m.name !== m.id ? m.id : null,
											m.context_window
												? `${(m.context_window / 1000).toFixed(0)}k 上下文`
												: null,
											inputs.length ? `输入 ${inputs.join('/')}` : null,
											supportsThinking
												? thinkingDescription
												: m.reasoning === false
													? '无思考'
													: null,
											fast && 'Fast',
											ultraFast && 'Ultra Fast',
										].filter((x): x is string => !!x);
										const hasCapabilities =
											!!m.context_window ||
											inputs.length > 0 ||
											supportsThinking ||
											fast ||
											ultraFast;
										return (
											<button
												type="button"
												key={m.id ?? i}
												title={meta.join('\n') || undefined}
												onClick={() => openEditModel(pk, i)}
												className="group flex w-full min-w-0 cursor-pointer
													items-center gap-3 py-2.5 pl-5 pr-4 text-left
													transition-colors
													hover:bg-[color-mix(in_srgb,var(--husk-n50)_40%,transparent)]
													focus-visible:bg-[color-mix(in_srgb,var(--husk-n50)_40%,transparent)]"
											>
												<Bot
													aria-hidden="true"
													className="size-3.5 shrink-0 text-neutral-600"
												/>
												<span className="flex min-w-0 flex-1 flex-col gap-0.5">
													<span className="flex min-w-0 items-center gap-1.5">
														<span
															className="truncate text-[13px] font-medium
																text-neutral-800"
														>
															{m.name || m.id}
														</span>
														{isActive && <Tag tone="success">当前</Tag>}
													</span>
													{m.name && m.name !== m.id && (
														<span
															className="truncate font-mono text-[11px]
																text-neutral-500"
														>
															{m.id}
														</span>
													)}
												</span>
												{hasCapabilities && (
													<span
														className="flex max-w-[45%] shrink-0 items-center
															gap-2 text-xs text-neutral-500"
													>
														{m.context_window ? (
															<span className="shrink-0 tabular-nums">
																{+(m.context_window / 1000).toFixed(1)}k
															</span>
														) : null}
														{inputs.map((value, index) => {
															const key = value.trim().toLowerCase();
															const Icon =
																key === 'image'
																	? Image
																	: key === 'text'
																		? FileText
																		: Layers;
															const label =
																key === 'image'
																	? '图片输入'
																	: key === 'text'
																		? '文本输入'
																		: `输入 ${value}`;
															return (
																<span
																	key={`${value}-${index}`}
																	role="img"
																	aria-label={label}
																	className="inline-flex shrink-0 items-center"
																>
																	<Icon
																		aria-hidden="true"
																		className="size-3.5 shrink-0"
																	/>
																</span>
															);
														})}
														{supportsThinking ? (
															<span
																role="img"
																aria-label={thinkingDescription}
																className="flex min-w-0 items-center gap-1"
															>
																<Brain
																	aria-hidden="true"
																	className="size-3.5 shrink-0"
																/>
															</span>
														) : null}
														{fast ? (
															<span
																role="img"
																aria-label="Fast"
																className="inline-flex shrink-0 items-center
																	text-purple-700 dark:text-purple-300"
															>
																<Zap
																	aria-hidden="true"
																	className="size-3.5 shrink-0"
																/>
															</span>
														) : null}
														{ultraFast ? (
															<span
																role="img"
																aria-label="Ultra Fast"
																className="inline-flex shrink-0 items-center
																	text-purple-700 dark:text-purple-300"
															>
																<Zap
																	aria-hidden="true"
																	className="size-3.5 shrink-0"
																/>
																<Zap
																	aria-hidden="true"
																	className="-ml-1 size-3.5 shrink-0"
																/>
															</span>
														) : null}
													</span>
												)}
												<SquarePen
													aria-hidden="true"
													className="size-3.5 shrink-0 text-neutral-600"
												/>
											</button>
										);
									})}
									{models.length === 0 && (
										<div className="px-5 py-3 text-xs text-neutral-500">
											尚未添加模型
										</div>
									)}
									<button
										type="button"
										onClick={() => openEditModel(pk, models.length)}
										className="flex w-full cursor-pointer items-center gap-2
											px-5 py-2.5 text-xs text-neutral-600 transition-colors
											hover:bg-[color-mix(in_srgb,var(--husk-n50)_40%,transparent)]
											hover:text-neutral-800"
									>
										<Plus className="h-3.5 w-3.5" /> 添加模型
									</button>
								</KvListContent>
							</KvList>
						);
					})
				) : (
					<KvList>
						<EmptyState
							icon={<Cpu className="h-4 w-4" />}
							title="暂无模型提供商"
							description="接入 OpenAI、Anthropic、Gemini 或兼容端点后即可选择模型"
							action={
								<Button
									size="sm"
									variant="outline"
									className="h-7 gap-1 text-xs"
									disabled={!!loadError}
									onClick={() => setProvOpen(true)}
								>
									<Plus className="h-3.5 w-3.5" /> 添加 API
								</Button>
							}
						/>
					</KvList>
				)}

				<div className="mt-3">
					<FallbackChain
						chain={chain}
						providers={cfg?.providers ?? {}}
						loading={!cfg}
						busy={busy}
						disabled={!!loadError}
						onChange={saveChain}
						onAddProvider={() => setProvOpen(true)}
					/>
				</div>
			</TabsContent>
			<TabsContent
				value="orch"
				forceMount
				className="mt-5 min-w-0 data-[state=inactive]:hidden"
				hidden={tab !== 'orch'}
			>
				{!cfg ? (
					<SkeletonKvList rows={5} />
				) : (
					!loadError && (
						<OrchSettings
							providers={cfg.providers ?? {}}
							config={cfg.orch}
							draft={draft}
							setDraft={setDraft}
							busy={busy}
							onShowModels={() => setTab('model')}
							save={(orch, providers) => persist({ ...cfg, providers, orch })}
						/>
					)
				)}
			</TabsContent>
			{/* ======== 添加 API ======== */}
			<FormDialog
				open={provOpen}
				onOpenChange={setProvOpen}
				title="添加 API"
				submitLabel="添加"
				busy={busy}
				disabled={!provKey.trim() || !provBase.trim()}
				onSubmit={() => void submitAddProvider()}
			>
				<ScrollBody className="max-h-[60vh]" contentClassName={FORM}>
					<Group title="连接">
						<div className="grid grid-cols-2 gap-3">
							<Field label="名称（唯一标识）">
								<Input
									value={provKey}
									onChange={(e) => setProvKey(e.target.value)}
									placeholder="openai / anthropic / …"
									className="h-8 font-mono text-xs"
								/>
							</Field>
							<Field label="类型">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={provKind}
									onChange={(v) => {
										setProvKind(v);
										if (!provBase.trim() && DEFAULT_BASES[v])
											setProvBase(DEFAULT_BASES[v]);
									}}
									options={KIND_OPTIONS}
								/>
							</Field>
						</div>
						<Field label="Base URL">
							<Input
								value={provBase}
								onChange={(e) => setProvBase(e.target.value)}
								placeholder="https://api.openai.com/v1"
								className="h-8 font-mono text-xs"
							/>
						</Field>
						<Field label="API Key（支持 env:VAR 引用）">
							<ApiKeyInput
								key={String(provOpen)}
								value={provKey_}
								onChange={setProvKey_}
							/>
						</Field>
					</Group>
					<Group title="模型">
						<Field label="模型列表（逗号分隔的模型 ID）">
							<Input
								value={provModels}
								onChange={(e) => setProvModels(e.target.value)}
								placeholder="gpt-5.4, gpt-5-mini"
								className="h-8 font-mono text-xs"
							/>
						</Field>
						<Field label="默认模型（可选）">
							<Input
								value={provDefault}
								onChange={(e) => setProvDefault(e.target.value)}
								placeholder="默认同第一个模型"
								className="h-8 font-mono text-xs"
							/>
						</Field>
					</Group>
					<AdvancedFields label="兼容性与请求头">
						<div className="grid grid-cols-2 gap-3">
							<Field label="supports_store">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={nStore}
									onChange={setNStore}
									options={TRI_OPTS}
								/>
							</Field>
							<Field label="supports_developer_role">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={nDev}
									onChange={setNDev}
									options={TRI_OPTS}
								/>
							</Field>
							<Field label="supports_reasoning_effort">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={nEff}
									onChange={setNEff}
									options={TRI_OPTS}
								/>
							</Field>
							<Field label="requires_reasoning_content_on_assistant_messages">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={nReplay}
									onChange={setNReplay}
									options={TRI_OPTS}
								/>
							</Field>
							<Field label="max_tokens_field">
								<Input
									value={nTok}
									onChange={(e) => setNTok(e.target.value)}
									placeholder="max_tokens"
									className="h-8 font-mono text-xs"
								/>
							</Field>
							<Field label="send_session_affinity_headers">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={nAffinity}
									onChange={setNAffinity}
									options={AFFINITY_SEND_OPTIONS}
								/>
							</Field>
							<Field label="session_affinity_format">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={nAffinityFmt}
									onChange={setNAffinityFmt}
									options={AFFINITY_FORMAT_OPTIONS}
								/>
							</Field>
						</div>
						{nAffinityFmt === 'custom' && (
							<Field label="自定义请求头名（逗号或空格分隔）">
								<Input
									value={nAffinityCustom}
									onChange={(e) => setNAffinityCustom(e.target.value)}
									placeholder="x-acme-session, x-acme-conv"
									className="h-8 font-mono text-xs"
								/>
							</Field>
						)}
						<Field label="User-Agent（可选，默认 husk/版本）">
							<Input
								value={nUa}
								onChange={(e) => setNUa(e.target.value)}
								placeholder="my-coding-agent/1.0"
								className="h-8 font-mono text-xs"
							/>
						</Field>
						<Field label="请求头 JSON（可选）">
							<Textarea
								value={nHeaders}
								onChange={(e) => setNHeaders(e.target.value)}
								rows={3}
								placeholder={'{\n  "X-Title": "my-app"\n}'}
								className="max-h-40 font-mono text-xs"
							/>
						</Field>
					</AdvancedFields>
				</ScrollBody>
			</FormDialog>

			{/* ======== 编辑提供商 ======== */}
			<FormDialog
				open={editProv !== null}
				onOpenChange={(o: boolean) => !o && setEditProv(null)}
				title="编辑提供商"
				submitLabel="保存"
				busy={busy}
				onSubmit={() => void submitEditProv()}
				secondary={
					<DeleteButton
						variant="text"
						label="删除提供商"
						confirmDescription={`确定要删除提供商「${editProv ?? ''}」吗？其下所有模型配置会一并移除，此操作无法撤销。`}
						busy={busy}
						onConfirm={() => void deleteProv()}
					/>
				}
			>
				<ScrollBody className="max-h-[60vh]" contentClassName={FORM}>
					<Group title="连接">
						<div className="grid grid-cols-2 gap-3">
							<Field label="名称（唯一标识）">
								<Input
									value={eName}
									onChange={(e) => setEName(e.target.value)}
									placeholder="openai / anthropic / …"
									className="h-8 font-mono text-xs"
								/>
							</Field>
							<Field label="类型">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={eKind}
									onChange={setEKind}
									options={KIND_OPTIONS}
								/>
							</Field>
						</div>
						<Field label="Base URL">
							<Input
								value={eBase}
								onChange={(e) => setEBase(e.target.value)}
								className="h-8 font-mono text-xs"
							/>
						</Field>
						<Field label="API Key">
							<ApiKeyInput
								key={editProv}
								value={eKey}
								onChange={setEKey}
								provider={editProv ?? undefined}
							/>
						</Field>
					</Group>
					<Group title="模型">
						<Field label="默认模型">
							<Input
								value={eDefault}
								onChange={(e) => setEDefault(e.target.value)}
								className="h-8 font-mono text-xs"
							/>
						</Field>
					</Group>
					<AdvancedFields label="兼容性与请求头">
						<div className="grid grid-cols-2 gap-3">
							<Field label="supports_store">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={eStore}
									onChange={setEStore}
									options={TRI_OPTS}
								/>
							</Field>
							<Field label="supports_developer_role">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={eDevRole}
									onChange={setEDevRole}
									options={TRI_OPTS}
								/>
							</Field>
							<Field label="supports_reasoning_effort">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={eEffort}
									onChange={setEEffort}
									options={TRI_OPTS}
								/>
							</Field>
							<Field label="requires_reasoning_content_on_assistant_messages">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={eReplay}
									onChange={setEReplay}
									options={TRI_OPTS}
								/>
							</Field>
							<Field label="max_tokens_field">
								<Input
									value={eMaxTok}
									onChange={(e) => setEMaxTok(e.target.value)}
									placeholder="max_tokens"
									className="h-8 font-mono text-xs"
								/>
							</Field>
							<Field label="send_session_affinity_headers">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={eAffinity}
									onChange={setEAffinity}
									options={AFFINITY_SEND_OPTIONS}
								/>
							</Field>
							<Field label="session_affinity_format">
								<SettingSelect
									triggerClassName="w-full min-w-0"
									value={eAffinityFmt}
									onChange={setEAffinityFmt}
									options={AFFINITY_FORMAT_OPTIONS}
								/>
							</Field>
						</div>
						{eAffinityFmt === 'custom' && (
							<Field label="自定义请求头名（逗号或空格分隔）">
								<Input
									value={eAffinityCustom}
									onChange={(e) => setEAffinityCustom(e.target.value)}
									placeholder="x-acme-session, x-acme-conv"
									className="h-8 font-mono text-xs"
								/>
							</Field>
						)}
						<Field label="User-Agent（可选，留空沿用 husk/版本）">
							<Input
								value={eUa}
								onChange={(e) => setEUa(e.target.value)}
								placeholder="my-coding-agent/1.0"
								className="h-8 font-mono text-xs"
							/>
						</Field>
						<Field label="请求头 JSON（可选，留空清除）">
							<Textarea
								value={eHeaders}
								onChange={(e) => setEHeaders(e.target.value)}
								rows={3}
								placeholder={'{\n  "X-Title": "my-app"\n}'}
								className="max-h-40 font-mono text-xs"
							/>
						</Field>
					</AdvancedFields>
				</ScrollBody>
			</FormDialog>

			{/* ======== 编辑模型 ======== */}
			<FormDialog
				open={editModel !== null}
				onOpenChange={(o: boolean) => !o && setEditModel(null)}
				title={isNewModel ? '新建模型' : '编辑模型'}
				submitLabel={isNewModel ? '添加' : '保存'}
				busy={busy}
				disabled={
					!mId.trim() ||
					!!validateFastMode(mFast).error ||
					!!validateFastMode(mUltraFast).error
				}
				onSubmit={() => void submitEditModel()}
				secondary={
					isNewModel ? undefined : (
						<DeleteButton
							variant="text"
							label="删除模型"
							confirmDescription={`确定要删除模型「${mId.trim()}」吗？此操作无法撤销。`}
							busy={busy}
							onConfirm={() => void deleteModel()}
						/>
					)
				}
			>
				<ScrollBody className="max-h-[60vh]" contentClassName={FORM}>
					<Group title="标识">
						<div className="grid grid-cols-2 gap-3">
							<Field label="模型 ID">
								<Input
									value={mId}
									onChange={(e) => setMId(e.target.value)}
									className="h-8 font-mono text-xs"
								/>
							</Field>
							<Field label="显示名">
								<Input
									value={mName}
									onChange={(e) => setMName(e.target.value)}
									className="h-8 text-xs"
								/>
							</Field>
						</div>
					</Group>
					<FastModeFields value={mFast} onChange={setMFast} />
					<FastModeFields
						label="Ultra Fast"
						value={mUltraFast}
						onChange={setMUltraFast}
					/>
					<Group title="能力">
						<div className="grid grid-cols-2 gap-3">
							<Field label="上下文窗口（tokens）">
								<Input
									value={mCtx}
									onChange={(e) => setMCtx(e.target.value)}
									placeholder="262144"
									className="h-8 font-mono text-xs"
								/>
							</Field>
							<Field label="推理/思考支持">
								<SettingSelect
									value={mReasoning}
									onChange={setMReasoning}
									options={TRI_OPTS}
									triggerClassName="w-full min-w-0"
								/>
							</Field>
						</div>
						<Field label="输入模态（逗号分隔）">
							<Input
								value={mInput}
								onChange={(e) => setMInput(e.target.value)}
								placeholder="text, image"
								className="h-8 font-mono text-xs"
							/>
						</Field>
					</Group>
					<AdvancedFields label="思考等级映射">
						<div className="grid grid-cols-2 gap-3">
							{THINKING_LEVELS.map((l) => (
								<Field key={l.value} label={l.label}>
									<Input
										value={mThink[l.value] ?? ''}
										onChange={(e) =>
											setMThink({ ...mThink, [l.value]: e.target.value })
										}
										placeholder={l.value}
										className="h-8 font-mono text-xs"
									/>
								</Field>
							))}
						</div>
						<p className="text-[11px] text-neutral-500">
							思考等级映射：留空 = 不映射（按提供商默认传参）
						</p>
					</AdvancedFields>
				</ScrollBody>
			</FormDialog>
		</Tabs>
	);
}
