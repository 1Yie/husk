import {
	buildMessage,
	mergeStatements,
	parseMessage,
	type ElementNode,
} from '@openuidev/react-lang';
import { mapInterfaces } from './protocol';
import { migrate, repair } from './recovery';
import type { UISession } from './session';

function fingerprint(value: string) {
	let a = 2166136261,
		b = 5381;
	for (let i = 0; i < value.length; i++) {
		a = Math.imul(a ^ value.charCodeAt(i), 16777619);
		b = Math.imul(b, 33) ^ value.charCodeAt(i);
	}
	return (a >>> 0).toString(36) + '-' + (b >>> 0).toString(36);
}
export const maxProgram = 65536;
const storagePrefix = 'husk:openui:1:';
export function programKey(
	session: UISession | null,
	code: string,
	block: number | null,
	occurrence: number
) {
	return session
		? storagePrefix +
				fingerprint(
					JSON.stringify([session.key, code.trim(), block, occurrence])
				)
		: null;
}
type Draft = Record<string, unknown>;
export function hydrate(key: string | null, code: string): Draft | undefined {
	if (!key) return;
	try {
		const stored = localStorage.getItem(key);
		if (!stored) return;
		const parsed = parseMessage(stored);
		if (parsed.content !== code.trim() || !parsed.end) return;
		return (parsed.context as { formState?: Draft })?.formState;
	} catch {
		return;
	}
}
export function persist(key: string | null, code: string, state: Draft) {
	if (!key || /password|secret|token|api[ _-]?key|密码|密钥/i.test(code))
		return;
	try {
		const message = buildMessage({
			content: code.trim(),
			context: { formState: state },
			attributes: { library: 'husk-v1' },
			end: true,
		});
		if (message.length > maxProgram) return;
		const keys: string[] = [];
		for (let i = 0; i < localStorage.length; i++) {
			const item = localStorage.key(i);
			if (item?.startsWith(storagePrefix)) keys.push(item);
		}
		if (keys.length >= 48 && !keys.includes(key))
			localStorage.removeItem(keys[0]);
		localStorage.setItem(key, message);
	} catch {
		/* Quota or disabled storage must not break a form. */
	}
}

// Resolve patches against earlier assistant turns only. No DOM or mounted
// renderer is required; replay stays deterministic after list recycling.
export function resolveProgram(
	session: UISession | null,
	step: string | undefined,
	block: number | null,
	code: string,
	patch: boolean
) {
	const items = session?.view()?.items;
	const hi = step?.startsWith('text:') ? Number(step.slice(5)) : undefined;
	const raw = code.trim();
	if (!raw || raw.length > maxProgram) throw Error('界面内容无效或过大');
	const counts = new Map<string, number>();
	const prior: { code: string; patch: boolean; occurrence: number }[] = [];
	let duplicate = false;
	if (items) {
		let end = items.length - 1;
		for (; end >= 0; end--) {
			const item = items[end];
			if (
				item.kind === 'assistant' &&
				(hi != null ? item.hi === hi : item.text.includes(raw))
			) {
				let matches = 0;
				mapInterfaces(item.text, (body, language) => {
					if ((language === 'openui-patch') === patch && body.trim() === raw)
						matches++;
					return undefined;
				});
				if (hi == null && !matches) continue;
				duplicate = matches > 1;
				break;
			}
		}
		if (end < 0) {
			if (hi != null && patch) throw Error('请先加载包含原始界面的历史消息');
			end = items.length;
		}
		for (let i = 0; i < end; i++) {
			const item = items[i];
			if (
				item.kind !== 'assistant' ||
				!item.text.includes('openui') ||
				(!patch && !item.text.includes(raw))
			)
				continue;
			mapInterfaces(item.text, (body, language) => {
				const text = body.trim();
				if (body.length > maxProgram) {
					prior.length = 0;
					return undefined;
				}
				const occurrence = counts.get(text) ?? 0;
				counts.set(text, occurrence + 1);
				if (patch) {
					const delta = language === 'openui-patch';
					if (!delta) prior.length = 0;
					prior.push({ code: text, patch: delta, occurrence });
				}
				return undefined;
			});
		}
	}
	let source = raw,
		inherited: Draft | undefined;
	if (patch) {
		if (!prior.length || prior[0].patch)
			throw Error('请先加载包含原始界面的历史消息');
		let base = '';
		for (const p of prior) {
			const next = p.patch ? mergeStatements(base, p.code) : repair(p.code);
			if (next.length > maxProgram) throw Error('界面过大');
			inherited =
				hydrate(programKey(session, next, null, p.occurrence), next) ??
				hydrate(programKey(session, next, block, p.occurrence), next) ??
				migrate(base, next, inherited);
			base = next;
		}
		source = mergeStatements(base, raw);
		if (source.length > maxProgram) throw Error('界面过大');
		inherited = migrate(base, source, inherited);
	} else source = repair(raw);
	if (!source || source.length > maxProgram || /^\]\]>openui:/m.test(source))
		throw Error('界面内容无效或过大');
	const occurrence = counts.get(raw) ?? 0;
	// Keep duplicate blocks in one message independent. A unique program can
	// move between Markdown blocks across turns without losing the draft.
	const key = programKey(session, source, duplicate ? block : null, occurrence);
	if (!duplicate && !patch && block != null)
		inherited = hydrate(programKey(session, source, block, occurrence), source);
	return { source, key, inherited };
}

// Extract readable content for Markdown view and clipboard. Never run a
// query or action to obtain a textual fallback.
export function readable(node: unknown, depth = 0): string {
	if (node == null || depth > 20) return '';
	if (typeof node !== 'object') return String(node);
	if (Array.isArray(node))
		return node
			.map((n) => readable(n, depth + 1))
			.filter(Boolean)
			.join('\n');
	const { typeName, props: p } = node as ElementNode;
	if (!p) return '';
	const read = (v: unknown) => readable(v, depth + 1);
	if (typeName === 'Table' && Array.isArray(p.columns)) {
		const columns = p.columns.map((c) => c?.props).filter(Boolean);
		const count = Math.max(
			0,
			...columns.map((c) => (Array.isArray(c.data) ? c.data.length : 0))
		);
		const row = (cells: unknown[]) =>
			'| ' +
			cells
				.map((v) => read(v).replaceAll('|', '\\|').replaceAll('\n', ' '))
				.join(' | ') +
			' |';
		return [
			row(columns.map((c) => c.label)),
			row(columns.map(() => '---')),
			...Array.from({ length: count }, (_, i) =>
				row(columns.map((c) => c.data?.[i]))
			),
		].join('\n');
	}
	if (p.rows && Array.isArray(p.rows))
		return [
			read(p.title),
			...p.rows.map((r) =>
				Array.isArray(r) ? r.map(read).join(' · ') : read(r)
			),
			read(p.source),
			read(p.note),
		]
			.filter(Boolean)
			.join('\n');
	if (Array.isArray(p.labels)) {
		const series = Array.isArray(p.series)
			? p.series.map((s) => s?.props)
			: [{ values: p.values }];
		return p.labels
			.map((label, i) =>
				[
					label,
					...series.map((s) =>
						[s?.category, s?.values?.[i]].filter((v) => v != null).join(' ')
					),
				].join(' · ')
			)
			.join('\n');
	}
	return [
		'title',
		'subtitle',
		'heading',
		'trigger',
		'text',
		'textMarkdown',
		'label',
		'description',
		'details',
		'codeString',
		'children',
		'items',
		'content',
		'sections',
		'fields',
		'buttons',
		'body',
		'hint',
		'alt',
	]
		.map((k) => read(p[k]))
		.filter(Boolean)
		.join('\n');
}
