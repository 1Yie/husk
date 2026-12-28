import { useEffect, useRef, useState } from 'react';
import { useWorkspaceNavigation } from '@/lib/workspace-navigation';
import { openPath } from '@/lib/agent-ipc/index';
import { toast } from '@/lib/toast';
import { Tabs, TabsList, TabsTrigger, TabsContent } from '@/components/ui/tabs';
import { useScrollEdges } from '@/components/ui/scroll-edges';
import type { FileLocation, FilePreview } from '../../types';
import { type MarkdownResourceTarget } from '../../lib/file-reference';
import { WorkspaceMarkdown } from '../markdown-resources';

import { PreviewStatus, sizeLabel } from './status';
import { SourcePreview } from './source-preview';
import './file-preview.css';

type PreviewContext = {
	root: string;
	onNavigate: (target: MarkdownResourceTarget) => void;
};

type PreviewProps = PreviewContext & {
	header: (modes?: React.ReactNode) => React.ReactNode;
	file: FilePreview;
	large?: boolean;
	location?: FileLocation;
};

export function PreviewBody({
	header,
	file,
	large = false,
	location,
	root,
	onNavigate,
}: PreviewProps) {
	const navigation = useWorkspaceNavigation();
	if (file.kind === 'text' && /\.(md|markdown)$/i.test(file.name))
		return (
			<MarkdownPreview
				header={header}
				key={file.path}
				file={file}
				large={large}
				location={location}
				root={root}
				onNavigate={onNavigate}
			/>
		);
	if (file.kind === 'text')
		return (
			<>
				{header()}
				<SourcePreview file={file} large={large} location={location} />
			</>
		);
	// Only signature-verified raster MIME types from the read-only command are allowed.
	if (
		file.kind === 'image' &&
		file.data &&
		/^image\/(png|jpeg|gif|webp)$/.test(file.mime ?? '')
	) {
		return (
			<>
				{header()}
				<div className="workspace-files-image">
					<img alt={file.name} src={`data:${file.mime};base64,${file.data}`} />
				</div>
				<PreviewStatus file={file} />
			</>
		);
	}
	return (
		<>
			{header()}
			<p className="workspace-files-note">
				{file.kind === 'too_large'
					? '文件过大，无法预览。文本上限 2 MiB，图片上限 8 MiB。'
					: '二进制或不支持的文件，无法预览。'}
				<br />
				{sizeLabel(file.size)}
				{navigation?.root === root && (
					<>
						<br />
						<button
							type="button"
							className="mt-2 underline"
							onClick={() =>
								void openPath(file.path).catch((err) =>
									toast.error(`打开失败：${err}`)
								)
							}
						>
							用系统应用打开
						</button>
					</>
				)}
			</p>
		</>
	);
}

function MarkdownPreview({
	header,
	file,
	large = false,
	location,
	root,
	onNavigate,
}: PreviewProps) {
	const [source, setSource] = useState(location?.line !== undefined);
	const markdown = useRef<HTMLDivElement>(null);
	useScrollEdges(markdown, large && !source ? 'shadow' : false);
	useEffect(() => {
		setSource(location?.line !== undefined);
	}, [location?.activation, location?.line]);
	const text = file.text ?? '';
	const rendered = text.slice(0, 200_000);
	return (
		<Tabs
			className="flex min-h-0 flex-1 flex-col"
			value={source ? 'source' : 'preview'}
			onValueChange={(mode) => setSource(mode === 'source')}
		>
			{header(
				<TabsList
					aria-label="Markdown 显示模式"
					className="workspace-files-preview-modes h-7 shrink-0 p-0.5"
				>
					<TabsTrigger value="preview" className="px-2 text-xs">
						预览
					</TabsTrigger>
					<TabsTrigger value="source" className="px-2 text-xs">
						源码
					</TabsTrigger>
				</TabsList>
			)}
			<TabsContent
				value="preview"
				className="mt-0 flex min-h-0 flex-1 flex-col
					data-[state=inactive]:hidden"
			>
				{!source && location?.fragment !== undefined && (
					<p
						className="workspace-files-note"
						role="status"
						aria-label="文件定位"
					>
						已打开文档；暂不支持标题锚点定位：#{location.fragment}
					</p>
				)}
				<div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
					<div
						ref={markdown}
						className="workspace-files-markdown"
						aria-label="Markdown 预览"
					>
						<div className="workspace-files-markdown-body">
							<WorkspaceMarkdown
								text={rendered}
								root={root}
								documentPath={file.path}
								onNavigate={onNavigate}
							/>
							{rendered.length < text.length && (
								<p className="workspace-files-note">
									Markdown 预览仅渲染前 200,000 字符；源码模式可查看有界原文。
								</p>
							)}
						</div>
					</div>
				</div>
				<PreviewStatus
					file={file}
					language="Markdown"
					lines={text.split('\n').length}
				/>
			</TabsContent>
			<TabsContent
				value="source"
				className="mt-0 flex min-h-0 flex-1 flex-col
					data-[state=inactive]:hidden"
			>
				<SourcePreview file={file} large={large} location={location} />
			</TabsContent>
		</Tabs>
	);
}
