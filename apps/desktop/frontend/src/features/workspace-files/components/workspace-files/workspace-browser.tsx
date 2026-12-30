import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useRef,
	useState,
} from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
	ChevronDown,
	ChevronRight,
	Folder,
	FolderOpen,
	Link,
	Maximize2,
	RefreshCw,
} from '@keyline-icons/react';
import { rememberFile } from '../../lib/recent-files';
import { WorkspaceFileIcon } from '../file-icon';
import { CodeLoadingSkeleton, DirectoryLoadingSkeleton } from '../loading';
import {
	Dialog,
	DialogContent,
	DialogTitle,
	DialogTrigger,
} from '@/components/ui/dialog';
import {
	DOCK_ROW,
	DOCK_CHEVRON_LANE,
	DOCK_GLYPH_LANE,
	DOCK_ICON_BUTTON,
	DOCK_TEXT_ACTION,
	DockChip,
} from '@/features/chat/components/dock/panel-ui';
import { cn } from '@/lib/utils';
import { TooltipSimple } from '@/components/ui/tooltip';
import type {
	FileLocation,
	DirectoryListing,
	FilePreview,
	WorkspaceEntry,
} from '../../types';
import {
	parseWorkspaceFileReference,
	type MarkdownResourceTarget,
} from '../../lib/file-reference';

import type { WorkspaceFilesProps } from './types';
import { WorkspaceFilesHeader } from './header';
import { PreviewBody } from '../file-preview';

type DirectoryState = {
	listing?: DirectoryListing;
	error?: string;
	loading?: boolean;
};
type PreviewState = {
	file?: FilePreview;
	path?: string;
	error?: string;
	loading?: boolean;
	location?: FileLocation;
};
export function WorkspaceBrowser({
	root,
	onBack,
	openRequest,
}: Pick<WorkspaceFilesProps, 'root' | 'onBack' | 'openRequest'>) {
	const [directories, setDirectories] = useState<
		Record<string, DirectoryState>
	>({});
	const [expanded, setExpanded] = useState<Set<string>>(new Set(['']));
	const [preview, setPreview] = useState<PreviewState>({});
	const [dialogOpen, setDialogOpen] = useState(false);
	const generation = useRef(0);
	const previewRequest = useRef(0);
	const requested = useRef(new Set<string>());
	const tree = useRef<HTMLDivElement>(null);
	const treeScroll = useRef(0);
	const lastOpened = useRef('');
	const restoreFocus = useRef(false);

	useLayoutEffect(() => {
		if (preview.path || !tree.current) return;
		tree.current.scrollTop = treeScroll.current;
		if (restoreFocus.current) {
			Array.from(
				tree.current.querySelectorAll<HTMLButtonElement>(
					'[data-workspace-path]'
				)
			)
				.find((button) => button.dataset.workspacePath === lastOpened.current)
				?.focus({ preventScroll: true });
			restoreFocus.current = false;
		}
	}, [preview.path]);

	function loadDirectory(path: string) {
		if (requested.current.has(path)) return;
		requested.current.add(path);
		const epoch = generation.current;
		setDirectories((current) => ({ ...current, [path]: { loading: true } }));
		void invoke<DirectoryListing>('workspace_list_files', { root, path })
			.then((listing) => {
				if (epoch === generation.current)
					setDirectories((current) => ({ ...current, [path]: { listing } }));
			})
			.catch((error) => {
				if (epoch === generation.current) {
					requested.current.delete(path);
					setDirectories((current) => ({
						...current,
						[path]: { error: String(error) },
					}));
				}
			});
	}

	useEffect(() => {
		loadDirectory('');
		return () => {
			generation.current += 1;
			previewRequest.current += 1;
			requested.current.clear();
		};
	}, [root]);

	function refresh() {
		generation.current += 1;
		previewRequest.current += 1;
		requested.current.clear();
		setDirectories({});
		setExpanded(new Set(['']));
		setPreview({});
		setDialogOpen(false);
		treeScroll.current = 0;
		lastOpened.current = '';
		loadDirectory('');
	}

	const openFile = useCallback(
		(entry: Pick<WorkspaceEntry, 'path'>, location?: FileLocation) => {
			treeScroll.current = tree.current?.scrollTop ?? treeScroll.current;
			lastOpened.current = entry.path;
			const id = ++previewRequest.current;
			const epoch = generation.current;
			setPreview({ path: entry.path, loading: true, location });
			void invoke<FilePreview>('workspace_preview_file', {
				root,
				path: entry.path,
			})
				.then((file) => {
					if (id === previewRequest.current && epoch === generation.current) {
						rememberFile(root, entry.path);
						setPreview({ path: entry.path, file, location });
					}
				})
				.catch((error) => {
					if (id === previewRequest.current && epoch === generation.current)
						setPreview({ path: entry.path, error: String(error), location });
				});
		},
		[root]
	);

	const navigate = useCallback(
		(target: MarkdownResourceTarget) => {
			setDialogOpen(false);
			openFile(target, { ...target, activation: previewRequest.current + 1 });
		},
		[openFile]
	);

	useEffect(() => {
		if (!openRequest || openRequest.workspaceRoot !== root) return;
		const target = parseWorkspaceFileReference(openRequest.path, root);
		if (!target || target.path !== openRequest.path) return;
		const parents = openRequest.path.split('/').slice(0, -1);
		let path = '';
		for (const part of parents) {
			path = path ? `${path}/${part}` : part;
			const directory = path;
			setExpanded((current) => new Set([...current, directory]));
			loadDirectory(directory);
		}
		setDialogOpen(false);
		openFile(target, openRequest);
	}, [openRequest, root]);

	function backToFiles() {
		previewRequest.current += 1;
		restoreFocus.current = true;
		setDialogOpen(false);
		setPreview({});
	}

	function toggleDirectory(path: string) {
		setExpanded((current) => {
			const next = new Set(current);
			if (next.has(path)) next.delete(path);
			else next.add(path);
			return next;
		});
		if (!expanded.has(path)) loadDirectory(path);
	}

	function previewHeader(modes?: React.ReactNode) {
		const path = preview.path!;
		const parent = path.split('/').slice(0, -1).join(' / ');
		const name = path.split('/').pop() ?? path;
		return (
			<WorkspaceFilesHeader
				modes={modes}
				parent={parent}
				name={name}
				path={path}
				onBack={backToFiles}
				backLabel="返回文件列表"
				icon={
					<WorkspaceFileIcon
						name={path}
						className="workspace-files-editor-icon"
					/>
				}
			>
				{preview.file &&
					(preview.file.kind === 'text' || preview.file.kind === 'image') && (
						<Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
							<TooltipSimple content="展开预览">
								<DialogTrigger asChild>
									<button
										type="button"
										className={DOCK_ICON_BUTTON}
										aria-label="展开预览"
									>
										<Maximize2 size={14} aria-hidden="true" />
									</button>
								</DialogTrigger>
							</TooltipSimple>
							<DialogContent
								className="workspace-files-dialog gap-0 overflow-hidden p-0"
								aria-describedby={undefined}
							>
								<PreviewBody
									header={(tabs) => (
										<header
											className="border-hairline flex h-[52px] shrink-0
												items-center gap-3 border-b pr-12 pl-4"
										>
											<div
												className="flex min-w-0 flex-1 items-center gap-2"
												title={path}
											>
												<WorkspaceFileIcon name={name} />
												<DialogTitle
													className="text-text-primary min-w-0 truncate text-sm
														font-medium tracking-normal"
													aria-label={path}
												>
													{name}
												</DialogTitle>
												{parent && (
													<span
														className="text-text-muted min-w-0 flex-1 truncate
															text-left text-xs [direction:rtl]"
													>
														<bdi dir="auto">{parent}</bdi>
													</span>
												)}
											</div>
											{tabs}
										</header>
									)}
									file={preview.file}
									large
									location={preview.location}
									root={root}
									onNavigate={navigate}
								/>
							</DialogContent>
						</Dialog>
					)}
			</WorkspaceFilesHeader>
		);
	}

	function renderDirectory(path: string, depth: number): React.ReactNode {
		const state = directories[path];
		if (!state || state.loading)
			return <DirectoryLoadingSkeleton depth={depth} />;
		if (state.error)
			return (
				<div className="workspace-files-note" role="alert">
					{state.error}
					<button
						className={DOCK_TEXT_ACTION}
						onClick={() => loadDirectory(path)}
					>
						重试
					</button>
				</div>
			);
		const listing = state.listing!;
		return (
			<>
				{listing.entries.length === 0 && (
					<p className="workspace-files-note">此目录为空</p>
				)}
				<ul className="workspace-files-list">
					{listing.entries.map((entry) => {
						const directory = entry.kind === 'directory';
						const isOpen = expanded.has(entry.path);
						return (
							<li key={entry.path}>
								<button
									className={cn(DOCK_ROW, directory && 'h-7')}
									style={{ paddingLeft: 8 + depth * 14 }}
									data-workspace-path={entry.path}
									aria-label={
										entry.kind === 'symlink'
											? `${entry.name}（符号链接）`
											: entry.name
									}
									title={entry.path}
									aria-expanded={directory ? isOpen : undefined}
									onClick={() =>
										directory ? toggleDirectory(entry.path) : openFile(entry)
									}
								>
									<span className={DOCK_CHEVRON_LANE}>
										{directory &&
											(isOpen ? (
												<ChevronDown size={14} />
											) : (
												<ChevronRight size={14} />
											))}
									</span>
									<span className={DOCK_GLYPH_LANE}>
										{directory ? (
											<Folder size={15} className="text-text-muted" />
										) : entry.kind === 'symlink' ? (
											<Link size={14} className="text-text-muted" />
										) : (
											<WorkspaceFileIcon name={entry.name} />
										)}
									</span>
									<span className="min-w-0 flex-1 truncate">{entry.name}</span>
									{entry.kind === 'symlink' && <DockChip>链接</DockChip>}
								</button>
								{directory && isOpen && renderDirectory(entry.path, depth + 1)}
							</li>
						);
					})}
				</ul>
				{listing.truncated && (
					<p className="workspace-files-note">
						目录内容过多，仅显示前 2,000 项。
					</p>
				)}
			</>
		);
	}

	return (
		<section
			className="workspace-files"
			aria-label="预览工作区文件"
			data-view={preview.path ? 'preview' : 'tree'}
		>
			{!preview.path && (
				<WorkspaceFilesHeader
					name={root.split(/[\\/]/).filter(Boolean).pop() ?? root}
					path={root}
					onBack={onBack}
					backLabel="返回侧栏"
					icon={
						<FolderOpen
							size={14}
							className="workspace-files-editor-icon"
							aria-hidden="true"
						/>
					}
				>
					<TooltipSimple content="刷新文件">
						<button
							type="button"
							className={DOCK_ICON_BUTTON}
							onClick={refresh}
							aria-label="刷新文件"
						>
							<RefreshCw size={14} aria-hidden="true" />
						</button>
					</TooltipSimple>
				</WorkspaceFilesHeader>
			)}
			{!preview.path ? (
				<div
					ref={tree}
					className="workspace-files-tree"
					aria-label="工作区目录"
				>
					{renderDirectory('', 0)}
				</div>
			) : (
				<section className="workspace-files-preview" aria-label="文件预览">
					{!preview.file && previewHeader()}
					{preview.loading && <CodeLoadingSkeleton label="正在读取文件" />}
					{preview.error && (
						<p className="workspace-files-note" role="alert">
							{preview.error}
						</p>
					)}
					{preview.file && (
						<PreviewBody
							header={previewHeader}
							file={preview.file}
							location={preview.location}
							root={root}
							onNavigate={navigate}
						/>
					)}
				</section>
			)}
		</section>
	);
}
