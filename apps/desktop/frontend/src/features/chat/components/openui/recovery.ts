import { createParser, type ElementNode } from '@openuidev/react-lang';
import { library } from './library';

export const parser = createParser(library.toJSONSchema(), library.root);
const safe = new Set([
	'Stack',
	'Card',
	'CardHeader',
	'TextContent',
	'Label',
	'InlineHeader',
	'Separator',
	'Table',
	'Col',
	'Series',
	'LineChart',
	'AreaChart',
	'BarChart',
	'PieChart',
	'DataTable',
	'Trend',
	'Bars',
	'Compare',
	'Share',
	'Targets',
	'Timeline',
	'Options',
	'Milestones',
	'Metrics',
]);

// Repair a single display-only expression. Never complete arrays, strings,
// action arguments, references or numeric tokens truncated mid-stream.
export function repair(source: string) {
	if (source.length > 65536) return source;
	const expression = source.trim().replace(/^root\s*=\s*/, '');
	if (!/^[A-Z]\w*\s*\(/.test(expression) || !/[)"\]]$/.test(expression))
		return source;
	const shape = expression.replace(/"(?:[^"\\]|\\.)*"/g, '""');
	if (
		shape.includes('"""') ||
		/[^\s,()[\]"\w.+-]/.test(shape) ||
		shape.replaceAll('""', '').includes('"')
	)
		return source;
	const stack: string[] = [];
	for (const [token] of shape.matchAll(/[a-zA-Z_]\w*|[()[\]]/g)) {
		if (token === '(' || token === '[') stack.push(token);
		else if (token === ')' || token === ']') {
			if (stack.pop() !== (token === ')' ? '(' : '[')) return source;
		} else if (!safe.has(token) && !['null', 'true', 'false'].includes(token))
			return source;
	}
	if (stack.length > 4 || stack.includes('[')) return source;
	const fixed = 'root = ' + expression + ')'.repeat(stack.length);
	if (fixed === source) return source;
	try {
		const r = parser.parse(fixed);
		if (
			r.root &&
			!r.meta.incomplete &&
			!r.meta.errors.length &&
			!r.meta.unresolved.length &&
			r.meta.statementCount === 1 &&
			!r.queryStatements.length &&
			!r.mutationStatements.length
		)
			return fixed;
	} catch {
		/* retain original for manual repair */
	}
	return source;
}

type Draft = Record<string, unknown>;
function fields(source: string) {
	const result = parser.parse(source);
	const signatures = new Map<string, string>();
	const visit = (node: unknown, form = '', depth = 0): void => {
		if (!node || typeof node !== 'object' || depth > 32) return;
		if (Array.isArray(node)) {
			node.forEach((child) => visit(child, form, depth + 1));
			return;
		}
		const { props, typeName } = node as ElementNode;
		if (!props) return;
		if (typeName === 'Form' && typeof props.name === 'string')
			form = props.name;
		else if (typeof props.name === 'string') {
			const signature = JSON.stringify([
				typeName,
				props.type,
				props.mode,
				props.value,
				props.defaultValue,
				props.rules,
				props.items,
				props.min,
				props.max,
			]);
			signatures.set(JSON.stringify([form, props.name]), signature);
			const binding = props.value as { k?: string; n?: string } | undefined;
			if (binding?.k === 'StateRef' && binding.n)
				signatures.set(binding.n, signature);
		}
		Object.values(props).forEach((child) => visit(child, form, depth + 1));
	};
	visit(result.root);
	for (const [name, value] of Object.entries(result.stateDeclarations))
		signatures.set(name, JSON.stringify([value, signatures.get(name)]));
	return signatures;
}

// A patch can delete fields, change the type of a control or override a
// default. Only transfer values whose declarations are still compatible.
export function migrate(
	before: string,
	after: string,
	state?: Draft
): Draft | undefined {
	if (!state) return;
	const prev = fields(before),
		next = fields(after);
	const same = (key: string) =>
		next.has(key) && next.get(key) === prev.get(key);
	const result: Draft = Object.create(null);
	for (const [name, value] of Object.entries(state)) {
		if (name.startsWith('$') ? same(name) : same(JSON.stringify(['', name])))
			result[name] = value;
		else if (value && typeof value === 'object' && !Array.isArray(value)) {
			const entries = Object.entries(value).filter(([field]) =>
				same(JSON.stringify([name, field]))
			);
			if (entries.length) result[name] = Object.fromEntries(entries);
		}
	}
	return Object.keys(result).length ? result : undefined;
}
