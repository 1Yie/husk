/** Shared provider protocol metadata and onboarding/settings presets. */

/** Provider kinds the config schema accepts — labeled by their real API
 * names (openai_completions IS the Chat Completions API). */
export const KIND_OPTIONS = [
	{ value: 'openai_completions', label: 'OpenAI Chat Completions' },
	{ value: 'openai_responses', label: 'OpenAI Responses' },
	{ value: 'openai_codex_responses', label: 'OpenAI Codex (WebSocket)' },
	{ value: 'anthropic', label: 'Anthropic (Claude)' },
	{ value: 'gemini', label: 'Google Gemini' },
];

export const DEFAULT_BASES: Record<string, string> = {
	openai_completions: 'https://api.openai.com/v1',
	openai_responses: 'https://api.openai.com/v1',
	openai_codex_responses: 'https://chatgpt.com/backend-api/codex',
	anthropic: 'https://api.anthropic.com',
	// rig appends `/v1beta/models/...` itself; a `/v1beta` suffix here doubles it.
	gemini: 'https://generativelanguage.googleapis.com',
};

export interface ProviderPreset {
	id: string;
	label: string;
	description: string;
	defaultKey: string;
	kind: string;
	/** Compatible protocol kinds for this preset; omitted allows every kind in `KIND_OPTIONS`. */
	supportedKinds?: readonly string[];
	/** Per-protocol default Base URLs when a preset supports multiple endpoints. */
	kindBaseUrls?: Readonly<Record<string, string>>;
	baseUrl: string;
	apiKeyPlaceholder: string;
	customProtocol?: boolean;
}

export const PROVIDER_PRESETS: readonly ProviderPreset[] = [
	{
		id: 'openai',
		label: 'OpenAI',
		description: 'Responses / Chat / Codex 接口',
		defaultKey: 'openai',
		kind: 'openai_responses',
		supportedKinds: [
			'openai_responses',
			'openai_completions',
			'openai_codex_responses',
		],
		kindBaseUrls: {
			openai_responses: 'https://api.openai.com/v1',
			openai_completions: 'https://api.openai.com/v1',
			openai_codex_responses: 'https://chatgpt.com/backend-api/codex',
		},
		baseUrl: 'https://api.openai.com/v1',
		apiKeyPlaceholder: '输入 API Key 或 env:OPENAI_API_KEY',
	},
	{
		id: 'anthropic',
		label: 'Anthropic',
		description: 'Claude Messages 官方接口',
		defaultKey: 'anthropic',
		kind: 'anthropic',
		supportedKinds: ['anthropic'],
		baseUrl: 'https://api.anthropic.com',
		apiKeyPlaceholder: '输入 API Key 或 env:ANTHROPIC_API_KEY',
	},
	{
		id: 'gemini',
		label: 'Google Gemini',
		description: 'Gemini 官方接口',
		defaultKey: 'gemini',
		kind: 'gemini',
		supportedKinds: ['gemini'],
		baseUrl: 'https://generativelanguage.googleapis.com',
		apiKeyPlaceholder: '输入 API Key 或 env:GEMINI_API_KEY',
	},
	{
		id: 'custom',
		label: '自定义 / 兼容端点',
		description: 'OpenRouter、Ollama 或自建网关',
		defaultKey: 'custom',
		kind: 'openai_completions',
		baseUrl: '',
		apiKeyPlaceholder: '输入 API Key、env:VAR 或本地模型留空',
		customProtocol: true,
	},
];

/** Protocol dropdown options scoped to the active preset. */
export function getPresetKindOptions(preset: ProviderPreset) {
	if (!preset.supportedKinds) return KIND_OPTIONS;
	return preset.supportedKinds
		.map((value) => KIND_OPTIONS.find((option) => option.value === value))
		.filter((option): option is (typeof KIND_OPTIONS)[number] =>
			Boolean(option)
		);
}

/** Default Base URL for a given `(preset, kind)` pair. */
export function getPresetDefaultBaseUrl(
	preset: ProviderPreset,
	kind: string
): string {
	if (preset.kindBaseUrls && kind in preset.kindBaseUrls) {
		return preset.kindBaseUrls[kind];
	}
	if (kind === preset.kind) return preset.baseUrl;
	return preset.customProtocol ? '' : (DEFAULT_BASES[kind] ?? preset.baseUrl);
}

/** Pick a non-clashing provider key (case-insensitive) when adding to existing config. */
export function uniqueProviderKey(
	baseKey: string,
	existing: Record<string, unknown> | undefined
): string {
	const taken = new Set(
		Object.keys(existing ?? {}).map((k) => k.toLowerCase())
	);
	const trimmed = baseKey.trim() || 'custom';
	if (!taken.has(trimmed.toLowerCase())) return trimmed;
	let index = 2;
	while (taken.has(`${trimmed}-${index}`.toLowerCase())) index += 1;
	return `${trimmed}-${index}`;
}
