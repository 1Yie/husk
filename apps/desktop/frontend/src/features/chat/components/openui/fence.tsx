import {
	Component,
	lazy,
	Suspense,
	useEffect,
	useSyncExternalStore,
	type ReactNode,
} from 'react';
import type { CustomRendererProps } from 'streamdown';
import {
	asTable,
	baselineNote,
	catalog,
	parseCard,
	type Card,
} from './protocol';
import { Skeleton } from '@/components/ui/skeleton';
import './frame.css';
import { chatMarkdownComponents as md } from '../chat-stream/markdown-components';

export const Visual = lazy(() => import('./visual'));
const Adaptive = lazy(() => {
	// Keep SDK tools opt-in in the desktop app. Never publish user content.
	if (!import.meta.env.VITE_OPENUI_DEVTOOLS)
		Reflect.set(globalThis, Symbol.for('openui.devtools.autoMount'), true);
	return import('./adaptive');
});
// All mounted answer blocks share one preference observer.
const displayListeners = new Set<() => void>();
let displayObserver: MutationObserver | undefined;
export function subscribeDisplay(update: () => void) {
	displayListeners.add(update);
	if (!displayObserver) {
		displayObserver = new MutationObserver(() =>
			displayListeners.forEach((listener) => listener())
		);
		displayObserver.observe(document.documentElement, {
			attributes: true,
			attributeFilter: ['data-reply-display'],
		});
	}
	return () => {
		displayListeners.delete(update);
		if (!displayListeners.size) {
			displayObserver?.disconnect();
			displayObserver = undefined;
		}
	};
}
export class CardBoundary extends Component<{
	children: ReactNode;
	fallback: ReactNode;
}> {
	state = { failed: false };
	static getDerivedStateFromError() {
		return { failed: true };
	}
	render() {
		return this.state.failed ? this.props.fallback : this.props.children;
	}
}

// Use the same table elements as ordinary answers, without parsing cell
// strings as Markdown links, images or another generated interface.
function PlainTable({ card }: { card: Card }) {
	const [header, ...rows] = asTable(card);
	return (
		<div className="my-3 text-neutral-800">
			<strong>
				{card.title}
				{!catalog[card.kind].chart && card.unit ? '（' + card.unit + '）' : ''}
			</strong>
			<md.table>
				<md.thead>
					<md.tr>
						{header.map((value, i) => (
							<md.th key={i}>{value}</md.th>
						))}
					</md.tr>
				</md.thead>
				<md.tbody>
					{rows.map((row, i) => (
						<md.tr key={i}>
							{row.map((value, j) => (
								<md.td key={j}>{value}</md.td>
							))}
						</md.tr>
					))}
				</md.tbody>
			</md.table>
			{card.note && <p>{card.note}</p>}
			{baselineNote(card) && <p>{baselineNote(card)}</p>}
			{card.source && (
				<p className="text-xs text-neutral-500">来源：{card.source}</p>
			)}
		</div>
	);
}

function CardSkeleton({ code, plain }: { code: string; plain: boolean }) {
	const name = /^\s*root\s*=\s*([A-Za-z]+)/.exec(code)?.[1];
	const kind = plain
		? 'Table'
		: name && Object.hasOwn(catalog, name)
			? (name as keyof typeof catalog)
			: undefined;
	const chart = kind && catalog[kind].chart;
	return (
		<div
			role="status"
			aria-label="正在加载可视化内容"
			aria-busy="true"
			className="hui-skeleton"
		>
			<div aria-hidden="true" className="px-4 pb-4 motion-safe:animate-pulse">
				<div className="flex h-12 items-center gap-2">
					<Skeleton className="size-4 rounded" />
					<Skeleton className="h-3 w-1/3 max-w-36" />
					{chart && <Skeleton className="ml-auto h-6 w-20 rounded-lg" />}
				</div>
				{kind === 'Share' ? (
					<div className="flex flex-wrap items-center justify-center gap-6">
						<Skeleton
							className="size-24 rounded-full
								[mask:radial-gradient(circle,transparent_47%,black_48%)]"
						/>
						<div className="min-w-32 flex-1 space-y-4">
							<Skeleton className="h-3" />
							<Skeleton className="h-3 w-4/5" />
							<Skeleton className="h-3 w-5/6" />
						</div>
					</div>
				) : kind === 'Options' ? (
					<div
						className="grid
							grid-cols-[repeat(auto-fit,minmax(min(160px,100%),1fr))] gap-3"
					>
						{[0, 1].map((i) => (
							<div
								key={i}
								className="space-y-4 rounded-lg border border-neutral-200 p-3"
							>
								<Skeleton className="h-3 w-1/2" />
								<Skeleton className="h-6" />
								<Skeleton className="h-6 w-5/6" />
							</div>
						))}
					</div>
				) : kind === 'Metrics' ? (
					<div className="grid grid-cols-3 gap-4 pt-2">
						{[0, 1, 2].map((i) => (
							<div key={i} className="space-y-3">
								<Skeleton className="h-2.5 w-2/3" />
								<Skeleton className="h-5 w-5/6" />
							</div>
						))}
					</div>
				) : kind === 'Trend' ? (
					<div className="space-y-3">
						<div className="flex items-center justify-between">
							<Skeleton className="h-3 w-16" />
							<Skeleton className="h-5 w-20" />
						</div>
						<Skeleton
							className="h-[clamp(100px,24cqw,150px)] rounded-lg opacity-50"
						/>
						<div className="flex justify-between">
							<Skeleton className="h-2 w-10" />
							<Skeleton className="h-2 w-10" />
						</div>
					</div>
				) : (
					<div className="space-y-4 pt-1">
						{[78, 56, 68].map((width) =>
							kind === 'Compare' || kind === 'Targets' ? (
								<div key={width} className="space-y-1">
									<div className="mb-2 flex justify-between">
										<Skeleton className="h-3 w-1/5" />
										<Skeleton className="h-3 w-1/3" />
									</div>
									<Skeleton className="h-1.5" style={{ width: width + '%' }} />
									{kind === 'Compare' && (
										<Skeleton
											className="h-1.5 opacity-60"
											style={{ width: width - 15 + '%' }}
										/>
									)}
								</div>
							) : kind === 'Steps' || kind === 'Timeline' ? (
								<div key={width} className="flex gap-3">
									<Skeleton className="size-5 rounded-full" />
									<div className="flex-1 space-y-2">
										<Skeleton className="h-3 w-1/4" />
										<Skeleton
											className="h-2.5"
											style={{ width: width + '%' }}
										/>
									</div>
								</div>
							) : (
								<div
									key={width}
									className="grid grid-cols-[22%_1fr_18%] items-center gap-3"
								>
									<Skeleton className="h-3" />
									<Skeleton
										className={kind === 'Bars' ? 'h-2' : 'h-3'}
										style={{ width: width + '%' }}
									/>
									<Skeleton className="h-3" />
								</div>
							)
						)}
					</div>
				)}
			</div>
		</div>
	);
}

export function OpenUIFence({
	code,
	isIncomplete,
	language,
}: CustomRendererProps) {
	const plain = useSyncExternalStore(
		subscribeDisplay,
		() => document.documentElement.dataset.replyDisplay === 'markdown',
		() => false
	);
	const patch = language === 'openui-patch';
	const card = patch ? null : parseCard(code, isIncomplete, true);
	// Keep malformed legacy literals on the strict recovery path. Other
	// components and multi-statement programs go to the SDK unchanged.
	const root = /^\s*root\s*=\s*(\w+)\s*\(\s*/.exec(code);
	const legacy =
		root &&
		Object.hasOwn(catalog, root[1]) &&
		!['Table', 'Steps'].some(
			(k) => root[1] === k && code[root[0].length] === '['
		) &&
		!/^\s*\$?\w+\s*=/m.test(code.slice(root[0].length));
	const rich =
		!card &&
		code.length <= 65536 &&
		!/^\]\]>openui:/m.test(code) &&
		(patch ||
			language === 'openui-lang' ||
			(!legacy &&
				root?.[1] !== 'Mutation' &&
				root?.[1] !== 'Query' &&
				/^\s*\$?\w+\s*=\s*[\w$]/.test(code)));
	const reason = rich
		? undefined
		: card
			? card.fallbackReason
			: isIncomplete
				? undefined
				: 'invalid or unsupported literal';
	useEffect(() => {
		if (import.meta.env.DEV && reason) console.debug('[OpenUI]', reason);
	}, [reason]);
	const loading = <CardSkeleton code={code} plain={plain} />;
	if (rich)
		return (
			<CardBoundary
				key={isIncomplete ? 'stream' : 'finished'}
				fallback={
					<details>
						<summary>无法显示内容 · 查看原文</summary>
						<pre>{code}</pre>
					</details>
				}
			>
				<Suspense fallback={loading}>
					<Adaptive
						code={code}
						patch={patch}
						streaming={isIncomplete}
						plain={plain}
					/>
				</Suspense>
			</CardBoundary>
		);
	if (!card && isIncomplete && code.length <= 32768) return loading;
	if (!card)
		return (
			<details className="text-text-muted my-2 text-xs">
				<summary className="hover:text-text-primary cursor-pointer">
					无法显示内容 · 查看原文
				</summary>
				<pre
					className="my-2 max-h-80 overflow-auto rounded-xl border
						border-neutral-200 p-3 text-xs break-words whitespace-pre-wrap
						text-neutral-700"
				>
					{code}
				</pre>
			</details>
		);
	const fallback = <PlainTable card={card} />;
	if (plain || card.fallbackReason) return fallback;
	return (
		<CardBoundary fallback={fallback}>
			<Suspense fallback={loading}>
				<Visual card={card} />
			</Suspense>
		</CardBoundary>
	);
}
