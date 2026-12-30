import { computerDetail, controlStatus } from './control-receipt';
import { useWorkspaceNavigation, webAddress } from '@/lib/workspace-navigation';
import { resolveWorkspaceLink } from '@/features/workspace-files/lib/file-reference';
import { memo, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { StepHistory } from '../chat-stream/history-state';
import { CursorText } from '@keyline-icons/react';
import { formatChipArgs, partialFailures, toolAction } from './tool-activity';
import {
	captureDetails,
	computerBatchChildren,
	parseComputerBatch,
	type ComputerBatchStepStatus,
} from './desktop-batch';
import { browserBatchChildren, parseBrowserBatch } from './browser-batch';
import { ActivityChevron } from '../activity-chevron';
import { ToolImageLink } from '../image-lightbox';
import { ComputerPreview } from './computer-preview';
import { AgentCard } from '@/features/chat/components/tool-chips/agent-card';
import { displayToolLabel } from '@/features/chat/components/tool-chips/display-label';
import { DiffView } from '@/features/chat/components/diff-view/index';
import { RowDetail } from '@/features/chat/components/tool-chips/row-detail';
import type { ChildSegment } from '@/features/chat/hooks/stream-view';
import {
	parseTodos,
	TodoRows,
} from '@/features/chat/components/todo-view/index';
import { highlightCodeToHtml } from '@/lib/syntax-highlight';
import { cn } from '@/lib/utils';
import { TooltipSimple } from '@/components/ui/tooltip';
import { ScrollShadowsX, useScrollEdges } from '@/components/ui/scroll-edges';

function detectLanguageFromPath(path: string): string {
	const clean = path.toLowerCase().trim();
	if (clean.endsWith('.ts')) return 'typescript';
	if (clean.endsWith('.tsx')) return 'tsx';
	if (clean.endsWith('.js') || clean.endsWith('.mjs') || clean.endsWith('.cjs'))
		return 'javascript';
	if (clean.endsWith('.jsx')) return 'jsx';
	if (clean.endsWith('.rs')) return 'rust';
	if (clean.endsWith('.py') || clean.endsWith('.pyw') || clean.endsWith('.pyi'))
		return 'python';
	if (clean.endsWith('.go')) return 'go';
	if (clean.endsWith('.json')) return 'json';
	if (clean.endsWith('.toml')) return 'toml';
	if (clean.endsWith('.yaml') || clean.endsWith('.yml')) return 'yaml';
	if (clean.endsWith('.md') || clean.endsWith('.markdown')) return 'markdown';
	if (clean.endsWith('.css')) return 'css';
	if (clean.endsWith('.scss') || clean.endsWith('.sass')) return 'scss';
	if (clean.endsWith('.html') || clean.endsWith('.htm')) return 'markup';
	if (
		clean.endsWith('.sh') ||
		clean.endsWith('.bash') ||
		clean.endsWith('.zsh')
	)
		return 'bash';
	if (clean.endsWith('.sql')) return 'sql';
	if (clean.endsWith('.c') || clean.endsWith('.h')) return 'c';
	if (
		clean.endsWith('.cpp') ||
		clean.endsWith('.hpp') ||
		clean.endsWith('.cc') ||
		clean.endsWith('.cxx')
	)
		return 'cpp';
	if (clean.endsWith('.cs')) return 'csharp';
	if (clean.endsWith('.java')) return 'java';
	if (clean.endsWith('.kt') || clean.endsWith('.kts')) return 'kotlin';
	if (clean.endsWith('.swift')) return 'swift';
	if (clean.endsWith('.xml') || clean.endsWith('.svg')) return 'markup';
	if (clean.endsWith('.dockerfile') || clean.includes('dockerfile'))
		return 'docker';
	if (clean.endsWith('.env') || clean.includes('.env')) return 'bash';
	return '';
}

function extractFilePath(chip: string): string {
	if (!chip) return '';
	try {
		const parsed = JSON.parse(chip);
		if (typeof parsed === 'string') return parsed;
		if (parsed.path) return String(parsed.path);
		if (parsed.file) return String(parsed.file);
		if (parsed.filename) return String(parsed.filename);
	} catch {
		// Not JSON — the chip is a plain path or summary, matched below.
	}
	const match = chip.match(/([a-zA-Z0-9_\-./\\]+\.[a-zA-Z0-9]+)/);
	if (match) return match[1];
	return chip;
}

function getToolLanguage(
	detailText: string,
	label: string,
	chip: string
): string {
	const firstLine = detailText.split('\n')[0] || '';
	const headerMatch = firstLine.match(/^([^\s\n\r(]+\.[a-zA-Z0-9]+)/);
	if (headerMatch) {
		const l = detectLanguageFromPath(headerMatch[1]);
		if (l) return l;
	}
	const filePath = extractFilePath(chip);
	if (filePath) {
		const l = detectLanguageFromPath(filePath);
		if (l) return l;
	}
	if (label === 'bash' || label === 'pty' || label === 'shell') {
		return 'bash';
	}
	return 'text';
}

// Keep the entire output scrollable and selectable. Only tokenize blocks
// as they come into view so a large command result doesn't freeze the chat.
const HIGHLIGHT_BLOCK_LINES = 100;

const HighlightedLine = memo(function HighlightedLine({
	line,
	lang,
}: {
	line: string;
	lang: string;
}) {
	// 1. Header line (e.g. "path/to/file.tsx (content_hash: ...)")
	if (/\(content_hash:\s*[a-f0-9]+\)/i.test(line)) {
		return (
			<div
				className="text-text-secondary mb-1 border-b border-neutral-200 pb-1.5
					font-mono font-medium whitespace-pre"
			>
				{line}
			</div>
		);
	}

	// 2. Line number prefix like "   5 | " or " 12 │ " or " 1: "
	const numMatch = line.match(/^(\s*\d+\s*[│|:]\s?)(.*)$/);
	if (numMatch) {
		const prefix = numMatch[1];
		const code = numMatch[2];
		const highlighted = highlightCodeToHtml(code, lang);
		return (
			<div
				className="-mx-1 rounded-xs bg-[color:var(--line-bg)] px-1 font-mono
					leading-5 whitespace-pre transition-colors
					hover:bg-[color-mix(in_srgb,var(--husk-n200)_40%,var(--line-bg))]"
			>
				<span
					data-code-line-number=""
					className="text-text-secondary inline-block min-w-[2.5rem] bg-inherit
						pr-2 text-right font-mono select-none"
				>
					{prefix}
				</span>
				<span dangerouslySetInnerHTML={{ __html: highlighted }} />
			</div>
		);
	}

	// 3. Truncation notice
	if (/^[….]*\s*\[truncated\s*—.*\]\s*[….]*$/i.test(line)) {
		return (
			<div
				className="mt-1 border-t border-neutral-200 pt-1.5 font-mono font-medium
					whitespace-pre text-amber-600 dark:text-amber-400/90"
			>
				{line}
			</div>
		);
	}

	// 4. Regular code / text line
	const highlighted = highlightCodeToHtml(line, lang);
	return (
		<div
			className="-mx-1 rounded-xs px-1 font-mono leading-5 whitespace-pre
				transition-colors
				hover:bg-[color-mix(in_srgb,var(--husk-n200)_40%,transparent)]"
		>
			<span dangerouslySetInnerHTML={{ __html: highlighted }} />
		</div>
	);
});

/** Strip ANSI codes and normalize newlines once per result. */
function normalizeDetailText(detailText: string): string {
	// 1. Strip ANSI escape codes (terminal color/style sequences that cause garbled text)
	let clean = detailText.replace(/\u001b\[[0-9;]*[a-zA-Z]/g, '');

	// 2. Normalize escaped newlines (e.g. from JSON serialization or double-encoding) and carriage returns
	if (clean.includes('\\n')) {
		clean = clean.replace(/\\r\\n/g, '\n').replace(/\\n/g, '\n');
	}
	clean = clean.replace(/\r\n/g, '\n').replace(/\r/g, '\n');

	// 3. Fix squashed output where newlines were collapsed into spaces before line numbers:
	// e.g. "path (content_hash: ...) 5 | func... 13 | func..." -> "...\n 5 | func...\n 13 | func..."
	clean = clean.replace(/([^\n])\s+(\d+\s*[│|:]\s?)/g, '$1\n$2');
	return clean;
}

function scriptToolBreakdown(children: ToolChipRow[]) {
	const counts = new Map<string, number>();
	for (const child of children) {
		const key = child.label === 'skill' ? toolAction(child).name : child.label;
		counts.set(key, (counts.get(key) ?? 0) + 1);
	}
	return Array.from(counts, ([name, count]) =>
		count === 1
			? displayToolLabel(name)
			: `${displayToolLabel(name)} × ${count}`
	).join('、');
}

/** A patch, not prose that merely mentions one. The markers are line-anchored
 *  and a changed line has to follow: a shell transcript, a grep hit or an HTML
 *  dump that happened to contain `---` or `@@` used to render as an empty
 *  `+0 -0` diff card. */
const DIFF_HEADER =
	/^(?:diff --git |\*\*\* Begin Patch|@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@)/m;
const DIFF_FILE_HEADER = /^--- \S.*\n\+\+\+ \S/m;
const DIFF_CHANGED = /^[+-][^+-]/m;

function isDiffText(text: string): boolean {
	if (!text) return false;
	return (
		(DIFF_HEADER.test(text) || DIFF_FILE_HEADER.test(text)) &&
		DIFF_CHANGED.test(text)
	);
}

export type ToolChipRow = {
	imagePaths?: string[];
	/** Calls emitted inside this one. Batches retain a parent row and an indented list. */
	children?: ToolChipRow[];
	/** A delegated subagent: rendered as an agent card — name, task, prose
	 * body — instead of a tool line, because it is a second agent, not a call. */
	kind?: 'agent';
	/** On an agent card: the id a `SteerChild` names to reach this child. */
	childId?: number;
	/** On an agent card: it parked on a question for the parent agent. */
	waiting?: string;
	/** On an agent card: it was started detached and outlives its turn. */
	background?: boolean;
	/** On an agent card: its body in arrival order — reasoning, text and tool
	 *  runs (by index into `children`) interleaved, like a turn's own steps. */
	segments?: ChildSegment[];
	chip: string;
	detail?: string[];
	id: string;
	callId?: string;
	label: string;
	status: 'aborted' | 'done' | 'queued' | 'running' | 'rejected';
	uiType?: string;
	batchStep?: {
		action: string;
		verb: string;
		target: string;
		status: ComputerBatchStepStatus;
	};
	approval?: {
		requestId: number;
		diff: string;
		resolved?: boolean;
		approved?: boolean;
		/** Closed by the timeout rather than a verdict — the row says 审批超时. */
		timedOut?: boolean;
	};
};

/** Keep the phase header on an active call, including a running batch item.
 *  While the round's calls are queued the header counts them, so the collapsed
 *  row says that work is still to come instead of reading as finished. */
export function toolActivityPreview(rows: ToolChipRow[]): string {
	const preview = (item: ToolChipRow) => {
		const { name, detail } =
			item.label === 'skill'
				? toolAction(item)
				: { name: displayToolLabel(item.label), detail: formatChipArgs(item) };
		return detail ? `${name} ${detail}` : name;
	};
	const row = rows.find((item) => item.status === 'running');
	if (row) {
		if (row.children?.some((item) => item.status === 'running')) {
			const active = toolActivityPreview(row.children);
			return row.label === 'codemode'
				? `${displayToolLabel(row.label)} 调用 ${active}`
				: active;
		}
		return preview(row);
	}
	const queued = rows.filter((item) => item.status === 'queued').length;
	if (queued > 0) return `${queued} 个调用排队中`;
	const last = rows[rows.length - 1];
	return last ? preview(last) : '';
}

function DetailBlock({
	lines,
	start,
	lang,
	source,
}: {
	lines: string[];
	start: number;
	lang: string;
	source: boolean;
}) {
	const block = useRef<HTMLDivElement>(null);
	const [highlight, setHighlight] = useState(
		() => start === 0 || typeof IntersectionObserver === 'undefined'
	);
	useEffect(() => {
		const node = block.current;
		if (!node || highlight) return;
		const observer = new IntersectionObserver(
			([entry]) => {
				if (entry.isIntersecting) setHighlight(true);
			},
			{ root: node.closest('[data-tool-output]'), rootMargin: '400px 0px' }
		);
		observer.observe(node);
		return () => observer.disconnect();
	}, [highlight]);

	return (
		<div ref={block} className="leading-5 whitespace-pre">
			{highlight
				? lines.map((line, index) => (
						<div
							key={index}
							className="min-h-5"
							data-code-line={source ? start + index + 1 : undefined}
						>
							<HighlightedLine line={line} lang={lang} />
						</div>
					))
				: lines.join('\n') + '\n'}
		</div>
	);
}

function DetailLines({
	detailText,
	label,
	chip,
	source = false,
}: {
	detailText: string;
	label: string;
	chip: string;
	source?: boolean;
}) {
	const clean = useMemo(
		() =>
			source || label === 'codemode'
				? detailText
				: normalizeDetailText(
						label === 'computer' ? computerDetail(detailText) : detailText
					),
		[detailText, source, label]
	);
	const blocks = useMemo(() => {
		const lines = clean.split('\n');
		const blocks: string[][] = [];
		for (const [index, line] of lines.entries()) {
			if (index % HIGHLIGHT_BLOCK_LINES === 0) blocks.push([]);
			blocks[blocks.length - 1].push(source ? `${index + 1} │ ${line}` : line);
		}
		return blocks;
	}, [clean, source]);
	const lang = useMemo(
		() => (source ? 'javascript' : getToolLanguage(clean, label, chip)),
		[clean, label, chip, source]
	);
	if (!clean) return null;
	return blocks.map((lines, index) => (
		<DetailBlock
			key={index}
			lines={lines}
			start={index * HIGHLIGHT_BLOCK_LINES}
			lang={lang}
			source={source}
		/>
	));
}

/** Raw tool output: a fixed-height box that scrolls both ways. The vertical
 *  edges ride the frame's `data-scroll-shadow` pair, the sides are the two
 *  strips — a clipped line has to say which way the rest of it is. */
const DetailScroll = memo(function DetailScroll({
	children,
}: {
	children: React.ReactNode;
}) {
	const ref = useRef<HTMLDivElement>(null);
	useScrollEdges(ref);
	return (
		<div className="relative">
			<div
				ref={ref}
				data-tool-output=""
				className="max-h-[400px] overflow-x-auto overflow-y-auto
					px-[var(--code-inset)] py-1 font-mono text-[11.5px] leading-relaxed
					text-neutral-700 select-text [--code-inset:0.75rem]"
			>
				{/* Share the longest line's width across all blocks. */}
				<div className="min-w-max [--line-bg:var(--code-bg,var(--husk-bg))]">
					{children}
				</div>
			</div>
			<ScrollShadowsX scrollRef={ref} />
		</div>
	);
});

/** The task board as rows. `TodoView` draws it as its own card — border,
 *  background, header and progress bar — which inside a tool row stacked a
 *  second surface on the stream. The rows are the payload, and the row's own
 *  label already says what happened to the list. */
const TodoDetail = memo(function TodoDetail({ content }: { content: string }) {
	const { items } = useMemo(() => parseTodos(content), [content]);
	if (items.length === 0) {
		return (
			<div
				className="max-h-[400px] overflow-y-auto px-3 py-1 font-mono
					text-[11.5px] leading-relaxed whitespace-pre-wrap text-neutral-700
					select-text"
			>
				{content}
			</div>
		);
	}
	return (
		<div className="max-h-[400px] overflow-y-auto px-2 py-1 select-text">
			<TodoRows items={items} />
		</div>
	);
});

export function ToolChips({
	rows,
	renderProse,
	workspaceRoot,
	sessionKey,
}: {
	rows: ToolChipRow[];
	workspaceRoot?: string;
	sessionKey?: string;
	/** Markdown renderer for an agent card's body (the child's streamed text and
	 * its final report read as prose, not as tool output). */
	renderProse?: (text: string) => React.ReactNode;
}) {
	const navigation = useWorkspaceNavigation();
	const step = useContext(StepHistory);
	const [overrides, setOverrides] = useState(new Map<string, boolean>());
	const rowKey = (id: string) => `${step?.id}:tool:${id}`;
	const isRowOpen = (row: ToolChipRow) => {
		const key = rowKey(row.id);
		const override = overrides.get(key) ?? step?.state.toggles.get(key);
		if (override != null) return override;
		if (row.approval && !row.approval.resolved) return true;
		return row.label === 'todo' || row.uiType === 'todo';
	};

	const toggleRow = (id: string, currentlyOpen: boolean) => {
		const key = rowKey(id);
		step?.state.toggles.set(key, !currentlyOpen);
		setOverrides((prev) => new Map(prev).set(key, !currentlyOpen));
	};

	if (rows.length === 0) return null;

	const renderRow = (row: ToolChipRow, depth = 0) => {
		const root = workspaceRoot || navigation?.root;
		const images =
			root && row.imagePaths?.length
				? {
						root,
						paths: row.imagePaths,
						linked: navigation?.linked,
						sessionKey,
					}
				: null;
		if (row.kind === 'agent') {
			return (
				<AgentCard
					key={row.id}
					row={row}
					renderProse={renderProse}
					renderRow={(c) => renderRow(c, 1)}
				/>
			);
		}

		const partial = partialFailures(row);
		const failedCount = partial?.failed;

		const delegates =
			row.label === 'delegate' &&
			row.children?.some((child) => child.kind === 'agent');
		const rowOpen = isRowOpen(row);
		const script = row.label === 'codemode';
		const source = script ? row.chip : '';
		const rawDetail = row.detail?.join('\n') ?? '';
		const header = script
			? /^Script (completed|failed)\nWall time: ([\d.]+s)\n?/.exec(rawDetail)
			: null;
		const detailText = script
			? rawDetail.slice(header?.[0].length ?? 0)
			: rawDetail.trim();
		// A timed-out card was closed by nobody's verdict — it must not read as a
		// plain 已中断, so the timeout is checked before the resolved branches.
		const issue = row.status === 'done' && controlStatus(row.label, detailText);
		const statusText = row.approval?.timedOut
			? '审批超时'
			: row.approval && !row.approval.resolved
				? '待批准'
				: issue
					? issue.summary
					: row.batchStep?.status === 'failed'
						? '失败'
						: row.batchStep?.status === 'skipped'
							? '未执行'
							: row.status === 'rejected'
								? '已拒绝'
								: failedCount
									? `${failedCount} 个失败`
									: header?.[1] === 'failed'
										? '失败'
										: row.status === 'aborted' ||
											  (row.approval?.resolved && !row.approval?.approved)
											? '已中断'
											: row.status === 'queued'
												? '排队中'
												: row.status === 'running'
													? '进行中'
													: '完成';

		const isDiff =
			row.label !== 'batch_execute' &&
			!script &&
			(row.uiType === 'diff' ||
				Boolean(row.approval?.diff) ||
				isDiffText(detailText));

		const diffContent =
			isDiff && detailText.length > 0
				? detailText
				: (row.approval?.diff ?? (isDiff ? detailText : null));

		const isTodo =
			row.label !== 'batch_execute' &&
			!script &&
			(row.label === 'todo' ||
				row.uiType === 'todo' ||
				(detailText.includes('Todo List:') && detailText.includes('[')) ||
				/\[[ xX]\]\s*#?\d+/i.test(detailText));

		const computerBatch =
			row.label === 'computer' && !row.batchStep
				? parseComputerBatch(detailText)
				: null;
		const browserBatch =
			row.label === 'browser_act' && !row.batchStep
				? parseBrowserBatch(detailText)
				: null;
		const children = computerBatch
			? computerBatchChildren(row, computerBatch)
			: browserBatch
				? browserBatchChildren(row, browserBatch)
				: row.children;
		const capture = captureDetails(row, detailText, computerBatch);
		const output = capture?.output ?? detailText;
		const isCapture =
			row.label === 'computer' ||
			row.label === 'screenshot' ||
			row.label === 'browser_screenshot';
		const browserImage =
			browserBatch &&
			children?.some((child) => child.label === 'browser_screenshot');

		const hasOutput = Boolean(source || diffContent || header || output);
		const renderContent = (
			previewImage: React.ReactElement | null
		): React.ReactElement => {
			const hasDetail = hasOutput || Boolean(previewImage);
			const {
				Icon: BaseIcon,
				name,
				label,
				detail: fullChipText,
				localized,
			} = toolAction(row);
			const Icon = computerBatch ? CursorText : BaseIcon;
			const displayChipText = delegates
				? ''
				: script && partial
					? `调用工具 ${partial.total} 次`
					: fullChipText;
			const url = webAddress(displayChipText);
			const file =
				navigation &&
				/^(?:smart_read|read_file|fs_read|read|apply_patch|edit_file|write_file|fs_write|fuzzy_patch|web_download|view_image|office_(?:create|open|save))$/.test(
					row.label
				) &&
				!/[,\n]|^\{/.test(displayChipText)
					? resolveWorkspaceLink(
							displayChipText,
							navigation.root,
							navigation.linked
						)
					: null;
			const preview =
				navigation && url
					? () => navigation.openWeb(url)
					: navigation && file
						? () => navigation.openFile(file)
						: undefined;
			// A workspace path already opens the file in the dock. For captures
			// and galleries use the filename itself as the lightbox trigger.
			const imagePath =
				row.label === 'web_download' || row.label === 'view_image';
			const imageLink =
				images &&
				!isCapture &&
				!browserImage &&
				(!file || images.paths.length > 1) ? (
					<ToolImageLink
						key={sessionKey}
						{...images}
						label={imagePath && !url ? displayChipText : undefined}
					/>
				) : null;
			const inlineImage =
				imageLink && (!displayChipText || (imagePath && !url));
			const hasPreview = Boolean(preview || inlineImage);
			const Summary = hasPreview ? 'div' : 'button';
			const toggle = hasDetail ? () => toggleRow(row.id, rowOpen) : undefined;
			const quiet =
				!failedCount &&
				!issue &&
				!row.approval &&
				(row.status === 'done' || (localized && row.status === 'running'));
			const showParent =
				!delegates ||
				hasDetail ||
				row.approval ||
				(row.status !== 'done' && row.status !== 'running');

			return (
				<div key={row.id} className="w-full">
					{delegates && (
						<div className="flex min-w-0 flex-col gap-0.5">
							{row.children?.map((c) => renderRow(c, depth + 1))}
						</div>
					)}
					{showParent && (
						<>
							<Summary
								aria-expanded={!hasPreview && hasDetail ? rowOpen : undefined}
								className={cn(
									`flex min-h-7 w-fit max-w-full items-center gap-2 rounded-md
									px-1.5 text-left text-[13px] font-normal text-neutral-500
									transition-colors select-none`,
									hasDetail
										? `cursor-pointer hover:text-neutral-800
											focus-visible:ring-1 focus-visible:ring-neutral-400`
										: 'cursor-default',
									hasDetail && rowOpen && 'text-neutral-700'
								)}
								onClick={toggle}
								type={hasPreview ? undefined : 'button'}
							>
								<Icon
									size={15}
									strokeWidth={1.7}
									aria-hidden
									className="shrink-0 opacity-80"
								/>
								<span className="shrink-0">
									{delegates ? '委派结果' : label}
								</span>
								{localized && (row.label !== 'skill' || label !== name) && (
									<span className="sr-only">{name}</span>
								)}
								{inlineImage ? (
									imageLink
								) : displayChipText ? (
									<TooltipSimple
										content={
											<div
												className="max-h-60 max-w-xl overflow-y-auto font-mono
													text-xs leading-relaxed break-all whitespace-pre-wrap
													select-text"
											>
												{script && row.children
													? scriptToolBreakdown(row.children)
													: fullChipText}
											</div>
										}
										side="top"
										sideOffset={6}
										className="max-w-xl p-2.5 shadow-xl select-text"
									>
										<span
											className={cn(
												'min-w-0 truncate text-inherit',
												preview && 'cursor-pointer'
											)}
											role={preview ? 'link' : undefined}
											tabIndex={preview ? 0 : undefined}
											title={preview && url ? '在侧栏打开网页' : undefined}
											onClick={
												preview &&
												((event) => {
													event.stopPropagation();
													preview();
												})
											}
											onKeyDown={
												preview &&
												((event) => {
													if (event.key === 'Enter') {
														event.preventDefault();
														preview();
													}
												})
											}
										>
											{displayChipText}
										</span>
									</TooltipSimple>
								) : null}
								<span
									className={cn(
										quiet ? 'sr-only' : 'shrink-0 text-xs',
										!quiet &&
											row.status !== 'running' &&
											row.status !== 'queued' &&
											'text-amber-700 dark:text-amber-400'
									)}
								>
									{statusText}
								</span>
								{hasDetail &&
									(hasPreview ? (
										<button
											type="button"
											className="-mx-1.5 inline-flex min-h-7 shrink-0
												cursor-pointer items-center px-1.5 focus-visible:ring-1
												focus-visible:ring-neutral-400"
											aria-label={rowOpen ? '收起工具详情' : '展开工具详情'}
											aria-expanded={rowOpen}
										>
											<ActivityChevron open={rowOpen} />
										</button>
									) : (
										<ActivityChevron open={rowOpen} />
									))}
							</Summary>
							{!inlineImage && !hasDetail && imageLink}
						</>
					)}

					{hasDetail ? (
						<RowDetail open={rowOpen}>
							{/* One guide rail for every kind of detail — a diff, the task
                board or raw output — so a tool row reads as one column instead
                of a card floating on top of the stream. */}
							<div
								className="ml-[calc(0.375rem+7px)] overflow-hidden border-l
									border-[color-mix(in_srgb,var(--husk-n200)_70%,transparent)]"
							>
								{rowOpen && previewImage}
								{rowOpen && !inlineImage && imageLink}
								{!hasOutput ? null : diffContent ? (
									<DiffView
										diff={diffContent}
										maxHeight={600}
										variant="inline"
									/>
								) : isTodo ? (
									<TodoDetail content={detailText} />
								) : (
									<DetailScroll>
										{source && (
											<DetailLines
												label={row.label}
												chip=""
												detailText={source}
												source
											/>
										)}
										{script && (header || detailText) && (
											<div
												className={cn(
													'mb-1 font-sans text-[11px] text-neutral-500',
													source && 'mt-2 border-t border-neutral-200 pt-2'
												)}
											>
												{detailText ? '输出' : '无输出'}
												{header && ` ${header[2]}`}
											</div>
										)}
										<DetailLines
											detailText={output}
											label={row.label}
											chip={script ? '' : row.chip}
										/>
									</DetailScroll>
								)}
							</div>
						</RowDetail>
					) : null}

					{/* Center the 1px guide on the 15px icon after the 0.375rem inset. */}
					{!delegates && children && children.length > 0 ? (
						<div
							className="mt-1 ml-[calc(0.375rem+7px)] flex flex-col gap-1
								border-l
								border-[color-mix(in_srgb,var(--husk-n200)_70%,transparent)]
								pl-2.5"
						>
							{children.map((c) => renderRow(c, depth + 1))}
						</div>
					) : null}
				</div>
			);
		};
		if (!isCapture || !images || capture?.expired) return renderContent(null);
		return (
			<ComputerPreview
				key={JSON.stringify([row.id, images])}
				images={images}
				dimensions={capture?.dimensions}
			>
				{renderContent}
			</ComputerPreview>
		);
	};

	/* The collapse header lives on the status row above (`AssistantStatus`
	 *  owns open state + the "N 次工具调用" label) — this is just the rows. */
	return (
		<div data-history-rows="" className="flex w-full min-w-0 flex-col gap-1">
			{rows.map((row) => renderRow(row))}
		</div>
	);
}
