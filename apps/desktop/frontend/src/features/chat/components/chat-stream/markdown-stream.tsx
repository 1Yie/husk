import './markdown.css';
import { useWorkspaceNavigation } from '@/lib/workspace-navigation';
import { BlockIndex } from './history-state';
import { AdaptiveTables, answerMarkdownComponents } from './answer-markdown';
import { OpenUIFence } from '../openui/fence';
import { memo, useEffect, useMemo, useRef, useState } from 'react';
import { cjk } from '@streamdown/cjk';
import { createMathPlugin } from '@streamdown/math';
import {
	Block,
	type BlockProps,
	Streamdown,
	defaultRehypePlugins,
	type CustomRenderer,
	type CustomRendererProps,
	type DiagramPlugin,
	type StreamdownTranslations,
} from 'streamdown';
import { Check, Copy } from '@keyline-icons/react';
import { chatMarkdownComponents } from '@/features/chat/components/chat-stream/markdown-components';
import {
	resolveWorkspaceLink,
	workspaceFileLinks,
	type WorkspaceFileTarget,
} from '@/features/workspace-files/lib/file-reference';
import {
	codeHighlightPlugin,
	codeHighlightPluginStreaming,
} from '@/lib/syntax-highlight';
import { DiffView } from '@/features/chat/components/diff-view/index';

/** Streamdown's toolbar icons — module-level so the renderer's `icons` prop
 *  stays referentially stable (a fresh object defeats Streamdown's own
 *  per-block memo). */
export const streamdownIcons = {
	CheckIcon: Check,
	CopyIcon: Copy,
};

/** streamdown's own labels are English (copy/download, diagram controls) —
 *  untranslated they leak into a Chinese UI. Only the controls that still mount
 *  are listed: tables, images and links are drawn by `chatMarkdownComponents`,
 *  which replaces the default components that owned those labels. */
export const streamdownTranslations: Partial<StreamdownTranslations> = {
	close: '关闭',
	copied: '已复制',
	copyCode: '复制代码',
	downloadDiagram: '下载图表',
	downloadDiagramAsMmd: 'Mermaid 源码',
	downloadDiagramAsPng: 'PNG 图片',
	downloadDiagramAsSvg: 'SVG 图片',
	downloadFile: '下载文件',
	exitFullscreen: '退出全屏',
	mermaidFormatMmd: 'MMD',
	mermaidFormatPng: 'PNG',
	mermaidFormatSvg: 'SVG',
	resetView: '重置缩放',
	viewFullscreen: '全屏查看',
	zoomIn: '放大',
	zoomOut: '缩小',
};

const codeThemes = codeHighlightPlugin.getThemes();
/** Code blocks get no download button — expressed here so it never mounts. */
const streamdownControls = { code: { download: false } } as const;

/**
 * ```diff/```patch render through the approval cards' `DiffView`, plus the copy
 * affordance `DiffView` lacks. A half-arrived fence stays a plain preview: it
 * would parse to nothing and `DiffView` renders `null` for that.
 */
function DiffFence({ code, isIncomplete }: CustomRendererProps) {
	const [copied, setCopied] = useState(false);
	const timer = useRef<number | undefined>(undefined);
	useEffect(() => () => window.clearTimeout(timer.current), []);

	const copy = async () => {
		try {
			await navigator.clipboard.writeText(code);
			setCopied(true);
			window.clearTimeout(timer.current);
			timer.current = window.setTimeout(() => setCopied(false), 1600);
		} catch {
			// Clipboard denied — the patch stays selectable, which is the fallback.
		}
	};

	if (isIncomplete) {
		return (
			<pre
				className="w-full rounded-xl border border-neutral-200 bg-neutral-50
					px-3 py-2.5 font-mono text-[12px] leading-relaxed break-all
					whitespace-pre-wrap text-neutral-700 select-text"
			>
				{code}
			</pre>
		);
	}
	return (
		<div className="group/diff relative">
			<DiffView diff={code} maxHeight={420} />
			<button
				type="button"
				aria-label={copied ? '已复制' : '复制补丁'}
				onClick={() => void copy()}
				className="bg-panel/90 supports-[backdrop-filter]:bg-panel/70
					border-hairline absolute top-2 right-2 z-10 flex cursor-pointer
					items-center gap-1 rounded-md border px-1.5 py-1 text-[11px]
					text-neutral-500 opacity-0 transition-opacity
					group-hover/diff:opacity-100 hover:text-neutral-800"
			>
				{copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
				<span>{copied ? '已复制' : '复制'}</span>
			</button>
		</div>
	);
}

/** Fence language → component, for fences that are not code. */
export const streamdownRenderers: CustomRenderer[] = [
	{ language: ['diff', 'patch'], component: DiffFence },
];

const streamingRenderers: CustomRenderer[] = [
	...streamdownRenderers,
	{
		language: ['openui', 'openui-lang', 'openui-patch'],
		component: OpenUIFence,
	},
];
// An interrupted response may end without a closing fence. Show its data
// or source on replay instead of leaving a permanent loading indicator.
const answerRenderers: CustomRenderer[] = [
	...streamdownRenderers,
	{
		language: ['openui', 'openui-lang', 'openui-patch'],
		component: (props) => <OpenUIFence {...props} isIncomplete={false} />,
	},
];

/** `$$…$$` always renders; `$…$` is on because these models write inline math far more often than prices. */
const streamdownMath = createMathPlugin({ singleDollarTextMath: true });

/** Lazy: ~1 MB of diagram engine for fences most answers never contain (fetched on idle, first diagram-looking fence). */
const MERMAID_FENCE = /^[ \t]*(?:```|~~~)[ \t]*mermaid\b/m;
let loadedMermaid: DiagramPlugin | null = null;
let mermaidPluginPromise: Promise<DiagramPlugin> | null = null;
function loadMermaidPlugin(): Promise<DiagramPlugin> {
	// Theme baked into the plugin: passing it as the `mermaid` prop re-runs mermaid's global `initialize` on every render.
	mermaidPluginPromise ??= import('@streamdown/mermaid').then((m) => {
		loadedMermaid = m.createMermaidPlugin({ config: { theme: 'neutral' } });
		return loadedMermaid;
	});
	return mermaidPluginPromise;
}

// Streamdown wraps each CJK character in a span. Bound the number of animated
// nodes while leaving the complete Markdown and streaming plugins intact.
const MAX_ANIMATED_CHARS = 2048;
const streamdownAnimate = {
	animation: 'blurIn',
	duration: 150,
	easing: 'ease-out',
	sep: 'word',
	stagger: 0,
	maxBacklogMs: 0,
} as const;

function AnswerBlock(props: BlockProps) {
	return (
		<BlockIndex.Provider value={props.index}>
			<Block {...props} />
		</BlockIndex.Provider>
	);
}

export type StreamFx = 'animate' | 'none';

/** Streamdown in `memo`: a finished block's `text` reference is stable, so only
 * the block whose text changed re-renders. `plugins` is memoized on `animating` — a
 * fresh object would defeat Streamdown's own per-block memo (its comparator includes
 * `plugins`) and re-render every code block; while streaming it also selects the
 * complete-lines-only highlighter.
 *
 * Shared by the answer text, the reasoning panel and tool prose — the caller picks
 * the block styling through `components`. */
export const MemoStreamdown = memo(function MemoStreamdown({
	text,
	animating,
	surface = 'default',
	components = surface === 'answer'
		? answerMarkdownComponents
		: chatMarkdownComponents,
	streamFx = 'none',
	visualAnswers = false,
	userMentions = false,
	workspaceRoot,
	onOpenWorkspaceFile,
}: {
	text: string;
	animating?: boolean;
	/** Block styling map. The answer has its own table controls. The reasoning panel passes
	 *  a muted variant so expanded thinking doesn't read as answer text. */
	components?: typeof chatMarkdownComponents;
	surface?: 'default' | 'chat' | 'answer' | 'tool' | 'thinking';
	/** Streaming fade for this surface. Off by default; the answer opts in. */
	streamFx?: StreamFx;
	visualAnswers?: boolean;
	userMentions?: boolean;
	workspaceRoot?: string;
	onOpenWorkspaceFile?: (target: WorkspaceFileTarget) => void;
}) {
	const navigation = useWorkspaceNavigation();
	workspaceRoot ??= navigation?.root;
	onOpenWorkspaceFile ??= navigation?.openFile;
	const linked = navigation?.linked;
	const chatCode = surface !== 'default';
	const localLinks = Boolean(workspaceRoot && onOpenWorkspaceFile);
	const rehypePlugins = useMemo<
		React.ComponentProps<typeof Streamdown>['rehypePlugins']
	>(
		() =>
			localLinks
				? [
						defaultRehypePlugins.raw,
						[
							workspaceFileLinks,
							{ root: workspaceRoot!, linked, userMentions },
						],
						defaultRehypePlugins.sanitize,
						defaultRehypePlugins.harden,
					]
				: undefined,
		[localLinks, workspaceRoot, linked, userMentions]
	);
	const scopedComponents = useMemo(() => {
		const map = components;
		if (!localLinks) return map;
		const Link = components.a;
		return {
			...map,
			a: ({ href, children, ...props }: React.ComponentProps<'a'>) => {
				const target = href
					? resolveWorkspaceLink(href, workspaceRoot!, linked)
					: null;
				if (href && /^https?:\/\//i.test(href) && navigation) {
					return (
						<Link
							{...props}
							href={href}
							target={undefined}
							onClick={(event) => {
								event.preventDefault();
								navigation.openWeb(href);
							}}
						>
							{children}
						</Link>
					);
				}
				if (
					!target &&
					navigation &&
					href &&
					/^(?:[./\\]|file:|[a-z]:[\\/])/i.test(href)
				)
					return (
						<span title="文件不在当前工作区或已关联目录内">{children}</span>
					);
				if (!target)
					return (
						<Link href={href} {...props}>
							{children}
						</Link>
					);
				return (
					<Link
						{...props}
						href={href}
						target={undefined}
						onClick={(event) => {
							event.preventDefault();
							onOpenWorkspaceFile!(target);
						}}
					>
						{children}
					</Link>
				);
			},
		};
	}, [
		components,
		localLinks,
		workspaceRoot,
		onOpenWorkspaceFile,
		navigation,
		linked,
	]);
	const needsMermaid = useMemo(() => MERMAID_FENCE.test(text), [text]);
	const [mermaidPlugin, setMermaidPlugin] = useState<DiagramPlugin | null>(
		() => (needsMermaid ? loadedMermaid : null)
	);
	useEffect(() => {
		if (!needsMermaid || mermaidPlugin) return;
		let alive = true;
		void loadMermaidPlugin().then((plugin) => {
			if (alive) setMermaidPlugin(plugin);
		});
		return () => {
			alive = false;
		};
	}, [needsMermaid, mermaidPlugin]);

	const plugins = useMemo(
		() => ({
			cjk,
			math: streamdownMath,
			code: (animating
				? codeHighlightPluginStreaming
				: codeHighlightPlugin) as any,
			renderers: visualAnswers
				? animating
					? streamingRenderers
					: answerRenderers
				: streamdownRenderers,
			...(mermaidPlugin ? { mermaid: mermaidPlugin } : {}),
		}),
		[animating, mermaidPlugin, visualAnswers]
	);
	return (
		<AdaptiveTables.Provider
			value={visualAnswers && !animating && surface === 'answer'}
		>
			<Streamdown
				BlockComponent={surface === 'answer' ? AnswerBlock : undefined}
				className={chatCode ? `husk-chat-code husk-${surface}` : undefined}
				isAnimating={animating}
				plugins={plugins}
				shikiTheme={codeThemes}
				codeBlockMaxHeight={chatCode ? 0 : undefined}
				components={scopedComponents}
				rehypePlugins={rehypePlugins}
				icons={streamdownIcons}
				translations={streamdownTranslations}
				controls={streamdownControls}
				animated={
					streamFx === 'animate' && text.length <= MAX_ANIMATED_CHARS
						? streamdownAnimate
						: undefined
				}
			>
				{text}
			</Streamdown>
		</AdaptiveTables.Provider>
	);
});
