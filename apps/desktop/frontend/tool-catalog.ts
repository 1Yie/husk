import { readFileSync } from 'node:fs';
import { parse } from 'smol-toml';

// Project only presentation metadata into the desktop bundle. Prompt text
// and parameter descriptions are supplied by the live request inspector.
function toolCatalogDefines() {
	const path = new URL(
		'../../../crates/host/assets/tools.toml',
		import.meta.url
	);
	const catalog = parse(readFileSync(path, 'utf8')) as unknown as {
		activity: unknown;
		tools: Record<string, Record<string, string>>;
		aliases: Record<string, string>;
		historical: Record<string, string>;
		retired: Record<string, string>;
		conditions: Record<string, string>;
	};
	const entries = Object.entries(catalog.tools).map(
		([name, { name_zh, title, icon, running, done }]) => {
			if (!name_zh || !icon || !running || !done)
				throw Error('Incomplete presentation for ' + name);
			return [name, { name_zh, title, icon, running, done }] as const;
		}
	);
	return {
		__HUSK_TOOL_UI__: JSON.stringify({
			entries: Object.fromEntries(entries),
			activity: catalog.activity,
			aliases: catalog.aliases,
			historical: catalog.historical,
			retired: catalog.retired,
			conditions: catalog.conditions,
		}),
	};
}

// Shared by desktop builds and standalone fixtures with their own plugins and aliases.
export default { define: toolCatalogDefines() };
