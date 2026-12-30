import {
	memo,
	useEffect,
	useMemo,
	useRef,
	useState,
	type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import {
	ArrowUpRight,
	FileDiff,
	FolderOpen,
	Globe,
	Search,
	SquareTerminal,
	X,
} from '@keyline-icons/react';
import { useLayoutStore } from '@/app/layout/layout-store';
import { WorkspaceFileIcon } from '@/features/workspace-files/components/file-icon';
import { listFiles, type FileItem } from '@/lib/agent-ipc/sessions';
import { bindingLabel } from '@/lib/shortcuts';
import { useShortcutStore } from '@/lib/shortcuts-store';
import {
	FOCUS_RING,
	SURFACE_OVERLAY_HOVER,
	SURFACE_OVERLAY_SELECTED,
} from '@/lib/theme';
import { cn } from '@/lib/utils';
import { useWorkspaceNavigation, webAddress } from '@/lib/workspace-navigation';
import { DOCK_GLYPH_LANE, DOCK_ROW, splitPath } from './panel-ui';

const MAX_RESULTS = 8;

const KNOWN_WEB_TLDS = new Set([
	'ai',
	'app',
	'cc',
	'cn',
	'co',
	'com',
	'dev',
	'edu',
	'gg',
	'gov',
	'info',
	'io',
	'me',
	'net',
	'org',
	'sh',
	'so',
	'tv',
	'uk',
	'us',
	'xyz',
]);

function isLocalAuthority(raw: string): boolean {
	const authority = raw.split(/[/?#]/, 1)[0].toLowerCase();
	const host = authority.startsWith('[')
		? authority.slice(0, authority.indexOf(']') + 1)
		: authority.replace(/:\d+$/, '');
	return (
		host === 'localhost' ||
		host === '127.0.0.1' ||
		host === '0.0.0.0' ||
		host === '[::1]' ||
		host.endsWith('.localhost') ||
		host.endsWith('.local') ||
		/^10\.\d+\.\d+\.\d+$/.test(host) ||
		/^192\.168\.\d+\.\d+$/.test(host) ||
		/^172\.(1[6-9]|2\d|3[01])\.\d+\.\d+$/.test(host)
	);
}

/** Resolve user input into an HTTP(S) URL when it clearly names a web target.
 *  Avoids misclassifying source files like `App.tsx` or `Cargo.toml` as domains. */
function resolveOmniboxUrl(raw: string): string | undefined {
	const trimmed = raw.trim();
	if (!trimmed || /\s/.test(trimmed)) return undefined;
	if (/^https?:\/\//i.test(trimmed)) return webAddress(trimmed);
	if (isLocalAuthority(trimmed)) return webAddress(`http://${trimmed}`);
	if (/^[a-z][\w+.-]*:(?!\d)/i.test(trimmed)) return undefined;
	const authority = trimmed.split(/[/?#]/, 1)[0].toLowerCase();
	const host = authority.replace(/:\d+$/, '');
	const labels = host.split('.');
	if (labels.length < 2 || labels.some((part) => !part)) return undefined;
	const tld = labels[labels.length - 1];
	const hasExplicitPort = /:\d+$/.test(authority);
	if (!hasExplicitPort && !KNOWN_WEB_TLDS.has(tld)) return undefined;
	return webAddress(`https://${trimmed}`);
}

type OmniboxItem =
	| { kind: 'url'; key: string; url: string }
	| { kind: 'file'; key: string; file: FileItem };

/** The dock's launcher: unified command-palette surface for files, URLs, and workspace tools. */
export const WorkspaceTools = memo(function WorkspaceTools({
	root,
	hasChanges,
	changesCount = 0,
	changesDescription,
	onReview,
	onFiles,
	onBrowser,
	onOpenWorkspace,
	officeMode = false,
}: {
	root: string;
	hasChanges: boolean;
	changesCount?: number;
	/** Do not call an unreadable or not-yet-read workspace clean. */
	changesDescription?: string;
	onReview: () => void;
	onFiles: () => void;
	onBrowser: () => void;
	onOpenWorkspace?: () => void;
	officeMode?: boolean;
}) {
	const navigation = useWorkspaceNavigation();
	const openTerminal = useLayoutStore((state) => state.setTerminalOpen);
	const terminalShortcut = bindingLabel(
		useShortcutStore((state) => state.bindings.terminal)
	);
	const filesShortcut = bindingLabel(
		useShortcutStore((state) => state.bindings['workspace-file'])
	);

	const [query, setQuery] = useState('');
	const [focused, setFocused] = useState(false);
	const [files, setFiles] = useState<FileItem[]>([]);
	const [searched, setSearched] = useState('');
	const [activeIndex, setActiveIndex] = useState(0);
	const omniboxRef = useRef<HTMLDivElement>(null);
	const inputRef = useRef<HTMLInputElement>(null);

	// macOS WKWebView IME guard so Enter/Escape confirming composition never submits.
	const composingRef = useRef(false);
	const commitKeyDuringCompositionRef = useRef(false);
	const justEndedRef = useRef(false);
	const endTimerRef = useRef<number | undefined>(undefined);
	useEffect(
		() => () => {
			if (endTimerRef.current !== undefined)
				window.clearTimeout(endTimerRef.current);
		},
		[]
	);

	const trimmed = query.trim();
	const urlCandidate = useMemo(() => resolveOmniboxUrl(trimmed), [trimmed]);
	const explicitUrl =
		/^https?:\/\//i.test(trimmed) || isLocalAuthority(trimmed);

	useEffect(() => {
		if (!root || !trimmed || explicitUrl) {
			setFiles([]);
			setSearched('');
			return;
		}
		let alive = true;
		const timer = window.setTimeout(() => {
			void listFiles(trimmed)
				.then((items) => {
					if (!alive) return;
					setFiles(Array.isArray(items) ? items.slice(0, MAX_RESULTS) : []);
					setSearched(trimmed);
				})
				.catch(() => {
					if (!alive) return;
					setFiles([]);
					setSearched(trimmed);
				});
		}, 100);
		return () => {
			alive = false;
			window.clearTimeout(timer);
		};
	}, [root, trimmed, explicitUrl]);

	const results = useMemo<OmniboxItem[]>(() => {
		if (!trimmed) return [];
		const fileItems: OmniboxItem[] = files.map((file) => ({
			kind: 'file',
			key: `file:${file.path}`,
			file,
		}));
		const urlItem: OmniboxItem[] = urlCandidate
			? [{ kind: 'url', key: `url:${urlCandidate}`, url: urlCandidate }]
			: [];
		return explicitUrl
			? [...urlItem, ...fileItems]
			: [...fileItems, ...urlItem];
	}, [trimmed, files, urlCandidate, explicitUrl]);

	useEffect(() => {
		setActiveIndex(0);
	}, [trimmed, results.length]);

	useEffect(() => {
		if (!focused) return;
		const onPointerDown = (event: PointerEvent) => {
			if (!omniboxRef.current?.contains(event.target as Node)) {
				setFocused(false);
			}
		};
		document.addEventListener('pointerdown', onPointerDown);
		return () => document.removeEventListener('pointerdown', onPointerDown);
	}, [focused]);

	function selectResult(item: OmniboxItem) {
		setQuery('');
		setFocused(false);
		if (item.kind === 'url') {
			if (navigation) navigation.openWeb(item.url);
			else onBrowser();
			return;
		}
		if (navigation) navigation.openFile({ path: item.file.path });
		else onFiles();
	}

	function handleOmniboxKeyDown(e: ReactKeyboardEvent<HTMLInputElement>) {
		const native = e.nativeEvent;
		if (
			composingRef.current ||
			native.isComposing ||
			native.keyCode === 229 ||
			e.key === 'Process'
		) {
			if (e.key === 'Enter' || e.key === 'Escape') {
				commitKeyDuringCompositionRef.current = true;
			}
			justEndedRef.current = false;
			return;
		}
		if (justEndedRef.current) {
			justEndedRef.current = false;
			if (endTimerRef.current !== undefined) {
				window.clearTimeout(endTimerRef.current);
				endTimerRef.current = undefined;
			}
			return;
		}

		if (e.key === 'ArrowDown' && results.length > 0) {
			e.preventDefault();
			setActiveIndex((i) => (i + 1) % results.length);
		} else if (e.key === 'ArrowUp' && results.length > 0) {
			e.preventDefault();
			setActiveIndex((i) => (i - 1 + results.length) % results.length);
		} else if (e.key === 'Enter') {
			const picked = results[activeIndex] ?? results[0];
			if (picked) {
				e.preventDefault();
				selectResult(picked);
			}
		} else if (e.key === 'Escape') {
			if (query) {
				e.preventDefault();
				setQuery('');
			} else {
				setFocused(false);
				inputRef.current?.blur();
			}
		}
	}

	const noFileMatch =
		Boolean(root) &&
		!explicitUrl &&
		!urlCandidate &&
		trimmed.length > 0 &&
		searched === trimmed &&
		results.length === 0;
	const showDropdown =
		focused && trimmed.length > 0 && (results.length > 0 || noFileMatch);
	const changesStatus = !officeMode ? changesDescription : undefined;
	const workspaceName = root
		? root.split(/[\\/]/).filter(Boolean).pop() || root
		: '工作区';

	const actionCls = cn(
		DOCK_ROW,
		`h-9 rounded-lg px-2.5 text-[12.5px] disabled:cursor-default
		disabled:opacity-45 disabled:hover:bg-transparent`,
		FOCUS_RING
	);
	const kbdCls =
		'border-hairline bg-[var(--husk-subtle-surface)] text-text-muted inline-flex h-[18px] shrink-0 items-center rounded border px-1.5 text-[10px] leading-none [font-family:inherit]';

	return (
		<div
			className="flex min-h-full w-full flex-col px-5 pt-[min(14vh,96px)] pb-10"
		>
			<div className="mx-auto flex w-full max-w-[380px] flex-col gap-3">
				<h2 className="sr-only">工作区工具</h2>

				{/* Quiet workspace label */}
				<div className="flex flex-col gap-0.5 px-1">
					<span
						className="text-text-primary truncate text-[15px] font-semibold
							tracking-tight"
					>
						{workspaceName}
					</span>
					<span
						className="text-text-muted truncate font-mono text-[11px]"
						title={root || undefined}
					>
						{root || '未选择工作区'}
					</span>
				</div>

				{/* Single unified command-palette launcher surface */}
				<div
					ref={omniboxRef}
					className="bg-card border-hairline overflow-hidden rounded-2xl border
						shadow-xs"
				>
					<div
						className="border-hairline flex h-10 w-full items-center gap-2
							border-b px-4"
					>
						<span className={cn(DOCK_GLYPH_LANE, 'text-text-muted')}>
							<Search size={14} aria-hidden="true" />
						</span>
						<input
							ref={inputRef}
							type="text"
							aria-label="搜索文件或输入 URL"
							placeholder={root ? '搜索文件或输入 URL' : '输入 URL'}
							autoCorrect="off"
							autoCapitalize="none"
							spellCheck={false}
							value={query}
							onFocus={() => setFocused(true)}
							onChange={(e) => setQuery(e.target.value)}
							onCompositionStart={() => {
								composingRef.current = true;
								commitKeyDuringCompositionRef.current = false;
								justEndedRef.current = false;
								if (endTimerRef.current !== undefined) {
									window.clearTimeout(endTimerRef.current);
									endTimerRef.current = undefined;
								}
							}}
							onCompositionUpdate={() => {
								composingRef.current = true;
								commitKeyDuringCompositionRef.current = false;
							}}
							onCompositionEnd={(e) => {
								composingRef.current = false;
								setQuery(e.currentTarget.value);
								if (!commitKeyDuringCompositionRef.current) {
									justEndedRef.current = true;
									if (endTimerRef.current !== undefined)
										window.clearTimeout(endTimerRef.current);
									endTimerRef.current = window.setTimeout(() => {
										justEndedRef.current = false;
										endTimerRef.current = undefined;
									}, 50);
								}
								commitKeyDuringCompositionRef.current = false;
							}}
							onKeyDown={handleOmniboxKeyDown}
							className="text-text-primary placeholder:text-text-muted min-w-0
								flex-1 bg-transparent text-[13px] outline-none"
						/>
						{query && (
							<button
								type="button"
								aria-label="清空搜索"
								onClick={() => {
									setQuery('');
									inputRef.current?.focus();
								}}
								className="text-text-muted hover:text-text-primary flex size-5
									shrink-0 cursor-pointer items-center justify-center rounded-md
									transition-colors"
							>
								<X size={13} aria-hidden="true" />
							</button>
						)}
					</div>

					{showDropdown ? (
						<div
							role="listbox"
							aria-label="快速打开建议"
							className="max-h-64 overflow-y-auto overscroll-contain p-1.5"
						>
							{noFileMatch ? (
								<p className="text-text-muted px-2.5 py-2.5 text-[12px]">
									未找到匹配文件
								</p>
							) : (
								results.map((item, idx) => {
									const selected = idx === activeIndex;
									const split =
										item.kind === 'file' ? splitPath(item.file.path) : null;
									return (
										<button
											key={item.key}
											type="button"
											role="option"
											aria-selected={selected}
											onMouseEnter={() => setActiveIndex(idx)}
											onMouseDown={(e) => {
												e.preventDefault();
												selectResult(item);
											}}
											className={cn(
												`flex h-8 w-full cursor-pointer items-center gap-2
													rounded-lg px-2.5 text-left text-[12.5px]
													transition-colors`,
												selected
													? SURFACE_OVERLAY_SELECTED
													: SURFACE_OVERLAY_HOVER
											)}
										>
											{item.kind === 'url' ? (
												<>
													<span className={DOCK_GLYPH_LANE}>
														<Globe
															size={14}
															className="text-text-secondary shrink-0"
															aria-hidden="true"
														/>
													</span>
													<span
														className="text-text-primary min-w-0 flex-1 truncate
															font-medium"
													>
														{item.url}
													</span>
													<span
														className="text-text-muted flex shrink-0
															items-center gap-0.5 text-[11px]"
													>
														打开网页
														<ArrowUpRight size={12} aria-hidden="true" />
													</span>
												</>
											) : (
												<>
													<span className={DOCK_GLYPH_LANE}>
														<WorkspaceFileIcon
															name={item.file.name}
															className="shrink-0"
														/>
													</span>
													<span
														className="text-text-primary shrink-0 font-medium"
													>
														{split?.base ?? item.file.name}
													</span>
													{split?.dir && (
														<span
															className="text-text-muted min-w-0 flex-1 truncate
																text-[11px]"
														>
															{split.dir.replace(/\/$/, '')}
														</span>
													)}
												</>
											)}
										</button>
									);
								})
							)}
						</div>
					) : (
						<div className="flex flex-col gap-0.5 p-1.5">
							<button
								type="button"
								className={actionCls}
								aria-label="预览工作区文件"
								title={root ? '浏览工作区文件' : '先选择一个工作区'}
								disabled={!root && !onOpenWorkspace}
								onClick={() => {
									if (!root) {
										onOpenWorkspace?.();
										return;
									}
									onFiles();
								}}
							>
								<span className={cn(DOCK_GLYPH_LANE, 'text-text-secondary')}>
									<FolderOpen size={15} aria-hidden="true" />
								</span>
								<span className="min-w-0 flex-1 truncate font-medium">
									文件
								</span>
								{filesShortcut && <kbd className={kbdCls}>{filesShortcut}</kbd>}
							</button>

							<button
								type="button"
								className={actionCls}
								aria-label="打开浏览器"
								title="在侧栏打开并浏览网页"
								onClick={onBrowser}
							>
								<span className={cn(DOCK_GLYPH_LANE, 'text-text-secondary')}>
									<Globe size={15} aria-hidden="true" />
								</span>
								<span className="min-w-0 flex-1 truncate font-medium">
									浏览器
								</span>
							</button>

							{!officeMode && (
								<button
									type="button"
									className={actionCls}
									aria-label="查看工作区改动"
									title={changesStatus ?? '查看工作区改动'}
									onClick={onReview}
									disabled={!hasChanges}
								>
									<span className={cn(DOCK_GLYPH_LANE, 'text-text-secondary')}>
										<FileDiff size={15} aria-hidden="true" />
									</span>
									<span className="min-w-0 flex-1 truncate font-medium">
										改动
									</span>
									{hasChanges && changesCount > 0 ? (
										<span
											className="border-hairline text-text-secondary inline-flex
												h-[18px] shrink-0 items-center rounded border
												bg-[var(--husk-subtle-surface)] px-1.5 font-mono
												text-[10px] leading-none tabular-nums"
										>
											{changesCount}
										</span>
									) : changesStatus ? (
										<span
											className="text-text-muted max-w-[160px] shrink-0 truncate
												text-[11px]"
										>
											{changesStatus}
										</span>
									) : null}
								</button>
							)}

							<button
								type="button"
								className={actionCls}
								aria-label="打开终端"
								title="打开本机终端"
								onClick={() => openTerminal(true)}
							>
								<span className={cn(DOCK_GLYPH_LANE, 'text-text-secondary')}>
									<SquareTerminal
										size={15}
										data-icon="square-terminal"
										aria-hidden="true"
									/>
								</span>
								<span className="min-w-0 flex-1 truncate font-medium">
									终端
								</span>
								{terminalShortcut && (
									<kbd className={kbdCls}>{terminalShortcut}</kbd>
								)}
							</button>
						</div>
					)}
				</div>
			</div>
		</div>
	);
});
