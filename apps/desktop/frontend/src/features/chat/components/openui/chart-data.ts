import type { Cell } from './protocol';
interface Series {
	props?: { category?: string; values?: unknown[] };
}
interface Data {
	labels?: unknown[];
	series?: Series[];
	values?: unknown[];
}
function cell(value: unknown): Cell {
	return typeof value === 'string' || typeof value === 'number'
		? value
		: value == null
			? '—'
			: JSON.stringify(value);
}

// Preserve unmatched cells instead of letting chart components coerce them
// to zero, drop the trailing values or merge two identically named series.
export function chartFallback(data: Data): Cell[][] | undefined {
	const labels = data.labels;
	if (!Array.isArray(labels)) return;
	if (Array.isArray(data.series) && Array.isArray(data.series[0])) {
		const rows = data.series as unknown as unknown[][];
		if (
			new Set(labels).size === labels.length &&
			labels.every((v) => typeof v === 'string' && v.trim()) &&
			rows.every(
				(row) =>
					Array.isArray(row) &&
					row.length === labels.length &&
					row.slice(1).every((v) => v === null || Number.isFinite(v))
			)
		)
			return;
		const size = rows.reduce(
			(n, row) => Math.max(n, Array.isArray(row) ? row.length : 1),
			labels.length
		);
		return [labels, ...rows].map((row) =>
			Array.from({ length: size }, (_, i) => cell(row?.[i]))
		);
	}
	const single = Array.isArray(data.values);
	const columns = single
		? [{ category: '数值', values: data.values }]
		: Array.isArray(data.series)
			? data.series.map((s) => s?.props)
			: undefined;
	if (!columns?.length) return;
	const names = columns.map((c) => c?.category);
	const valid =
		labels.length > 0 &&
		labels.every((l) => typeof l === 'string' && l.trim()) &&
		new Set(labels).size === labels.length &&
		new Set(names).size === names.length &&
		columns.every(
			(c) =>
				c?.category &&
				c.category !== 'category' &&
				Array.isArray(c.values) &&
				c.values.length === labels.length &&
				c.values.every((v) =>
					single
						? typeof v === 'number' && Number.isFinite(v) && v >= 0
						: v === null || Number.isFinite(v)
				) &&
				(!single || c.values.some((v) => typeof v === 'number' && v > 0))
		);
	if (valid) return;
	const size = columns.reduce(
		(n, c) => Math.max(n, Array.isArray(c?.values) ? c.values.length : 0),
		labels.length
	);
	if (!size) return;
	return [
		['项目', ...names.map(cell)],
		...Array.from({ length: size }, (_, i) => [
			cell(labels[i]),
			...columns.map((c) => cell(c?.values?.[i])),
		]),
	];
}
