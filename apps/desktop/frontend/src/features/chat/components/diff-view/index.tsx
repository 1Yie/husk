// DiffView — the file-diff card: one card per touched file, a header naming the
// path beside its ±line totals, a two-column line-number gutter, and rows tinted
// by kind (additions carry a solid green edge, deletions a red hatch). Changed
// code is coloured through the app's own tokenizer.
//
// The input stays a unified diff string: a write tool's result, an approval
// preview or a ```diff fence all arrive in that shape.

import {
	memo,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type RefObject,
} from 'react';
import { FileCode } from '@keyline-icons/react';
import { cn } from '@/lib/utils';
import { ScrollShadowsX } from '@/components/ui/scroll-edges';
import {
	highlightCodeToLines,
	normalizeLanguage,
	peekHighlightedLines,
	scheduleHighlightLines,
	supportsLanguage,
} from '@/lib/syntax-highlight';

interface Props {
	diff: string;
	maxHeight?: number;
	/** The file this diff belongs to, when the diff text itself does not say
	 *  (the dock slices a patch down to its hunks). Names the card and picks
	 *  the highlighter; a header inside the diff still wins. */
	file?: string;
	/** `card` is the standalone surface — the dock, an approval, a ```diff
	 *  fence: own border, background and shadow. `inline` drops that shell so a
	 *  tool row can draw the same rows inside its detail rail, where a second
	 *  card on top of the stream reads as a floating surface. */
	variant?: 'card' | 'inline';
	/** Omit the card header when a caller (the 改动 panel row) already shows
	 *  the file path and line counts directly above a single-section diff. */
	hideHeader?: boolean;
}

type RowKind = 'add' | 'del' | 'ctx' | 'hunk' | 'meta';

interface Row {
	kind: RowKind;
	text: string;
	old?: number;
	cur?: number;
	/** Index into `Section.code` — the line the highlighter colours. */
	code?: number;
}

interface Section {
	path?: string;
	rows: Row[];
	code: string[];
	adds: number;
	dels: number;
	language?: string;
	/** Widest row for keeping horizontal scroll width steady while virtualized. */
	widest?: { text: string; kind: 'code' | 'band' };
}

/** Fixed row height (px) for uniform windowing — matches `h-5 leading-5`. */
const ROW_HEIGHT = 20;
/** Only window once a card is tall enough to meaningfully cut DOM nodes. */
const VIRTUALIZE_MIN_ROWS = 80;
/** Extra rows kept above and below the scrollport to avoid blank flashes. */
const VIRTUALIZE_OVERSCAN = 16;
/** Snap window boundaries to a small bucket so pixel scrolls avoid churn. */
const VIRTUALIZE_STEP = 4;

export const DiffView = memo(function DiffView({
	diff,
	maxHeight = 500,
	file,
	variant = 'card',
	hideHeader = false,
}: Props) {
	const sections = useMemo(() => parseDiff(diff), [diff]);
	const totalRows = useMemo(
		() => sections.reduce((n, section) => n + section.rows.length, 0),
		[sections]
	);

	if (sections.length === 0 || totalRows === 0) return null;
	const omitHeader = hideHeader && sections.length === 1;

	return (
		<div className="w-full min-w-0">
			{/* No shared scroll box: every card caps and scrolls its own body, so a
          card's horizontal bar sits at the bottom of what is on screen. Under
          a shared vertical box, a tall card's bar was at its far end — out of
          reach until the box was scrolled down past the whole file. */}
			<div className="flex w-full min-w-0 flex-col gap-2">
				{sections.map((section, i) => (
					<FileDiffCard
						key={`${section.path ?? ''}-${i}`}
						section={section}
						file={file}
						maxHeight={maxHeight}
						variant={variant}
						hideHeader={omitHeader}
					/>
				))}
			</div>
		</div>
	);
});

const FileDiffCard = memo(function FileDiffCard({
	section,
	file,
	maxHeight,
	variant,
	hideHeader,
}: {
	section: Section;
	file?: string;
	/** Cap for the whole card. The card is a flex column, so the body shrinks
	 *  into whatever the header leaves — no hand-kept chrome height to drift. */
	maxHeight: number;
	variant: 'card' | 'inline';
	hideHeader: boolean;
}) {
	const title = section.path ?? file;
	const language = section.language ?? languageOf(file);
	const html = useHighlightedLines(section.code, language);
	const { ref: scrollRef, overflowing } = useOverflowX<HTMLDivElement>();
	const windowRange = useRowWindow(scrollRef, section, maxHeight);
	const inline = variant === 'inline';
	const virtualized = windowRange !== null;
	const start = windowRange
		? Math.min(windowRange.start, section.rows.length)
		: 0;
	const end = windowRange
		? Math.min(windowRange.end, section.rows.length)
		: section.rows.length;
	const visibleRows = virtualized
		? section.rows.slice(start, end)
		: section.rows;
	const topPad = virtualized ? start * ROW_HEIGHT : 0;
	const bottomPad = virtualized
		? Math.max(0, section.rows.length - end) * ROW_HEIGHT
		: 0;

	return (
		<div
			data-diff-card=""
			className={cn(
				`flex w-full min-w-0 flex-col overflow-hidden select-text
				[--diff-surface:var(--husk-bg)]`,
				// A dock resize or a sibling's expand must not re-lay out every row
				// of every other card.
				'[contain:content]',
				// Align card shell with the dock's shared raised card surface
				// (`bg-card` + `border-hairline` + `shadow-sidebar-active`). Inline,
				// the row's guide rail already draws that edge, so drop the shell.
				inline
					? ''
					: `border-hairline bg-card shadow-sidebar-active rounded-md border
						[--diff-surface:var(--husk-card)]`
			)}
			style={{ maxHeight }}
		>
			{!hideHeader && (
				<div
					className={cn(
						'flex flex-none items-center gap-1.5 leading-none',
						inline
							? 'text-text-secondary px-2.5 py-1 text-[11px]'
							: `border-hairline h-8 border-b
								bg-[color-mix(in_srgb,var(--husk-panel)_55%,var(--husk-card))]
								px-2.5 text-[11.5px]`
					)}
				>
					<FileCode
						aria-hidden="true"
						className={cn(
							'text-text-muted flex-none',
							inline ? 'h-3 w-3' : 'h-3.5 w-3.5'
						)}
					/>
					{title ? (
						<span
							className="text-text-primary min-w-0 truncate font-medium"
							title={title}
						>
							{title}
						</span>
					) : null}
					{(section.adds > 0 || section.dels > 0) && (
						<span
							className="ml-auto flex flex-none items-center gap-1.5 font-mono
								text-[11px] leading-none tabular-nums"
						>
							{section.adds > 0 && (
								<span className="text-emerald-700 dark:text-emerald-400">
									+{section.adds}
								</span>
							)}
							{section.dels > 0 && (
								<span className="text-rose-700 dark:text-rose-400">
									-{section.dels}
								</span>
							)}
						</span>
					)}
				</div>
			)}

			<div className="relative flex min-h-0 w-full flex-1 flex-col">
				<div
					ref={scrollRef}
					className={cn(
						'min-h-0 w-full flex-auto overflow-y-auto',
						// The bar's 6px is held as padding until a line overflows, so the
						// card is the same height either way. Highlighting lands after
						// mount and widens lines (bold keywords, italic comments); without
						// this, the bar appearing grew the card under the reader — and
						// WebKit has no scroll anchoring to absorb it.
						overflowing ? 'overflow-x-auto' : 'overflow-x-hidden pb-1.5'
					)}
				>
					{/* The gutter is sticky per row, so line numbers stay put while the
            code scrolls sideways — in a 260px dock, the first swipe used to
            take every number with it. */}
					<div
						className={cn(
							`w-max min-w-full pb-1
							[font-family:var(--husk-code-font,ui-monospace,SFMono-Regular,monospace)]
							text-[11.5px] leading-5 [tab-size:4]`,
							section.rows[0]?.kind === 'hunk' ? 'pt-0' : 'pt-1'
						)}
					>
						{virtualized && section.widest && (
							<div
								aria-hidden="true"
								className={cn(
									'pointer-events-none h-0 overflow-hidden whitespace-pre',
									section.widest.kind === 'code'
										? 'pr-3 pl-[82px]'
										: 'px-2.5 text-[10.5px]'
								)}
							>
								{section.widest.text}
							</div>
						)}
						{topPad > 0 && (
							<div aria-hidden="true" style={{ height: topPad }} />
						)}
						{visibleRows.map((row, i) => {
							const index = start + i;
							return (
								<DiffRow
									key={index}
									row={row}
									first={index === 0}
									html={row.code === undefined ? undefined : html?.[row.code]}
								/>
							);
						})}
						{bottomPad > 0 && (
							<div aria-hidden="true" style={{ height: bottomPad }} />
						)}
					</div>
				</div>
				<ScrollShadowsX scrollRef={scrollRef} />
			</div>
		</div>
	);
});

/** Colour a card of at most this many code lines before paint. A bigger diff
 *  mounts as plain text (same rows, same height) and gets its colours from the
 *  shared highlight queue. */
const SYNC_HIGHLIGHT_LINES = 80;
/** …and at most this many lines across every card in one commit: the dock
 *  opens on a turn's first change with all its small patches expanded, and a
 *  per-card cap alone still tokenized them all back to back. */
const SYNC_HIGHLIGHT_BUDGET = 160;
let syncSpent = 0;
let syncResetPending = false;

function takeSyncBudget(lines: number): boolean {
	if (syncSpent + lines > SYNC_HIGHLIGHT_BUDGET) return false;
	syncSpent += lines;
	if (!syncResetPending) {
		// A commit renders in one task; the budget refills for the next one.
		syncResetPending = true;
		setTimeout(() => {
			syncSpent = 0;
			syncResetPending = false;
		}, 0);
	}
	return true;
}

function useHighlightedLines(
	code: string[],
	language?: string
): string[] | undefined {
	const source = useMemo(() => code.join('\n'), [code]);
	const sync = useMemo(() => {
		if (!language || !source) return undefined;
		// A card folded and reopened, or the same patch in the stream and the
		// dock, is already coloured — that costs nothing to paint.
		const cached = peekHighlightedLines(source, language);
		if (cached) return cached;
		if (code.length <= SYNC_HIGHLIGHT_LINES && takeSyncBudget(code.length)) {
			return highlightCodeToLines(source, language);
		}
		return undefined;
	}, [code, language, source]);
	const [deferred, setDeferred] = useState<{
		source: string;
		lines: string[];
	} | null>(null);

	useEffect(() => {
		if (sync || !language || !source) return;
		return scheduleHighlightLines(source, language, (lines) =>
			setDeferred({ source, lines })
		);
	}, [sync, language, source]);

	if (sync) return sync;
	return deferred && deferred.source === source ? deferred.lines : undefined;
}

/** `overflow-x` is on only while a line is wider than the body.
 *
 *  A `scroll` track was reserved to dodge WebKit laying out an `auto`
 *  scrollbar only on a layout pass — a diff mounting during the dock's width
 *  transition kept a stale, missing bar. That cost a permanent 6px track whose
 *  thumb painted even with nothing to scroll. Measuring instead produces the
 *  hidden→auto style change (a layout pass) exactly when the content needs
 *  one. */
function useOverflowX<T extends HTMLElement>() {
	const ref = useRef<T>(null);
	const [overflowing, setOverflowing] = useState(false);

	useLayoutEffect(() => {
		const el = ref.current;
		if (!el) return;
		const measure = () => {
			// Both sides are rounded integers: a fractional dock width can read one
			// pixel over with nothing to scroll, which painted a 1px-travel bar.
			const next = el.scrollWidth - el.clientWidth > 1;
			setOverflowing((prev) => (prev === next ? prev : next));
		};
		measure();
		if (typeof ResizeObserver === 'undefined') return;
		const observer = new ResizeObserver(measure);
		observer.observe(el);
		// The track is `w-max`: a long line added by the highlight or by expanding
		// a capped diff changes its width, not the scrollport's.
		if (el.firstElementChild) observer.observe(el.firstElementChild);
		return () => observer.disconnect();
	}, []);

	return { ref, overflowing };
}

/** Track the visible slice of a tall diff card.
 *
 *  Starts windowed against `maxHeight` so frame 0 never mounts thousands of
 *  off-screen rows. If layout measures `clientHeight === 0` (e.g. jsdom), it
 *  returns `null` to render every row instead of collapsing to an empty box. */
function useRowWindow(
	scrollRef: RefObject<HTMLDivElement | null>,
	section: Section,
	maxHeight: number
): { start: number; end: number } | null {
	const count = section.rows.length;
	const enabled = count > VIRTUALIZE_MIN_ROWS;
	const compute = (scrollTop: number, height: number) => {
		const rawStart = Math.max(
			0,
			Math.floor(scrollTop / ROW_HEIGHT) - VIRTUALIZE_OVERSCAN
		);
		const start = Math.floor(rawStart / VIRTUALIZE_STEP) * VIRTUALIZE_STEP;
		const visible = Math.ceil(height / ROW_HEIGHT);
		const rawEnd = Math.min(
			count,
			Math.floor(scrollTop / ROW_HEIGHT) + visible + VIRTUALIZE_OVERSCAN
		);
		const end = Math.min(
			count,
			Math.ceil(rawEnd / VIRTUALIZE_STEP) * VIRTUALIZE_STEP
		);
		return { start, end };
	};
	const [windowState, setWindowState] = useState<{
		enabled: boolean;
		start: number;
		end: number;
	}>(() => {
		if (!enabled) return { enabled: false, start: 0, end: count };
		return { enabled: true, ...compute(0, maxHeight) };
	});

	useLayoutEffect(() => {
		if (!enabled) {
			setWindowState((prev) =>
				!prev.enabled ? prev : { enabled: false, start: 0, end: count }
			);
			return;
		}
		const el = scrollRef.current;
		if (!el) return;
		const update = () => {
			const height = el.clientHeight;
			if (height <= 0) {
				setWindowState((prev) =>
					!prev.enabled ? prev : { enabled: false, start: 0, end: count }
				);
				return;
			}
			const next = compute(el.scrollTop, height);
			setWindowState((prev) =>
				prev.enabled && prev.start === next.start && prev.end === next.end
					? prev
					: { enabled: true, ...next }
			);
		};
		update();
		el.addEventListener('scroll', update, { passive: true });
		const observer =
			typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(update);
		observer?.observe(el);
		return () => {
			el.removeEventListener('scroll', update);
			observer?.disconnect();
		};
	}, [scrollRef, enabled, count, maxHeight, section]);

	if (!enabled || !windowState.enabled) return null;
	return windowState;
}

const DiffRow = memo(function DiffRow({
	row,
	first = false,
	html,
}: {
	row: Row;
	first?: boolean;
	html?: string;
}) {
	// Full-width bands: the tint spans the whole track, the label inside sticks
	// to the scrollport's left edge like the line-number gutter does. The band
	// itself cannot stick — it is as wide as the track, so it has no room to.
	if (row.kind === 'hunk') {
		return (
			<div
				className={cn(
					`text-text-muted h-5
					bg-[color-mix(in_srgb,var(--husk-panel)_80%,var(--diff-surface))]
					px-2.5 text-[10.5px] leading-5 whitespace-pre select-none`,
					first
						? '[box-shadow:inset_0_-1px_0_color-mix(in_srgb,var(--husk-border)_60%,transparent)]'
						: '[box-shadow:inset_0_1px_0_color-mix(in_srgb,var(--husk-border)_60%,transparent),inset_0_-1px_0_color-mix(in_srgb,var(--husk-border)_60%,transparent)]'
				)}
			>
				<span className="sticky left-2.5 inline-block">{row.text}</span>
			</div>
		);
	}

	if (row.kind === 'meta') {
		return (
			<div
				className="text-text-muted h-5 px-2.5 text-[10.5px] leading-5
					whitespace-pre italic select-none"
			>
				<span className="sticky left-2.5 inline-block">{row.text}</span>
			</div>
		);
	}

	const codeClass = cn(
		'min-w-0 whitespace-pre pl-2 pr-3',
		row.kind === 'ctx' ? 'text-text-secondary' : 'text-text-primary'
	);

	return (
		<div
			className={cn(
				`grid h-5 grid-cols-[74px_1fr] items-stretch bg-[var(--row-tint)]
				leading-5`,
				ROW_TONE[row.kind]
			)}
		>
			{/* Opaque, so code scrolled under it does not show through: the row's
          tint laid over the card colour reads the same as the tint alone. */}
			<div
				className={cn(
					`sticky left-0 z-[1] grid grid-cols-[30px_30px_14px] text-[10.5px]
					tabular-nums select-none`,
					// Opaque, so code scrolled under the gutter does not show
					// through: the row's tint laid over the surface it sits on reads
					// the same as the tint alone. `--diff-surface` follows the
					// variant — a card paints `bg-card`, an inline diff paints the page.
					'[background:linear-gradient(var(--row-tint),var(--row-tint)),var(--diff-surface)]',
					`after:absolute after:inset-y-0 after:left-[60px] after:w-px
					after:content-['']`,
					'after:bg-[color-mix(in_srgb,var(--husk-diff-gutter-line)_75%,transparent)]'
				)}
			>
				<span
					className={cn(
						'px-1 text-right',
						row.kind === 'del'
							? 'text-rose-700 dark:text-rose-400'
							: 'text-text-muted'
					)}
				>
					{row.old ?? ''}
				</span>
				<span
					className={cn(
						'px-1 text-right',
						row.kind === 'add'
							? 'text-emerald-700 dark:text-emerald-400'
							: 'text-text-muted'
					)}
				>
					{row.cur ?? ''}
				</span>
				<span
					className={cn(
						'text-center',
						row.kind === 'add'
							? 'text-emerald-700 dark:text-emerald-400'
							: row.kind === 'del'
								? 'text-rose-700 dark:text-rose-400'
								: 'text-text-muted'
					)}
				>
					{row.kind === 'add' ? '+' : row.kind === 'del' ? '-' : ''}
				</span>
			</div>
			{html === undefined ? (
				<span className={codeClass}>{row.text || '\u00A0'}</span>
			) : (
				<span
					className={codeClass}
					dangerouslySetInnerHTML={{ __html: html || '\u00A0' }}
				/>
			)}
		</div>
	);
});

/** Row tints (`--row-tint`, shared by the row and its sticky gutter) and the
 *  gutter's 2px edge accent matching `workspace-files`'s indicator rail. */
const ROW_TONE: Record<'add' | 'del' | 'ctx', string> = {
	add: [
		'[--row-tint:var(--husk-diff-add-tint)]',
		"[&>div]:before:absolute [&>div]:before:inset-y-0 [&>div]:before:left-0 [&>div]:before:w-[2px] [&>div]:before:content-['']",
		'[&>div]:before:bg-[var(--husk-diff-add-fg)]',
	].join(' '),
	del: [
		'[--row-tint:var(--husk-diff-del-tint)]',
		"[&>div]:before:absolute [&>div]:before:inset-y-0 [&>div]:before:left-0 [&>div]:before:w-[2px] [&>div]:before:content-['']",
		'[&>div]:before:bg-[var(--husk-diff-del-fg)]',
	].join(' '),
	ctx: '[--row-tint:transparent]',
};

/** Metadata git emits between hunks — never rendered. */
const FILE_META =
	/^(index |new file mode |deleted file mode |old mode |new mode |similarity index |dissimilarity index |rename from |rename to |GIT binary patch|Binary files )/;

function visualWidth(text: string): number {
	let w = 0;
	for (let i = 0; i < text.length; i++) {
		const c = text.charCodeAt(i);
		if (c === 9) w += 8 - (w % 8);
		else if (c > 0x7f) w += 2;
		else w += 1;
	}
	return w;
}

function parseDiff(diff: string): Section[] {
	const sections: Section[] = [];
	const widestScore = new WeakMap<Section, number>();
	const trackWidth = (target: Section, text: string, kind: 'code' | 'band') => {
		const score = visualWidth(text) + (kind === 'code' ? 12 : 2);
		if (score > (widestScore.get(target) ?? -1)) {
			widestScore.set(target, score);
			target.widest = { text, kind };
		}
	};
	let section: Section | null = null;
	let oldNo = 0;
	let newNo = 0;
	let inHunk = false;

	const open = (path?: string): Section => {
		section = {
			path,
			rows: [],
			code: [],
			adds: 0,
			dels: 0,
			language: languageOf(path),
		};
		sections.push(section);
		inHunk = false;
		return section;
	};
	// A plain read: TS narrows `section` to its initial `null` otherwise, since
	// the assignments happen inside the closure below.
	const peek = (): Section | null => section;
	const current = (): Section => section ?? open();

	for (const raw of diff.split('\n')) {
		const line = raw.replace(/\r$/, '');
		const trimmed = line.trim();
		if (
			!trimmed ||
			trimmed === '*** Begin Patch' ||
			trimmed === '*** End Patch'
		)
			continue;

		const header = fileHeader(line);
		if (header !== undefined) {
			open(header ?? undefined);
			continue;
		}

		if (line.startsWith('--- ') || line.startsWith('+++ ')) {
			// apply_patch names a hunk's ends `a/file` / `b/file` when the diff text
			// carries no real path. The pair is a placeholder, not a filename.
			if (/^(?:---|\+\+\+) [ab]\/file$/.test(line)) continue;
			// `--- a/x` / `+++ b/x` name the file when no `diff --git` row did. A
			// deleted line that happens to start with `-- ` is only read as content
			// once a hunk is open and the line is not the a/ b/ form.
			if (!inHunk || /^(---|\+\+\+) [ab]\//.test(line)) {
				const path = cleanPath(line.slice(4));
				const active = peek();
				if (!active) {
					open(path);
				} else if (!active.path && path) {
					active.path = path;
					active.language = languageOf(path);
				}
				continue;
			}
		}

		if (line.startsWith('@@')) {
			const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
			// Section first: a headerless diff (the dock's hunk-only slices) opens
			// its section here, and `open()` resets `inHunk`.
			const target = current();
			inHunk = true;
			oldNo = hunk ? Number(hunk[1]) : 0;
			newNo = hunk ? Number(hunk[2]) : 0;
			target.rows.push({ kind: 'hunk', text: line });
			trackWidth(target, line, 'band');
			continue;
		}

		if (line.startsWith('\\')) continue; // "\ No newline at end of file"
		if (FILE_META.test(line)) continue;

		const target = current();
		if (line.startsWith('+')) {
			const text = line.slice(1);
			target.rows.push({
				kind: 'add',
				text,
				cur: inHunk ? newNo++ : undefined,
				code: target.code.length,
			});
			target.code.push(text);
			target.adds += 1;
			trackWidth(target, text, 'code');
		} else if (line.startsWith('-')) {
			const text = line.slice(1);
			target.rows.push({
				kind: 'del',
				text,
				old: inHunk ? oldNo++ : undefined,
				code: target.code.length,
			});
			target.code.push(text);
			target.dels += 1;
			trackWidth(target, text, 'code');
		} else if (line.startsWith(' ')) {
			const text = line.slice(1);
			target.rows.push({
				kind: 'ctx',
				text,
				old: inHunk ? oldNo++ : undefined,
				cur: inHunk ? newNo++ : undefined,
				code: target.code.length,
			});
			target.code.push(text);
			trackWidth(target, text, 'code');
		} else {
			target.rows.push({ kind: 'meta', text: line });
			trackWidth(target, line, 'band');
		}
	}

	return sections;
}

/** File header row → path (`null` = header with no usable path, `undefined` =
 *  not a header). */
function fileHeader(line: string): string | null | undefined {
	if (line.startsWith('*** ')) {
		const m = /^\*\*\*\s*(?:Add|Update|Delete)\s+File:\s*(.+)$/.exec(line);
		return m ? (cleanPath(m[1]) ?? null) : undefined;
	}
	if (line.startsWith('diff --git ')) {
		const m = /^diff --git a\/(.+?) b\/(.+)$/.exec(line);
		if (!m) return null;
		// The tool's placeholder pair, not a real filename.
		if (m[1] === 'file' && m[2] === 'file') return null;
		return cleanPath(m[2]) ?? null;
	}
	if (line.startsWith('Index: ')) return cleanPath(line.slice(7)) ?? null;
	const m = /^(?:added|deleted|modified|updated|patched)\s+(.+)$/.exec(line);
	if (m) return cleanPath(m[1]) ?? null;
	return undefined;
}

function cleanPath(raw: string): string | undefined {
	let path = raw.trim();
	if (path.startsWith('"') && path.endsWith('"')) path = path.slice(1, -1);
	// `fuzzy_patch` prefixes its diff with `patched {path} (line N)`.
	path = path.replace(/\s+\(line \d+\)$/, '').trim();
	if (!path || path === '/dev/null') return undefined;
	path = path.replace(/^[ab]\//, '');
	return path || undefined;
}

function languageOf(path?: string): string | undefined {
	if (!path) return undefined;
	const base = path.slice(path.lastIndexOf('/') + 1);
	const dot = base.lastIndexOf('.');
	if (dot <= 0) return undefined;
	const language = normalizeLanguage(base.slice(dot + 1));
	return supportsLanguage(language) ? language : undefined;
}
