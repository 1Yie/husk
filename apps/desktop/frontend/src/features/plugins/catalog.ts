// Bundled, inspectable commands use the same install and trust path as imported manifests.
export const catalog = [
	{
		id: 'change-review',
		name: '变更审查',
		description: '按影响范围检查当前改动，列出缺陷、证据和缺少的回归用例。',
		command: 'review',
		prompt:
			'审查当前工作区尚未提交的修改。先检查 git status、暂存和未暂存差异，再按影响排序列出可复现问题、文件位置、修复建议和缺少的回归用例。不要修改文件。',
	},
	{
		id: 'release-notes',
		name: '发布说明',
		description: '从上次发布后的提交中整理面向用户的更新说明。',
		command: 'notes',
		prompt:
			'从当前分支最近的发布标签到 HEAD 检查提交与代码变化，按新功能、修复和兼容性整理发布说明。标明未验证项，不包含未提交修改，不执行发布。',
	},
	{
		id: 'meeting-brief',
		name: '会议纪要',
		description: '从对话或附件中提取决策、待办和未解决的问题。',
		command: 'brief',
		prompt:
			'根据本次对话提供的会议记录整理纪要，分别列出决策、未解决的问题和行动项。给出每项行动的负责人、期限和原文依据，未知信息标为待确认。不要发送消息。',
	},
].map(({ id, name, description, command, prompt }) => ({
	id,
	name,
	description,
	version: '1.1.0',
	schemaVersion: 2,
	settings: { language: '中文' },
	...(id === 'change-review'
		? {
				files: {
					'skills/regression/SKILL.md':
						'---\ndescription: 规划回归测试\n---\n用{{settings.language}}列出当前改动影响的行为、边界条件和最小回归集，并标注现有用例。',
					'agents/reader.md':
						'---\ndescription: 只读核对变更\nreadonly: true\n---\n检查改动与测试是否一致，用{{settings.language}}给出文件和行号。不要修改文件。',
				},
			}
		: {}),
	capabilities: {
		commands: [
			{
				name: command,
				description,
				action: 'prompt:' + prompt + ' 请用{{settings.language}}回答。',
			},
		],
	},
}));

export type Manifest = Record<string, unknown> & {
	id: string;
	name: string;
	version?: string;
};

export function parseManifest(text: string): Manifest {
	const m = JSON.parse(text);
	if (m?.kind === 'mcp' || (m?.entry != null && m.kind !== 'wasm'))
		throw new Error('请在设置的连接器页面添加 MCP 服务');
	if (
		!m ||
		typeof m.id !== 'string' ||
		!m.id.trim() ||
		typeof m.name !== 'string' ||
		!m.name.trim() ||
		(m.version !== undefined && typeof m.version !== 'string')
	)
		throw new Error('无效插件清单');
	return m;
}

export function parseCatalog(items: unknown[]): Manifest[] {
	const seen = new Set<string>();
	return items.map((item) => {
		const m = parseManifest(JSON.stringify(item));
		if (seen.has(m.id)) throw new Error('目录中有重复的插件 ID');
		seen.add(m.id);
		return m;
	});
}

export async function readPackage(files: File[]): Promise<Manifest> {
	const paths = files.map((file) => ({
		file,
		path: file.webkitRelativePath?.split('/').slice(1).join('/') || file.name,
	}));
	const main = paths.find((f) => f.path === 'manifest.json');
	if (!main) throw new Error('所选目录缺少 manifest.json');
	const markdown = paths.filter((f) =>
		/^(skills\/[a-zA-Z0-9_-]+\/SKILL\.md|agents\/[a-zA-Z0-9_-]+\.md)$/.test(
			f.path
		)
	);
	if (
		markdown.length > 32 ||
		markdown.reduce((n, f) => n + f.file.size, main.file.size) > 65536
	)
		throw new Error('插件包最多包含 32 个 Markdown 文件，合计不超过 64 KiB');
	const manifest = parseManifest(await main.file.text());
	if (!markdown.length) return manifest;
	if (
		manifest.schemaVersion !== undefined &&
		![1, 2].includes(manifest.schemaVersion as number)
	)
		throw new Error('不支持的插件包版本');
	if (manifest.files) throw new Error('清单已内嵌文件，请直接导入清单');
	const entries = await Promise.all(
		markdown.map(async ({ file, path }) => [path, await file.text()])
	);
	return { ...manifest, schemaVersion: 2, files: Object.fromEntries(entries) };
}

export interface ParsedCommand {
	name: string;
	description: string;
	action: string;
}

export interface ParsedMarkdownItem {
	name: string;
	path: string;
	description: string;
	readonly?: boolean;
	body: string;
}

export interface ParsedHook {
	event: string;
	command?: string;
	args?: string[];
}

export interface ManifestDetails {
	description: string;
	overview: string;
	version: string;
	author?: string;
	homepage?: string;
	image?: string;
	commands: ParsedCommand[];
	skills: ParsedMarkdownItem[];
	agents: ParsedMarkdownItem[];
	hooks: ParsedHook[];
	tools: string[];
	contexts: string[];
	settings: { key: string; value: string }[];
	hasFiles: boolean;
}

function safeHttpsUrl(value: unknown): string | undefined {
	if (typeof value !== 'string' || !value.trim()) return undefined;
	try {
		const url = new URL(value.trim());
		return url.protocol === 'https:' ? url.toString() : undefined;
	} catch {
		return undefined;
	}
}

function parseFrontmatter(raw: string): {
	meta: Record<string, string>;
	body: string;
} {
	const match = raw.match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n?([\s\S]*)$/);
	if (!match) return { meta: {}, body: raw.trim() };
	const meta: Record<string, string> = {};
	for (const line of match[1].split(/\r?\n/)) {
		const idx = line.indexOf(':');
		if (idx <= 0) continue;
		const key = line.slice(0, idx).trim();
		const value = line.slice(idx + 1).trim();
		if (key) meta[key] = value;
	}
	return { meta, body: match[2].trim() };
}

export function inspectManifest(manifest: Manifest): ManifestDetails {
	const caps =
		manifest.capabilities &&
		typeof manifest.capabilities === 'object' &&
		!Array.isArray(manifest.capabilities)
			? (manifest.capabilities as Record<string, unknown>)
			: {};
	const commands: ParsedCommand[] = Array.isArray(caps.commands)
		? caps.commands
				.filter(
					(c): c is Record<string, unknown> =>
						!!c && typeof c === 'object' && typeof c.name === 'string'
				)
				.map((c) => ({
					name: String(c.name),
					description: typeof c.description === 'string' ? c.description : '',
					action: typeof c.action === 'string' ? c.action : '',
				}))
		: [];
	const hooks: ParsedHook[] = Array.isArray(caps.hooks)
		? caps.hooks
				.filter(
					(h): h is Record<string, unknown> =>
						!!h && typeof h === 'object' && typeof h.event === 'string'
				)
				.map((h) => ({
					event: String(h.event),
					command: typeof h.command === 'string' ? h.command : undefined,
					args: Array.isArray(h.args)
						? h.args.filter((a): a is string => typeof a === 'string')
						: undefined,
				}))
		: [];
	const tools = Array.isArray(caps.tools)
		? caps.tools
				.map((t) =>
					typeof t === 'string'
						? t
						: t &&
							  typeof t === 'object' &&
							  typeof (t as { name?: unknown }).name === 'string'
							? String((t as { name: string }).name)
							: ''
				)
				.filter(Boolean)
		: [];
	const contexts = Array.isArray(caps.contexts)
		? caps.contexts
				.map((c) =>
					typeof c === 'string'
						? c
						: c &&
							  typeof c === 'object' &&
							  typeof (c as { name?: unknown; id?: unknown }).name === 'string'
							? String((c as { name: string }).name)
							: ''
				)
				.filter(Boolean)
		: [];
	const files =
		manifest.files &&
		typeof manifest.files === 'object' &&
		!Array.isArray(manifest.files)
			? (manifest.files as Record<string, unknown>)
			: {};
	const skills: ParsedMarkdownItem[] = [];
	const agents: ParsedMarkdownItem[] = [];
	for (const [path, raw] of Object.entries(files)) {
		if (typeof raw !== 'string') continue;
		const { meta, body } = parseFrontmatter(raw);
		const skillMatch = path.match(/^skills\/([^/]+)\/SKILL\.md$/);
		if (skillMatch) {
			skills.push({
				name: skillMatch[1],
				path,
				description: meta.description ?? '',
				body,
			});
			continue;
		}
		const agentMatch = path.match(/^agents\/([^/]+)\.md$/);
		if (agentMatch) {
			agents.push({
				name: agentMatch[1],
				path,
				description: meta.description ?? '',
				readonly: meta.readonly === 'true',
				body,
			});
		}
	}
	const settings =
		manifest.settings &&
		typeof manifest.settings === 'object' &&
		!Array.isArray(manifest.settings)
			? Object.entries(manifest.settings as Record<string, unknown>)
					.filter(([, v]) => typeof v === 'string')
					.map(([key, value]) => ({ key, value: value as string }))
			: [];
	const description =
		typeof manifest.description === 'string' ? manifest.description : '';
	const overview =
		typeof manifest.overview === 'string' && manifest.overview.trim()
			? manifest.overview.trim()
			: typeof manifest.summary === 'string' && manifest.summary.trim()
				? manifest.summary.trim()
				: description;
	const author =
		typeof manifest.author === 'string' && manifest.author.trim()
			? manifest.author.trim()
			: undefined;
	const homepage =
		safeHttpsUrl(manifest.homepage) ?? safeHttpsUrl(manifest.website);
	const image =
		safeHttpsUrl(manifest.image) ??
		safeHttpsUrl(manifest.preview) ??
		safeHttpsUrl(manifest.banner);
	return {
		description,
		overview,
		version: manifest.version ?? '1.0.0',
		author,
		homepage,
		image,
		commands,
		skills,
		agents,
		hooks,
		tools,
		contexts,
		settings,
		hasFiles: Object.keys(files).length > 0,
	};
}

export function pluginCategory(id: string): string {
	switch (id) {
		case 'change-review':
			return '代码审查';
		case 'release-notes':
			return '发布文档';
		case 'meeting-brief':
			return '协作效率';
		default:
			return '扩展能力';
	}
}
