import {
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type CSSProperties,
} from 'react';
import { CodeLoadingSkeleton } from '../loading';
import { useScrollEdges } from '@/components/ui/scroll-edges';
import {
	codeHighlightPlugin,
	normalizeLanguage,
	type HighlightResult,
	type HighlightToken,
} from '@/lib/syntax-highlight';
import type { FileLocation, FilePreview } from '../../types';

import { PreviewStatus } from './status';

function languageOf(name: string) {
	const extension = name.split('.').pop()?.toLowerCase() ?? '';
	return normalizeLanguage(extension === 'md' ? 'markdown' : extension);
}

export function SourcePreview({
	file,
	large,
	location,
}: {
	file: FilePreview;
	large: boolean;
	location?: FileLocation;
}) {
	const source = file.text ?? '';
	// Bound DOM/tokenization cost independently of the backend's byte limit.
	const cap = large ? 1_000_000 : 200_000;
	const lineCap = large ? 10_000 : 2_000;
	const text = useMemo(
		() => source.slice(0, cap).split('\n').slice(0, lineCap).join('\n'),
		[source, cap, lineCap]
	);
	const language = languageOf(file.name);
	const [highlight, setHighlight] = useState<{
		code: string;
		language: string;
		result: HighlightResult | null;
	} | null>(null);
	useEffect(() => {
		let live = true;
		let settled = false;
		let fallback: ReturnType<typeof setTimeout> | undefined;
		setHighlight(null);
		const publish = (result: HighlightResult | null) => {
			if (!live) return;
			settled = true;
			if (fallback !== undefined) clearTimeout(fallback);
			setHighlight({ code: text, language, result });
		};
		try {
			const initial = codeHighlightPlugin.highlight(
				{ code: text, language },
				publish
			);
			// A lazy grammar failing to load must never leave an endless skeleton.
			// Plain text is readable immediately after this bounded upgrade window.
			if (!settled) fallback = setTimeout(() => publish(initial), 180);
		} catch {
			publish(null);
		}
		return () => {
			live = false;
			if (fallback !== undefined) clearTimeout(fallback);
		};
	}, [text, language]);
	const ready =
		highlight?.code === text && highlight.language === language
			? highlight
			: null;
	const lines: HighlightToken[][] = useMemo(
		() =>
			ready?.result?.tokens ?? text.split('\n').map((content) => [{ content }]),
		[ready, text]
	);
	const scroller = useRef<HTMLDivElement>(null);
	useScrollEdges(scroller, large && ready ? 'shadow' : false);
	const sourceLines = useMemo(() => source.split('\n'), [source]);
	const visibleLines = useMemo(() => text.split('\n'), [text]);
	const line = location?.line;
	const column = location?.column;
	let notice = '';
	if (line !== undefined) {
		if (
			!Number.isSafeInteger(line) ||
			line < 1 ||
			(column !== undefined && (!Number.isSafeInteger(column) || column < 1))
		)
			notice = '无效的行列位置。';
		else if (line > sourceLines.length)
			notice = `第 ${line} 行超出文件范围（共 ${sourceLines.length} 行）。`;
		else if (column !== undefined && column > sourceLines[line - 1].length + 1)
			notice = `第 ${line} 行的第 ${column} 列超出行范围。`;
		else if (
			line > visibleLines.length ||
			(column !== undefined && column > visibleLines[line - 1].length + 1)
		)
			notice = '目标位置超出当前预览范围；可展开预览查看。';
		else
			notice = `第 ${line} 行${column === undefined ? '' : `，第 ${column} 列`} · 只读`;
	}
	const located = line !== undefined && notice.endsWith('只读');
	useLayoutEffect(() => {
		if (!ready || !located || !scroller.current) return;
		const element = scroller.current.querySelector<HTMLElement>(
			'[aria-current="location"]'
		);
		if (!element) return;
		const pane = scroller.current;
		pane.scrollTop +=
			element.getBoundingClientRect().top -
			pane.getBoundingClientRect().top -
			pane.clientHeight / 2;
		const marker = element.querySelector<HTMLElement>('[data-source-column]');
		if (marker)
			pane.scrollLeft +=
				marker.getBoundingClientRect().left -
				pane.getBoundingClientRect().left -
				pane.clientWidth / 2;
	}, [ready, located, line, column, location?.activation]);
	return (
		<>
			{location?.fragment !== undefined && (
				<p className="workspace-files-note" role="status" aria-label="文件定位">
					已打开文档；暂不支持标题锚点定位：#{location.fragment}
				</p>
			)}
			{line !== undefined && (
				<p
					className="workspace-files-note border-hairline border-b"
					role="status"
					aria-label="文件定位"
				>
					{notice}
				</p>
			)}
			{text.length < source.length && (
				<p className="workspace-files-note">
					为保持流畅，仅显示前 {lineCap.toLocaleString()} 行 /{' '}
					{cap.toLocaleString()} 字符。{!large && '展开预览可阅读更多内容。'}
				</p>
			)}
			{ready ? (
				<div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
					<div
						ref={scroller}
						className="workspace-files-code-scroll"
						tabIndex={0}
						aria-label="文件源码"
						style={
							{
								'--workspace-gutter': `calc(${Math.max(3, String(lines.length).length)}ch + 20px)`,
							} as CSSProperties
						}
					>
						<div className="workspace-files-code-layout">
							<div className="workspace-files-gutter" aria-hidden="true">
								{lines.map((_, index) => (
									<span
										key={index}
										className="workspace-files-line-number"
										data-selected={
											located && line === index + 1 ? '' : undefined
										}
									>
										{index + 1}
									</span>
								))}
							</div>
							<pre>
								<code>
									{lines.map((tokens, index) => {
										let offset = 0;
										const selected = located && line === index + 1;
										return (
											<span
												className="workspace-files-code-line"
												key={index}
												data-line={index + 1}
												aria-current={selected ? 'location' : undefined}
											>
												{tokens.map((token, i) => {
													const at =
														column === undefined ? -1 : column - 1 - offset;
													offset += token.content.length;
													return (
														// The shared chat highlighter intentionally emits dark-only inline
														// colors. Preview uses semantic token classes and its own light/dark
														// editor palette; unclassified tokens inherit readable foreground.
														<span
															key={i}
															className={token.htmlAttrs?.className}
														>
															{selected &&
															at >= 0 &&
															at < token.content.length ? (
																<>
																	{token.content.slice(0, at)}
																	<mark data-source-column>
																		{token.content[at]}
																	</mark>
																	{token.content.slice(at + 1)}
																</>
															) : (
																token.content
															)}
														</span>
													);
												})}
												{selected &&
													column === visibleLines[index].length + 1 && (
														<mark data-source-column> </mark>
													)}
												{'\n'}
											</span>
										);
									})}
								</code>
							</pre>
						</div>
					</div>
				</div>
			) : (
				<CodeLoadingSkeleton />
			)}
			<PreviewStatus
				file={file}
				language={language || 'text'}
				lines={sourceLines.length}
			/>
		</>
	);
}
