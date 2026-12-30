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
