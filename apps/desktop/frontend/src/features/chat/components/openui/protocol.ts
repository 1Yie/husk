// Fast path for the original standalone, literal-only cards. Composed
// programs, bindings and actions are rendered separately by the SDK.
import catalog from '../../../../../../../../crates/ipc/assets/openui.json';
export type Kind = keyof typeof catalog;
export { catalog };
export type Cell = string | number;
export interface Card {
	fallbackReason?: string;
	kind: Kind;
	title: string;
	rows: Cell[][];
	unit: string;
	source: string;
	note: string;
}

// Find the last fully closed row without treating brackets in a quoted
// label or partial attribution as data. A half-written value is never plotted.
function completeRows(args: string) {
	let depth = 0,
		quoted = false,
		end = 0;
	for (let i = 0; i < args.length; i++) {
		const c = args[i];
		if (quoted && c === '\\') {
			i++;
			continue;
		}
		if (c === '"') {
			quoted = !quoted;
			if (!quoted && depth === 0 && end) end = i + 1;
		}
		if (quoted) continue;
		if (c === '[') depth++;
		if (c === ']') {
			depth--;
			if (depth === 1) end = i + 1;
			if (depth === 0) end = i + 1;
		}
	}
	return end ? args.slice(0, end) + (depth > 0 ? ']' : '') : null;
}

export function parseCard(
	source: string,
	streaming = false,
	recover = false
): Card | null {
	if (source.length > 32768) return null;
	const match = /^\s*root\s*=\s*([A-Za-z]+)\s*\(([\s\S]*)$/.exec(source);
	if (!match || !Object.hasOwn(catalog, match[1])) return null;
	const kind = match[1] as Kind;
	const args = match[2].trimEnd();
	const complete = args.endsWith(')');
	if (!complete && !streaming) return null;
	// Partial totals would show false percentages until all parts arrive.
	if (kind === 'Share' && !complete) return null;
	try {
		const literal = complete ? args.slice(0, -1) : completeRows(args);
		if (!literal) return null;
		return validateCard(
			kind,
			JSON.parse('[' + literal + ']'),
			recover,
			streaming,
			complete
		);
	} catch {
		return null;
	}
}

// Shared by the literal fast path and already-evaluated SDK props.
export function validateCard(
	kind: Kind,
	values: unknown[],
	recover = true,
	streaming = false,
	complete = true
): Card | null {
	const spec = catalog[kind];
	const [title, rows, unit = '', sourceLabel = '', note = ''] = values;
	if (
		typeof sourceLabel !== 'string' ||
		sourceLabel.length > 240 ||
		typeof note !== 'string' ||
		note.length > 400 ||
		values.length > 5 ||
		typeof title !== 'string' ||
		!title.trim() ||
		title.length > 160 ||
		typeof unit !== 'string' ||
		unit.length > 32 ||
		!Array.isArray(rows) ||
		!rows.length ||
		rows.length >
			(kind === 'Table' ? catalog.Table.maxRows : catalog.Table.maxRows - 1)
	)
		return null;
	const width = rows[0]?.length;
	if (!width || width > 8) return null;
	for (const row of rows) {
		if (
			!Array.isArray(row) ||
			row.length !== width ||
			!row.every((c) =>
				typeof c === 'string'
					? c.length <= 512
					: Number.isFinite(c) && Math.abs(c) <= Number.MAX_SAFE_INTEGER
			)
		)
			return null;
	}
	const card: Card = {
		kind,
		title,
		rows,
		unit,
		source: sourceLabel.trim(),
		note: note.trim(),
	};
	// Recover only rectangular literal data, never partial or executable inputs.
	function table(fallbackReason: string): Card | null {
		if (!recover || !complete || streaming || kind === 'Table') return null;
		const header =
			spec.columns === width
				? asTable({ ...card, rows: [], unit: '' })[0].slice(0, width)
				: Array.from({ length: width }, (_, i) => `列 ${i + 1}`);
		return {
			...card,
			kind: 'Table',
			rows: [header, ...card.rows],
			fallbackReason,
		};
	}
	if (spec.columns && width !== spec.columns) return table('column count');
	const minRows =
		kind === 'Trend'
			? 3
			: ['Metrics', 'Table', 'Options', 'Share'].includes(kind)
				? 2
				: 1;
	if (rows.length < minRows && complete) return table('too few rows');
	if (rows.length > spec.maxRows && !(recover && kind === 'Share'))
		return table('too many rows');
	for (const row of rows) {
		if (
			spec.chart &&
			row.slice(1).some((value: Cell) => typeof value !== 'number')
		)
			return table('non-numeric value');
		if (
			['Options', 'Timeline'].includes(kind) &&
			row.some((v: Cell) => typeof v !== 'string' || !v.trim())
		)
			return table('empty or non-text field');
		if (
			kind === 'Targets' &&
			(row[1] < 0 || row[2] <= 0 || !Number.isFinite((row[1] / row[2]) * 100))
		)
			return table('invalid target');
		if (
			(kind === 'Compare' || kind === 'Share') &&
			row.slice(1).some((n: number) => n < 0)
		)
			return table('negative amount');
	}
	if (kind === 'Share' && !rows.some((row: Cell[]) => Number(row[1]) > 0))
		return table('zero total');
	return card;
}

export function toSource({ kind, title, rows, unit, source, note }: Card) {
	const args: unknown[] = [title, rows];
	if (catalog[kind].chart || unit || source || note) args.push(unit);
	if (source || note) args.push(source);
	if (note) args.push(note);
	return (
		'root = ' + kind + '(' + args.map((a) => JSON.stringify(a)).join(', ') + ')'
	);
}

export function change(before: number, after: number) {
	if (before === 0) return '—';
	const pct = ((after - before) / before) * 100;
	if (!Number.isFinite(pct)) return '—';
	if (pct === 0) return '0%';
	if (Math.abs(pct) < 0.05)
		return pct > 0 ? '小幅上升（<0.1%）' : '小幅下降（<0.1%）';
	return (pct > 0 ? '+' : '') + Number(pct.toFixed(1)) + '%';
}

export function totalAmount(rows: Cell[][]) {
	return rows.reduce((total, row) => total + Number(row[1]), 0);
}
function percentage(actual: number, goal: number) {
	const percent = (actual / goal) * 100;
	if (actual > 0 && percent < 0.1) return '<0.1%';
	return Number(percent.toFixed(1)) + '%';
}

export function asTable({ kind, rows, unit }: Card): Cell[][] {
	const suffix = unit ? '（' + unit + '）' : '';
	if (kind === 'Timeline') return [['时间', '事件', '详情'], ...rows];
	if (kind === 'Options') return [['方案', '优势', '取舍'], ...rows];
	if (kind === 'Share' || kind === 'Targets') {
		const total = totalAmount(rows);
		return [
			kind === 'Share'
				? ['项目', '数值' + suffix, '占比']
				: ['项目', '实际' + suffix, '目标' + suffix, '达成率'],
			...rows.map((row) => [
				...row,
				percentage(Number(row[1]), kind === 'Share' ? total : Number(row[2])),
			]),
		];
	}
	if (kind === 'Compare') {
		return [
			['项目', '之前' + suffix, '之后' + suffix, '变化率'],
			...rows.map(([label, before, after]) => [
				label,
				before,
				after,
				change(Number(before), Number(after)),
			]),
		];
	}
	if (kind === 'Table') return rows;
	const headers =
		kind === 'Steps'
			? ['步骤', '说明']
			: ['项目', unit ? '数值（' + unit + '）' : '数值'];
	return [headers, ...rows];
}

function escapeCell(cell: Cell) {
	return String(cell)
		.replace(/[\\|`*_<>\[\]]/g, '\\$&')
		.replace(/[\r\n]+/g, ' ');
}

export function baselineNote(card: Card) {
	return card.kind === 'Compare' && card.rows.some((row) => row[1] === 0)
		? '基准为零的项目不计算变化率。'
		: '';
}

export function asMarkdown(card: Card) {
	const [head, ...rows] = asTable(card);
	const line = (row: Cell[]) => '| ' + row.map(escapeCell).join(' | ') + ' |';
	return [
		'**' +
			escapeCell(card.title) +
			(!catalog[card.kind].chart && card.unit
				? '（' + escapeCell(card.unit) + '）'
				: '') +
			'**',
		'',
		line(head),
		line(head.map(() => '---')),
		...rows.map(line),
		...(card.source ? ['', '来源：' + escapeCell(card.source)] : []),
		...(card.note ? ['', escapeCell(card.note)] : []),
		...(baselineNote(card) ? ['', baselineNote(card)] : []),
	].join('\n');
}

// Scan top-level fences only. An interrupted answer may lack the closing
// marker even though its final expression was completed.
export function mapInterfaces(
	text: string,
	convert: (code: string, language: string) => string | undefined
) {
	if (!text.includes('openui')) return text;
	const lines = text.split('\n');
	let start = -1,
		fence = '',
		language = '';
	const output: string[] = [];
	for (let i = 0; i <= lines.length; i++) {
		if (start < 0) {
			if (i === lines.length) break;
			const m = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(lines[i]);
			if (!m) {
				output.push(lines[i]);
				continue;
			}
			start = i;
			fence = m[1];
			language = m[2].trim().split(/\s+/)[0];
		} else if (
			i === lines.length ||
			(lines[i].trim().startsWith(fence) && /^(?:`+|~+)$/.test(lines[i].trim()))
		) {
			const replacement = /^openui(?:-lang|-patch)?$/.test(language)
				? convert(lines.slice(start + 1, i).join('\n'), language)
				: undefined;
			output.push(replacement ?? lines.slice(start, i + 1).join('\n'));
			start = -1;
		}
	}
	return output.join('\n');
}
export function copyAnswer(text: string) {
	return mapInterfaces(text, (code, language) => {
		if (language === 'openui-patch') return;
		const card = parseCard(code, false, true);
		if (card) return asMarkdown(card);
	});
}
