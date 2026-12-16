import { OpenUIFence } from '../openui/fence';
import { memo, useEffect, useMemo, useRef, useState } from 'react';
import { cjk } from '@streamdown/cjk';
import { createMathPlugin } from '@streamdown/math';
import {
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
	parseWorkspaceFileReference,
	workspaceFileLinks,
	type WorkspaceFileTarget,
} from '@/features/workspace-files/file-reference';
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
	{ language: 'openui', component: OpenUIFence },
];
// An interrupted response may end without a closing fence. Show its data
// or source on replay instead of leaving a permanent loading indicator.
const answerRenderers: CustomRenderer[] = [
	...streamdownRenderers,
	{
		language: 'openui',
		component: (props) => <OpenUIFence {...props} isIncomplete={false} />,
	},
];

/** `$$…$$` always renders; `$…$` is on because these models write inline math far more often than prices. */
const streamdownMath = createMathPlugin({ singleDollarTextMath: true });

/** Lazy: ~1 MB of diagram engine for fences most answers never contain (fetched on idle, first diagram-looking fence). */
const MERMAID_FENCE = /^[ \t]*(?:```|~~~)[ \t]*mermaid\b/m;
let mermaidPluginPromise: Promise<DiagramPlugin> | null = null;
function loadMermaidPlugin(): Promise<DiagramPlugin> {
	// Theme baked into the plugin: passing it as the `mermaid` prop re-runs mermaid's global `initialize` on every render.
	mermaidPluginPromise ??= import('@streamdown/mermaid').then((m) =>
		m.createMermaidPlugin({ config: { theme: 'neutral' } })
	);
	return mermaidPluginPromise;
}

/**
 * Streaming fade (inert unless `isAnimating`): `blurIn`, 200 ms, word-level with
 * `maxBacklogMs: 120` — char-level measured 16.4 ms per commit against a 16.7 ms
 * frame budget. `streamFx` picks the surface: the answer opts in, a reasoning
 * trace stays static (18 ms/commit over 12k nodes when animated). No caret.
 */
const streamdownAnimate = {
	animation: 'blurIn',
	duration: 200,
	easing: 'ease-out',
	sep: 'word',
	maxBacklogMs: 120,
} as const;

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
	components = chatMarkdownComponents,
	streamFx = 'none',
	visualAnswers = false,
	workspaceRoot,
	onOpenWorkspaceFile,
}: {
	text: string;
	animating?: boolean;
	/** Block styling map. Defaults to the answer's; the reasoning panel passes
	 *  a muted variant so expanded thinking doesn't read as answer text. */
	components?: typeof chatMarkdownComponents;
	/** Streaming fade for this surface. Off by default; the answer opts in. */
	streamFx?: StreamFx;
	visualAnswers?: boolean;
	workspaceRoot?: string;
	onOpenWorkspaceFile?: (target: WorkspaceFileTarget) => void;
}) {
	const localLinks = Boolean(workspaceRoot && onOpenWorkspaceFile);
	const rehypePlugins = useMemo<
		React.ComponentProps<typeof Streamdown>['rehypePlugins']
	>(
		() =>
			localLinks
				? [
						defaultRehypePlugins.raw,
						[workspaceFileLinks, { root: workspaceRoot! }],
						defaultRehypePlugins.sanitize,
						defaultRehypePlugins.harden,
					]
				: undefined,
		[localLinks, workspaceRoot]
	);
	const scopedComponents = useMemo(() => {
		if (!localLinks) return components;
		const Link = components.a;
		return {
			...components,
			a: ({ href, children, ...props }: React.ComponentProps<'a'>) => {
				const target = href
					? parseWorkspaceFileReference(href, workspaceRoot!)
					: null;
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
	}, [components, localLinks, workspaceRoot, onOpenWorkspaceFile]);
	const needsMermaid = useMemo(() => MERMAID_FENCE.test(text), [text]);
	const [mermaidPlugin, setMermaidPlugin] = useState<DiagramPlugin | null>(
		null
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
		<Streamdown
			isAnimating={animating}
			plugins={plugins}
			shikiTheme={['github-dark', 'github-dark']}
			components={scopedComponents}
			rehypePlugins={rehypePlugins}
			icons={streamdownIcons}
			translations={streamdownTranslations}
			controls={streamdownControls}
			animated={streamFx === 'animate' ? streamdownAnimate : undefined}
		>
			{text}
		</Streamdown>
	);
});
