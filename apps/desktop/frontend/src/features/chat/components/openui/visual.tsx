import { useId, useState, type ReactNode } from 'react';
import { useAnswerToggle } from '../chat-stream/history-state';
import {
	ChartColumn as ChartNoAxesColumn,
	ChartPie,
	Target,
	History,
	Columns2,
	ChartBar,
	Table as Table2,
	ChartNoAxesCombined,
	ListOrdered,
	PanelsTopLeft,
	ArrowUpDown,
	ArrowUp,
	ArrowDown,
} from '@keyline-icons/react';
import {
	asTable,
	baselineNote,
	totalAmount,
	catalog,
	change,
	type Card,
	type Cell,
} from './protocol';
import { DataViewport } from './data-viewport';
import { palette } from './palette';
import { Input } from '@/components/ui/input';
import { Button } from '@/components/ui/button';
import './visual.css';

const icons = {
	Share: ChartPie,
	Targets: Target,
	Timeline: History,
	Options: Columns2,
	Compare: ChartBar,
	Bars: ChartNoAxesColumn,
	Trend: ChartNoAxesCombined,
	Table: Table2,
	Metrics: PanelsTopLeft,
	Steps: ListOrdered,
};
const collator = new Intl.Collator(undefined, { numeric: true });
const numberFormat = new Intl.NumberFormat(undefined, {
	maximumSignificantDigits: 17,
});
function sortValue(value: Cell) {
	if (typeof value === 'number') return value;
	if (/^[+-]?\d+(?:\.\d+)?%$/.test(value)) return Number(value.slice(0, -1));
	return value;
}
export function Grid({ rows }: { rows: Cell[][] }) {
	const [sort, setSort] = useState<{ col: number; asc: boolean } | null>(null);
	const [query, setQuery] = useState('');
	const [page, setPage] = useState(0);
	const paginate = rows.length > 11;
	const header = rows[0];
	const term = paginate ? query.trim().toLowerCase() : '';
	const body = rows
		.slice(1)
		.filter(
			(row) => !term || row.some((v) => String(v).toLowerCase().includes(term))
		);
	const pages = Math.max(1, Math.ceil(body.length / 10));
	const current = Math.min(page, pages - 1);
	if (sort)
		body.sort((a, b) => {
			const x = sortValue(a[sort.col]),
				y = sortValue(b[sort.col]);
			return (
				(sort.asc ? 1 : -1) *
				(typeof x === 'number' && typeof y === 'number'
					? x - y
					: collator.compare(String(x), String(y)))
			);
		});
	return (
		<>
			{paginate && (
				<div className="px-3 pb-2">
					<Input
						aria-label="筛选数据"
						placeholder="筛选数据"
						value={query}
						onChange={(event) => {
							setQuery(event.target.value);
							setPage(0);
						}}
					/>
				</div>
			)}
			<DataViewport>
				<div className="hui-scroll">
					<table>
						<thead>
							<tr>
								{header.map((name, i) => {
									const active = sort?.col === i;
									const Arrow = active
										? sort.asc
											? ArrowUp
											: ArrowDown
										: ArrowUpDown;
									return (
										<th
											key={i}
											aria-sort={
												active
													? sort.asc
														? 'ascending'
														: 'descending'
													: 'none'
											}
										>
											<button
												type="button"
												onClick={() => {
													setPage(0);
													setSort(
														active && !sort.asc
															? null
															: { col: i, asc: !active }
													);
												}}
											>
												{name}
												<Arrow size={12} />
											</button>
										</th>
									);
								})}
							</tr>
						</thead>
						<tbody>
							{body.slice(current * 10, current * 10 + 10).map((row, i) => (
								<tr key={i}>
									{row.map((cell, j) => (
										<td key={j}>{cell}</td>
									))}
								</tr>
							))}
						</tbody>
					</table>
				</div>
			</DataViewport>
			{paginate && (
				<div
					className="text-text-muted flex flex-wrap items-center gap-1 p-2
						text-xs"
				>
					<span role="status" className="mr-auto pl-1">
						{body.length
							? current + 1 + ' / ' + pages + ' · ' + body.length + ' 条'
							: '没有匹配的数据'}
					</span>
					<Button
						variant="ghost"
						size="sm"
						type="button"
						disabled={!current}
						onClick={() => setPage(current - 1)}
					>
						上一页
					</Button>
					<Button
						variant="ghost"
						size="sm"
						type="button"
						disabled={current >= pages - 1}
						onClick={() => setPage(current + 1)}
					>
						下一页
					</Button>
				</div>
			)}
		</>
	);
}

type Series = { rows: [Cell, number][]; unit: string };
function Bars({ rows, unit }: Series) {
	const values = rows.map((row) => row[1]);
	const low = Math.min(0, ...values),
		high = Math.max(0, ...values);
	const span = high - low || 1,
		zero = (-low / span) * 100;
	return (
		<div className="hui-bars">
			{rows.map(([label, n], i) => (
				<div key={i} className="hui-bar">
					<span>{label}</span>
					<div className="hui-track">
						<i
							style={{
								left: Math.min(zero, ((n - low) / span) * 100) + '%',
								width: (Math.abs(n) / span) * 100 + '%',
							}}
						/>
						{low < 0 && high > 0 && <b style={{ left: zero + '%' }} />}
					</div>
					<strong>
						{numberFormat.format(n)}
						{unit && ' ' + unit}
					</strong>
				</div>
			))}
		</div>
	);
}

function Trend({ rows, unit }: Series) {
	const gradient = useId().replace(/[^a-zA-Z0-9]/g, '');
	const [hover, setHover] = useState<number | null>(null);
	const active = Math.min(hover ?? rows.length - 1, rows.length - 1);
	const values = rows.map((r) => r[1]);
	const min = Math.min(...values),
		max = Math.max(...values);
	const xy = values.map((n, i) => [
		values.length === 1 ? 300 : (600 * i) / (values.length - 1),
		max === min ? 60 : 110 - (100 * (n - min)) / (max - min),
	]);
	const points = xy.map((p) => p.join(',')).join(' ');
	return (
		<div className="hui-trend">
			<div>
				<span>{rows[active][0]}</span>
				<strong>
					{rows[active][1]} {unit}
				</strong>
			</div>
			<div
				className="hui-plot"
				onPointerLeave={() => setHover(null)}
				onPointerMove={(e) => {
					const rect = e.currentTarget.getBoundingClientRect();
					setHover(
						Math.max(
							0,
							Math.round(
								((e.clientX - rect.left) / rect.width) * (rows.length - 1)
							)
						)
					);
				}}
			>
				<svg viewBox="0 0 600 120" preserveAspectRatio="none" aria-hidden>
					<defs>
						<linearGradient id={gradient} x1="0" y1="0" x2="0" y2="1">
							<stop stopColor="currentColor" stopOpacity=".22" />
							<stop offset="1" stopColor="currentColor" stopOpacity=".01" />
						</linearGradient>
					</defs>
					{[10, 60, 110].map((y) => (
						<line
							key={y}
							x1="0"
							x2="600"
							y1={y}
							y2={y}
							stroke="var(--husk-border)"
							strokeDasharray="4 5"
						/>
					))}
					<polygon
						points={'0,120 ' + points + ' 600,120'}
						fill={'url(#' + gradient + ')'}
					/>
					<polyline
						points={points}
						vectorEffect="non-scaling-stroke"
						stroke="currentColor"
						strokeWidth="2"
						fill="none"
						strokeLinejoin="round"
					/>
				</svg>
				<i
					style={{
						left: xy[active][0] / 6 + '%',
						top: xy[active][1] / 1.2 + '%',
					}}
				/>
				<input
					aria-label="查看数据点"
					type="range"
					min={0}
					max={rows.length - 1}
					value={active}
					aria-valuetext={rows[active].join(' ') + unit}
					onChange={(e) => setHover(Number(e.target.value))}
				/>
			</div>
			<footer>
				<span>{rows[0][0]}</span>
				{rows.length > 1 && <span>{rows.at(-1)![0]}</span>}
			</footer>
		</div>
	);
}

function Compare({ rows, unit }: Card) {
	// One zero-based scale for both periods and every row.
	const max =
		Math.max(...rows.flatMap(([, a, b]) => [Number(a), Number(b)])) || 1;
	return (
		<div className="hui-compare">
			<div className="hui-key">
				<span>之前</span>
				<span>之后</span>
				{unit && <span>单位：{unit}</span>}
			</div>
			{rows.map(([label, a, b], i) => {
				const before = Number(a),
					after = Number(b);
				return (
					<div key={i} className="hui-pair">
						<div className="hui-caption">
							<strong>{label}</strong>
							<span>
								{numberFormat.format(before)} <span aria-label="变为">→</span>{' '}
								{numberFormat.format(after)}
							</span>
							<span
								className="hui-rate"
								title={before === 0 ? '基准为零，无法计算变化率' : '变化率'}
							>
								{change(before, after)}
							</span>
						</div>
						<div className="hui-lines" aria-hidden>
							<i style={{ width: (before / max) * 100 + '%' }} />
							<i style={{ width: (after / max) * 100 + '%' }} />
						</div>
					</div>
				);
			})}
		</div>
	);
}

function Share({ card }: { card: Card }) {
	const total = totalAmount(card.rows);
	// Aggregate only the ring and legend. Data view and copy retain every row.
	const limit = catalog.Share.maxRows;
	let parts = card.rows;
	if (parts.length > limit) {
		const ranked = [...parts].sort((a, b) => Number(b[1]) - Number(a[1]));
		const rest = ranked.slice(limit - 1);
		parts = [
			...ranked.slice(0, limit - 1),
			[`其他（${rest.length} 项）`, totalAmount(rest)],
		];
	}
	const rows = asTable({ ...card, rows: parts }).slice(1);
	let offset = 0;
	const segments = rows.map(([, value], i) => {
		const start = offset;
		offset += (Number(value) / total) * 100;
		return palette[i] + ' ' + start + '% ' + offset + '%';
	});
	return (
		<div className="hui-share">
			<div
				className="hui-ring"
				style={{ background: 'conic-gradient(' + segments.join(',') + ')' }}
				aria-hidden="true"
			/>
			<div className="hui-parts">
				<div>
					<strong>合计</strong>
					<strong>
						{Number(total.toPrecision(15)).toLocaleString(undefined, {
							maximumSignificantDigits: 15,
						})}{' '}
						{card.unit}
					</strong>
				</div>
				{rows.map(([label, value, rate], i) => (
					<div key={i}>
						<span>
							<i style={{ background: palette[i] }} />
							{label}
						</span>
						<span>{numberFormat.format(Number(value))}</span>
						<strong>{rate}</strong>
					</div>
				))}
			</div>
		</div>
	);
}

function Targets({ card }: { card: Card }) {
	return (
		<div className="hui-targets">
			{asTable(card)
				.slice(1)
				.map(([label, actual, goal, rate], i) => (
					<div key={i}>
						<div className="hui-caption">
							<strong>{label}</strong>
							<span>
								{numberFormat.format(Number(actual))} /{' '}
								{numberFormat.format(Number(goal))} {card.unit}
							</span>
							<strong>{rate}</strong>
						</div>
						<div className="hui-meter" aria-hidden="true">
							<i
								style={{
									width:
										Math.min(100, (Number(actual) / Number(goal)) * 100) + '%',
								}}
							/>
						</div>
					</div>
				))}
		</div>
	);
}

export default function Panel({
	card,
	identity = '',
	original,
	alternatives,
}: {
	card: Card;
	identity?: string;
	original?: ReactNode;
	alternatives?: Card[];
}) {
	const [selected, setSelected] = useState(0);
	const multi = alternatives && alternatives.length > 1;
	const active = multi && alternatives[selected] ? selected : 0;
	card = alternatives?.[active] ?? card;
	const { title, rows, kind, unit } = card;
	const [table, setTable] = useAnswerToggle('table' + identity);
	const Icon = icons[kind];
	const graph = catalog[kind].chart;
	return (
		<section className="husk-visual" aria-label={multi ? '指标趋势' : title}>
			<header>
				<Icon size={15} aria-hidden />
				<strong>
					{multi ? '指标趋势' : title}
					{!graph && unit ? '（' + unit + '）' : ''}
				</strong>
				{(graph || original) && (
					<div className="hui-switch">
						{[graph ? '图表' : '概览', '数据'].map((label, i) => (
							<Button
								size="sm"
								variant="ghost"
								className="h-6 rounded-md px-2 text-xs aria-pressed:bg-white
									aria-pressed:text-neutral-950 aria-pressed:shadow"
								key={label}
								type="button"
								aria-pressed={table === Boolean(i)}
								onClick={() => setTable(Boolean(i))}
							>
								{label}
							</Button>
						))}
					</div>
				)}
			</header>
			{multi && !table && (
				<div
					className="flex flex-wrap gap-1 px-3 pb-2"
					role="group"
					aria-label="切换指标"
				>
					{alternatives.map((item, i) => (
						<Button
							type="button"
							size="sm"
							variant={active === i ? 'secondary' : 'ghost'}
							aria-pressed={active === i}
							key={i}
							className="h-auto min-h-7 max-w-full px-2 text-xs
								whitespace-normal"
							onClick={() => setSelected(i)}
						>
							{item.title}
							{item.unit ? '（' + item.unit + '）' : ''}
						</Button>
					))}
				</div>
			)}
			{kind === 'Table' || table ? (
				(original ?? <Grid rows={asTable(card)} />)
			) : kind === 'Share' ? (
				<Share card={card} />
			) : kind === 'Targets' ? (
				<Targets card={card} />
			) : kind === 'Timeline' ? (
				<div className="hui-timeline">
					{rows.map(([time, event, detail], i) => (
						<div key={i}>
							<span>{time}</span>
							<div>
								<strong>{event}</strong>
								<div>{detail}</div>
							</div>
						</div>
					))}
				</div>
			) : kind === 'Options' ? (
				<div className="hui-options">
					{rows.map(([name, benefit, cost], i) => (
						<div key={i}>
							<strong>{name}</strong>
							<span>优势</span>
							{benefit}
							<span>取舍</span>
							{cost}
						</div>
					))}
				</div>
			) : kind === 'Steps' ? (
				<ol>
					{rows.map(([name, detail], i) => (
						<li key={i}>
							<span>{i + 1}</span>
							<div>
								<strong>{name}</strong>
								{detail !== '' && <div>{detail}</div>}
							</div>
						</li>
					))}
				</ol>
			) : kind === 'Metrics' ? (
				<dl>
					{rows.map(([label, value], i) => (
						<div key={i}>
							<dt>{label}</dt>
							<dd>{value}</dd>
						</div>
					))}
				</dl>
			) : kind === 'Compare' ? (
				<Compare {...card} />
			) : kind === 'Trend' ? (
				<Trend rows={rows as Series['rows']} unit={unit} />
			) : (
				<Bars rows={rows as Series['rows']} unit={unit} />
			)}
			{(card.note || card.source || baselineNote(card)) && (
				<div className="hui-context">
					{card.note && <div>{card.note}</div>}
					{baselineNote(card) && <div>{baselineNote(card)}</div>}
					{card.source && <div className="hui-source">来源：{card.source}</div>}
				</div>
			)}
		</section>
	);
}
