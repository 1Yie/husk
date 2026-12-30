import type { Element, ElementContent } from 'hast';
import { validateCard, type Cell, type Kind } from './protocol';

// Only enhance plain GFM cells. Links, inline code, emphasis and other
// content keep their original renderer and copy behaviour.
export function textRows(node?: Element): string[][] | undefined {
	const rows: string[][] = [];
	const elements = (nodes: ElementContent[]) =>
		nodes.filter((item): item is Element => item.type === 'element');
	if (!node) return;
	for (const group of elements(node.children)) {
		if (!['thead', 'tbody'].includes(group.tagName)) return;
		for (const row of elements(group.children)) {
			if (row.tagName !== 'tr' || rows.length >= 41) return;
			const cells: string[] = [];
			for (const cell of elements(row.children)) {
				const [content] = cell.children;
				if (
					cells.length >= 5 ||
					cell.children.length !== 1 ||
					content.type !== 'text' ||
					cell.properties.colSpan ||
					cell.properties.rowSpan
				)
					return;
				cells.push(content.value.trim());
			}
			rows.push(cells);
		}
	}
	return rows;
}

function period(s: string) {
	const date = /^(\d{4})[-/年](\d{1,2})[-/月](\d{1,2})日?$/.exec(s);
	if (date) {
		const [, y, m, d] = date.map(Number);
		const t = Date.UTC(y, m - 1, d);
		const instant = new Date(t);
		if (instant.getUTCMonth() === m - 1 && instant.getUTCDate() === d)
			return ['day', t / 86400000] as const;
		return;
	}
	const month = /^(?:(\d{4})[-/年](\d{1,2})月?|(\d{1,2})月)$/.exec(s);
	if (month) {
		const m = Number(month[2] ?? month[3]);
		if (m >= 1 && m <= 12)
			return ['month', Number(month[1] ?? 0) * 12 + m] as const;
		return;
	}
	const q = /^(?:(\d{4})[ 年-]?)?Q([1-4])$/i.exec(s);
	if (q) return ['quarter', Number(q[1] ?? 0) * 4 + Number(q[2])] as const;
	const week = /^(?:第\s*(\d+)\s*周|W(?:eek)?\s*(\d+))$/i.exec(s);
	if (week) return ['week', Number(week[1] ?? week[2])] as const;
	if (/^\d{4}年?$/.test(s)) return ['year', parseInt(s, 10)] as const;
}
const units = /[（(]([^()（）]+)[）)]$/;
const quantity =
	/^([+-]?(?:0|[1-9]\d{0,2}(?:,\d{3})+|[1-9]\d*)(?:\.\d+)?)\s*(%|％|元|万元|亿元|件|人|次|个|秒|毫秒|ms|s|GB|MB|kg)?$/;

export function present(rows?: Cell[][], title?: string, unit = '') {
	if (!rows || rows.length < 3 || rows.length > 41) return;
	const [header, ...data] = rows;
	if (
		![2, 3].includes(header.length) ||
		rows.some(
			(r) =>
				r.length !== header.length ||
				r.some((v) => !String(v).trim() || String(v).length > 512)
		)
	)
		return;
	const [axis, value, other] = header.map(String);
	const labels = data.map((r) => String(r[0]));
	if (
		!header.every((c) => typeof c === 'string') ||
		new Set(header).size !== header.length ||
		new Set(labels).size !== labels.length ||
		labels.some((s) =>
			/^(?:总计|合计|汇总|小计|总数|平均|total|subtotal|average)$/i.test(s)
		)
	)
		return;
	const card = (kind: Kind, name: string, values: Cell[][], suffix = '') =>
		validateCard(kind, [title || name, values, suffix], false) ?? undefined;
	if (
		other &&
		/^(?:方案|选项|option)$/i.test(axis) &&
		/^(?:优势|优点|pros?|benefits?)$/i.test(value) &&
		/^(?:取舍|缺点|劣势|cons?|trade-?offs?)$/i.test(other)
	)
		return card('Options', '方案对比', data);
	if (
		other &&
		/^(?:时间|日期|date|time)$/i.test(axis) &&
		/^(?:事件|里程碑|event)$/i.test(value) &&
		/^(?:说明|详情|影响|detail|impact)s?$/i.test(other)
	)
		return card('Timeline', '事件时间线', data);
	if (
		header.some((h) =>
			/编号|序号|邮编|电话|编码|版本|排名|\b(?:id|zip|code|phone|version|rank)\b/i.test(
				String(h)
			)
		)
	)
		return;
	let declared = unit;
	let suffix: string | undefined;
	const numeric: Cell[][] = [];
	for (const row of data) {
		const result: Cell[] = [row[0]];
		for (let i = 1; i < row.length; i++) {
			const match = quantity.exec(String(row[i]));
			if (!match || match[1].replace(/\D/g, '').length > 15) return;
			const u = (match[2] ?? '').replace('％', '%');
			const fromHeader = units.exec(String(header[i]))?.[1]?.replace('％', '%');
			if (
				(suffix !== undefined && suffix !== u) ||
				(fromHeader && declared && fromHeader !== declared)
			)
				return;
			suffix = u;
			declared ||= fromHeader ?? '';
			if (declared && suffix && declared !== suffix) return;
			result.push(Number(match[1].replaceAll(',', '')));
		}
		numeric.push(result);
	}
	const scale = declared || suffix || '';
	const metric = value.replace(units, '').trim();
	if (other) {
		const second = other.replace(units, '').trim();
		if (value.match(units)?.[1] !== other.match(units)?.[1]) return;
		if (
			/^(?:优化前|之前|调整前|改造前|before)$/i.test(metric) &&
			/^(?:优化后|之后|调整后|改造后|after)$/i.test(second)
		)
			return card('Compare', axis + ' · 前后对比', numeric, scale);
		if (
			/^(?:实际|实际值|完成量|actual)$/i.test(metric) &&
			/^(?:目标|目标值|target|goal)$/i.test(second) &&
			!/成本|延迟|耗时|错误|时长|费用|cost|latency|error/i.test(
				axis + labels.join(' ')
			)
		)
			return card('Targets', axis + ' · 目标达成', numeric, scale);
		return;
	}
	const times = labels.map(period);
	if (
		times.some(Boolean) ||
		/时间|日期|月份|季度|周次|年份|\b(?:date|time|year|month|week|quarter)\b/i.test(
			axis
		)
	) {
		if (
			!times[0] ||
			!times.every(
				(t, i) => t && t[0] === times[0]![0] && t[1] === times[0]![1] + i
			)
		)
			return;
		return card('Trend', metric, numeric, scale);
	}
	if (/占比|份额|构成|\bshare\b/i.test(metric)) {
		if (
			scale !== '%' ||
			Math.abs(numeric.reduce((sum, r) => sum + Number(r[1]), 0) - 100) > 1e-7
		)
			return;
		return card('Share', metric, numeric, scale);
	}
	if (
		!scale &&
		!/数量|次数|收入|销量|销售额|用户|人数|时长|耗时|延迟|金额|订单|分数|成本|得分|访问量|频次|价格|count|sales|revenue|latency|score|price|amount|users/i.test(
			metric
		)
	)
		return;
	return card('Bars', metric, numeric, scale);
}

// Columns with different units are explored separately, never plotted
// against a shared axis. Keep the table if even one metric is ambiguous.
export function presentations(rows?: Cell[][]) {
	const single = present(rows);
	if (single) return [single];
	if (
		!rows ||
		!rows[0] ||
		rows[0].length < 3 ||
		rows[0].length > 5 ||
		rows.some((row) => row.length !== rows[0].length) ||
		new Set(rows[0]).size !== rows[0].length
	)
		return;
	const cards = [];
	for (let i = 1; i < rows[0].length; i++) {
		const candidate = present(rows.map((row) => [row[0], row[i]]));
		if (candidate?.kind !== 'Trend') return;
		cards.push(candidate);
	}
	return cards;
}
