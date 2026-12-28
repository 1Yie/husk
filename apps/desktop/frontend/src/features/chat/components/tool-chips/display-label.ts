interface ToolPresentation {
	name_zh: string;
	title?: string;
	icon: string;
	running: string;
	done: string;
}
declare const __HUSK_TOOL_UI__: {
	activity: {
		todo: Record<string, Pick<ToolPresentation, 'running' | 'done'>>;
		retired: Record<string, Omit<ToolPresentation, 'title' | 'name_zh'>>;
		icons: Record<string, string>;
		verbs: Record<string, string>;
		directions: Record<string, string>;
		skill_generic: string;
		skill_query: string;
	};
	entries: Record<string, ToolPresentation>;
	aliases: Record<string, string>;
	historical: Record<string, string>;
	retired: Record<string, string>;
	conditions: Record<string, string>;
};
export const activity = __HUSK_TOOL_UI__.activity;
const { entries, aliases, historical, retired, conditions } = __HUSK_TOOL_UI__;
export function toolCondition(key: string) {
	return Object.hasOwn(conditions, key) ? conditions[key] : key;
}

export function toolPresentation(id: string): ToolPresentation | undefined {
	const name = Object.hasOwn(aliases, id)
		? aliases[id]
		: Object.hasOwn(historical, id)
			? historical[id]
			: id;
	return Object.hasOwn(entries, name) ? entries[name] : undefined;
}

/** One line for a Code Mode host report. The model still receives the JSON. */
export function summarizeCodeModeResult(text: string): string | null {
	if (!text.startsWith('{')) return null;
	let value: unknown;
	try {
		value = JSON.parse(text);
	} catch {
		return null;
	}
	if (!value || typeof value !== 'object') return null;
	const record = value as Record<string, unknown>;
	if (typeof record.invocation !== 'string') return null;
	if (
		!('execution_id' in record) &&
		!('publication' in record) &&
		!('view' in record)
	) {
		return null;
	}
	const view = record.view as Record<string, unknown> | undefined;
	if (
		record.error_code === 'PUBLICATION_RECOVERY' ||
		view?.publication === 'recovery_required'
	) {
		return '发布需要核对，请检查已生效的文件，避免重复执行。';
	}
	if (
		view?.publication === 'awaiting_user_decision' &&
		record.invocation === 'completed'
	) {
		return '程序已完成，改动仍待确认。';
	}
	if (typeof record.result === 'string' && record.result.trim()) {
		return record.result.trim();
	}
	const intent =
		typeof record.summary === 'string' ? record.summary.trim() : '';
	if (record.invocation === 'completed') {
		const applied = Array.isArray(view?.applied)
			? view.applied.length
			: (view?.applied_count ?? view?.applied);
		const tail = applied === 0 ? '已完成，没有改动文件。' : '已完成。';
		return intent ? `${intent}，${tail}` : tail;
	}
	if (record.invocation === 'failed') {
		const reason =
			typeof record.reason === 'string' && record.reason.length > 0
				? record.reason
				: '执行没有完成。';
		const stage = typeof record.stage === 'string' ? record.stage : '';
		const tail = stage ? `失败（${stage}）：${reason}` : `失败：${reason}`;
		return intent ? `${intent}，${tail}` : tail;
	}
	if (record.invocation === 'drain_pending') {
		return '仍在清理，这次改动先留着。';
	}
	return null;
}

export function displayToolLabel(label: string): string {
	const text = toolPresentation(label);
	if (text) return text.title ?? text.name_zh;
	if (Object.hasOwn(retired, label)) return retired[label];
	if (!/^[a-z0-9_]+$/.test(label)) return label;
	return label
		.split('_')
		.filter(Boolean)
		.map((part) => part.charAt(0).toUpperCase() + part.slice(1))
		.join(' ');
}

// Keep product names on activity cards, add their meaning in the catalog.
export function toolCatalogLabel(id: string) {
	return toolPresentation(id)?.name_zh ?? displayToolLabel(id);
}
