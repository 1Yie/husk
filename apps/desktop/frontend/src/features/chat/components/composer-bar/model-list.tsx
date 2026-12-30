import { useEffect, useMemo, useRef, useState } from 'react';
import { Brain, Check, Search, X, Zap } from '@keyline-icons/react';
import { matchQuery } from '@/components/ui/search-box';
import {
	DropdownMenuGroup,
	DropdownMenuItem,
	DropdownMenuSeparator,
} from '@/components/ui/dropdown-menu';
import { TruncatedText } from '@/components/ui/truncated-text';
import { groupOptions } from '@/lib/group-options';
import {
	BORDER_OVERLAY_DIVIDER,
	INK_OVERLAY_SECONDARY,
	SURFACE_OVERLAY_HOVER,
	SURFACE_OVERLAY_SELECTED,
} from '@/lib/theme';
import { cn } from '@/lib/utils';
import type * as agent from '@/lib/agent-ipc/index';
import { LevelHeader } from './picker-header';

const FAST_CUE_INK = 'text-purple-700/85 dark:text-purple-300/85';

/** The picker's primary label: the `name` set in settings, falling back to the
 *  wire id when the config declares none. */
export function modelLabel(m: agent.ModelItem): string {
	return m.name?.trim() || m.model;
}

function formatContextWindow(tokens: number): string {
	if (tokens >= 1_000_000) {
		const m = tokens / 1_000_000;
		return `${Number.isInteger(m) ? m : m.toFixed(1)}M`;
	}
	if (tokens >= 1_000) return `${Math.round(tokens / 1_000)}K`;
	return String(tokens);
}

function supportsReasoning(item: agent.ModelItem): boolean {
	return Boolean(
		item.reasoning ||
		(item.available_levels && item.available_levels.length > 0)
	);
}

/** Tracks IME composition across Chromium and macOS WKWebView, where
 *  `compositionend` may arrive before the confirming Enter/Escape `keydown`
 *  with `isComposing === false` and `keyCode === 13` instead of `229`. */
function useSearchImeGuard() {
	const composing = useRef(false);
	const commitKeyDuringComposition = useRef(false);
	const justEnded = useRef(false);
	const endTimer = useRef<number | undefined>(undefined);

	useEffect(
		() => () => {
			if (endTimer.current !== undefined) window.clearTimeout(endTimer.current);
		},
		[]
	);

	return useMemo(
		() => ({
			onCompositionStart: () => {
				composing.current = true;
				commitKeyDuringComposition.current = false;
				justEnded.current = false;
				if (endTimer.current !== undefined) {
					window.clearTimeout(endTimer.current);
					endTimer.current = undefined;
				}
			},
			onCompositionUpdate: () => {
				composing.current = true;
				commitKeyDuringComposition.current = false;
			},
			onCompositionEnd: () => {
				composing.current = false;
				if (!commitKeyDuringComposition.current) {
					justEnded.current = true;
					if (endTimer.current !== undefined)
						window.clearTimeout(endTimer.current);
					endTimer.current = window.setTimeout(() => {
						justEnded.current = false;
						endTimer.current = undefined;
					}, 50);
				}
				commitKeyDuringComposition.current = false;
			},
			shouldIgnoreKeyDown: (
				event: React.KeyboardEvent<HTMLInputElement>
			): boolean => {
				const native = event.nativeEvent;
				if (
					composing.current ||
					native.isComposing ||
					native.keyCode === 229 ||
					event.key === 'Process'
				) {
					if (event.key === 'Enter' || event.key === 'Escape') {
						commitKeyDuringComposition.current = true;
					}
					justEnded.current = false;
					return true;
				}
				if (
					justEnded.current &&
					(event.key === 'Enter' || event.key === 'Escape')
				) {
					justEnded.current = false;
					if (endTimer.current !== undefined) {
						window.clearTimeout(endTimer.current);
						endTimer.current = undefined;
					}
					return true;
				}
				return false;
			},
		}),
		[]
	);
}

export function ModelPanel({
	models,
	activeModel,
	activeProvider,
	onSelect,
	onBack,
}: {
	models: agent.ModelItem[];
	activeModel: string;
	activeProvider: string;
	onSelect: (item: agent.ModelItem) => void;
	onBack: () => void;
}) {
	const [query, setQuery] = useState('');
	const input = useRef<HTMLInputElement>(null);
	const listRef = useRef<HTMLDivElement>(null);
	const rows = useRef<HTMLDivElement>(null);
	const ime = useSearchImeGuard();
	const [canScrollDown, setCanScrollDown] = useState(false);
	const terms = query.trim().toLowerCase();

	const sections = useMemo(() => {
		const words = terms ? terms.split(/\s+/) : [];
		return groupOptions(
			words.length
				? models.filter((item) =>
						words.every((word) =>
							matchQuery(word, item.provider, item.model, item.name)
						)
					)
				: models,
			(item) => item.provider || undefined,
			(a, b) => modelLabel(a).localeCompare(modelLabel(b))
		);
	}, [models, terms]);

	useEffect(() => {
		const list = listRef.current;
		if (!list) return;
		const update = () => {
			setCanScrollDown(
				list.scrollHeight - list.scrollTop - list.clientHeight > 1
			);
			const listTop = list.getBoundingClientRect().top;
			const headers = list.querySelectorAll<HTMLElement>(
				'[data-provider-header]'
			);
			for (const header of headers) {
				const section = header.parentElement;
				if (!section) continue;
				const sectionTop = section.getBoundingClientRect().top;
				const headerTop = header.getBoundingClientRect().top;
				header.dataset.stuck =
					headerTop <= listTop + 0.5 && sectionTop < listTop - 0.5
						? 'true'
						: 'false';
			}
		};
		update();
		list.addEventListener('scroll', update, { passive: true });
		const ro = new ResizeObserver(update);
		ro.observe(list);
		return () => {
			list.removeEventListener('scroll', update);
			ro.disconnect();
		};
	}, [sections]);

	// Reveal the active model on open without moving ancestor scroll containers.
	useEffect(() => {
		const list = listRef.current;
		const activeRow = list?.querySelector<HTMLElement>('[aria-current="true"]');
		if (!list || !activeRow) return;
		const listRect = list.getBoundingClientRect();
		const rowRect = activeRow.getBoundingClientRect();
		const topOffset = rowRect.top - listRect.top + list.scrollTop;
		const bottomOffset = topOffset + rowRect.height;
		if (topOffset < list.scrollTop) {
			list.scrollTop = Math.max(0, topOffset - 8);
		} else if (bottomOffset > list.scrollTop + list.clientHeight) {
			list.scrollTop = bottomOffset - list.clientHeight + 8;
		}
	}, []);

	return (
		<>
			<LevelHeader
				title="模型"
				onBack={onBack}
				trailing={
					models.length > 0 && (
						<>
							<label
								className="group ml-2 flex h-7 min-w-0 flex-1 cursor-text
									items-center gap-2"
							>
								<span
									aria-hidden
									className={cn('h-4 border-l', BORDER_OVERLAY_DIVIDER)}
								/>
								<Search
									aria-hidden
									className={cn(
										'size-3.5 shrink-0 group-focus-within:text-neutral-900',
										INK_OVERLAY_SECONDARY
									)}
								/>
								<input
									ref={input}
									aria-label="搜索模型"
									placeholder="搜索模型"
									className="h-full min-w-0 flex-1 bg-transparent text-[13px]
										text-neutral-900 outline-none placeholder:text-neutral-500"
									value={query}
									onChange={(event) => setQuery(event.target.value)}
									onCompositionStart={ime.onCompositionStart}
									onCompositionUpdate={ime.onCompositionUpdate}
									onCompositionEnd={ime.onCompositionEnd}
									onKeyDown={(event) => {
										// Keep editing keys and IME input away from menu typeahead.
										event.stopPropagation();
										if (ime.shouldIgnoreKeyDown(event)) {
											if (event.key === 'Escape')
												event.nativeEvent.stopPropagation();
											return;
										}
										if (event.key === 'Escape' && query) {
											event.preventDefault();
											event.nativeEvent.stopPropagation();
											setQuery('');
										} else if (
											event.key === 'ArrowDown' ||
											event.key === 'ArrowUp'
										) {
											event.preventDefault();
											const items =
												rows.current?.querySelectorAll<HTMLElement>(
													'[role="menuitem"]'
												);
											items?.[
												event.key === 'ArrowDown' ? 0 : items.length - 1
											]?.focus();
										} else if (event.key === 'Enter') {
											event.preventDefault();
											const first = sections[0]?.items[0];
											if (terms && first) onSelect(first);
										}
									}}
								/>
							</label>
							{query && (
								<button
									type="button"
									aria-label="清除搜索"
									className={cn(
										`flex size-6 shrink-0 items-center justify-center
										rounded-full`,
										INK_OVERLAY_SECONDARY,
										SURFACE_OVERLAY_HOVER
									)}
									onClick={() => {
										setQuery('');
										input.current?.focus();
									}}
								>
									<X aria-hidden className="size-3.5" />
								</button>
							)}
						</>
					)
				}
			/>
			<DropdownMenuSeparator className="my-0" />
			<DropdownMenuGroup
				ref={listRef}
				style={
					canScrollDown
						? {
								WebkitMaskImage:
									'linear-gradient(to bottom, #000 0, #000 calc(100% - 14px), transparent 100%)',
								maskImage:
									'linear-gradient(to bottom, #000 0, #000 calc(100% - 14px), transparent 100%)',
							}
						: undefined
				}
				className="no-scrollbar
					max-h-[min(17rem,calc(var(--radix-dropdown-menu-content-available-height)-3rem))]
					overflow-x-hidden overflow-y-auto pb-1"
			>
				<div ref={rows}>
					{sections.length === 0 && (
						<div
							role="status"
							className="text-text-muted flex flex-col items-center gap-2 py-7
								text-center text-xs"
						>
							<span>{models.length ? '没有匹配的模型' : '未检测到模型'}</span>
							{terms && (
								<button
									type="button"
									onClick={() => {
										setQuery('');
										input.current?.focus({ preventScroll: true });
									}}
									className="text-accent cursor-pointer text-[11px] font-medium
										hover:underline"
								>
									清除搜索
								</button>
							)}
						</div>
					)}
					{sections.map((section, sectionIdx) => (
						<div key={section.group ?? `solo-${sectionIdx}`}>
							{sectionIdx > 0 && <DropdownMenuSeparator />}
							{section.group && (
								<div
									data-provider-header=""
									data-stuck="false"
									className="text-text-muted sticky top-0 z-10
										bg-[color-mix(in_srgb,var(--husk-white)_96%,var(--husk-bg)_4%)]
										px-2 pt-2 pb-1 text-[10.5px] leading-4 font-medium
										after:pointer-events-none after:absolute after:inset-x-0
										after:top-full after:h-2.5 after:bg-gradient-to-b
										after:from-[color-mix(in_srgb,var(--husk-white)_96%,var(--husk-bg)_4%)]
										after:to-transparent after:opacity-0
										after:transition-opacity after:duration-150
										data-[stuck=true]:after:opacity-100
										dark:bg-[color-mix(in_srgb,var(--husk-hover)_82%,var(--husk-bg)_18%)]
										dark:after:from-[color-mix(in_srgb,var(--husk-hover)_82%,var(--husk-bg)_18%)]"
								>
									<TruncatedText text={section.group} className="truncate" />
								</div>
							)}
							<div className="flex flex-col gap-1">
								{section.items.map((item) => {
									const label = modelLabel(item);
									const nameless = label === item.model;
									const active =
										item.model === activeModel &&
										item.provider === activeProvider;
									const hasReasoning = supportsReasoning(item);
									const hasFast = Boolean(
										item.supports_fast_mode || item.supports_ultra_fast_mode
									);
									const contextText =
										typeof item.context_window === 'number' &&
										item.context_window > 0
											? formatContextWindow(item.context_window)
											: null;

									return (
										<DropdownMenuItem
											key={JSON.stringify([item.provider, item.model])}
											aria-current={active ? 'true' : undefined}
											textValue={label}
											onPointerMove={(event) => {
												if (document.activeElement === input.current)
													event.preventDefault();
											}}
											onSelect={(event) => {
												event.preventDefault();
												onSelect(item);
											}}
											className={cn(
												'min-w-0 gap-2 py-1.5 pl-5',
												active && SURFACE_OVERLAY_SELECTED
											)}
										>
											<div className="flex min-w-0 flex-1 flex-col gap-0.5">
												<TruncatedText
													text={label}
													className={cn(
														'text-text-primary truncate leading-4 font-medium',
														nameless ? 'font-mono text-[11.5px]' : 'text-[12px]'
													)}
												/>
												{!nameless && (
													<TruncatedText
														text={item.model}
														className="text-text-muted truncate font-mono
															text-[10.5px] leading-[14px]"
													/>
												)}
											</div>
											<div className="flex shrink-0 items-center gap-1.5">
												{contextText && (
													<span
														title={`上下文窗口 ${item.context_window?.toLocaleString()} tokens`}
														className="text-text-dim font-mono text-[10px]
															leading-none tabular-nums"
													>
														{contextText}
													</span>
												)}
												{hasReasoning && (
													<Brain
														aria-hidden="true"
														className="text-text-dim size-3 shrink-0"
													/>
												)}
												{hasFast && (
													<Zap
														aria-hidden="true"
														className={cn('size-3 shrink-0', FAST_CUE_INK)}
													/>
												)}
												<span
													className="flex size-3.5 shrink-0 items-center
														justify-center"
												>
													{active && (
														<Check
															aria-hidden="true"
															className="text-accent size-3.5"
														/>
													)}
												</span>
											</div>
										</DropdownMenuItem>
									);
								})}
							</div>
						</div>
					))}
				</div>
			</DropdownMenuGroup>
		</>
	);
}
