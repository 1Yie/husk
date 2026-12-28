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
	SURFACE_INPUT,
	SURFACE_OVERLAY,
	SURFACE_OVERLAY_HOVER,
	SURFACE_OVERLAY_SELECTED,
} from '@/lib/theme';
import { cn } from '@/lib/utils';
import { useWorkspaceNavigation, webAddress } from '@/lib/workspace-navigation';
import { splitPath } from './panel-ui';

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

/** The dock's launcher: omnibox for files & URLs plus a quiet 4-tile grid
 *  matching Husk's monochrome surface hierarchy. */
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

	const tile = cn(
		`group flex min-h-[82px] cursor-pointer flex-col justify-between rounded-2xl
		border border-transparent bg-[var(--husk-n100)] p-3.5 text-left
		transition-[background-color,border-color,box-shadow,color] duration-150
		select-none enabled:hover:border-hairline enabled:hover:bg-card
		enabled:hover:shadow-xs dark:border-[var(--husk-subtle-border)]
		dark:bg-[var(--husk-card)] dark:enabled:hover:bg-[var(--husk-hover)]
		disabled:cursor-default disabled:opacity-45 motion-reduce:transition-none`,
		FOCUS_RING
	);
	const iconCls =
		'text-text-secondary transition-colors group-enabled:group-hover:text-text-primary';
	const tileLabel =
		'text-text-primary truncate text-[13px] leading-snug font-medium';
	const kbdCls =
		'border-hairline bg-[var(--husk-n50)] text-text-muted rounded-sm border px-1.5 py-0.5 text-[10px] leading-none [font-family:inherit]';

	return (
		<div
			className="@container flex min-h-full w-full flex-col justify-center px-4
				pt-6 pb-12"
		>
			<div className="mx-auto flex w-full max-w-[560px] flex-col gap-6">
				<h2 className="sr-only">工作区工具</h2>

				{/* Omnibox — Codex-inspired rounded search/URL bar in Husk's input surface */}
				<div ref={omniboxRef} className="relative w-full">
					<div
						className={cn(
							SURFACE_INPUT,
							`flex h-11 w-full items-center gap-2.5 rounded-full border px-4
							shadow-xs transition-[border-color,box-shadow]
							focus-within:border-neutral-400 focus-within:ring-[3px]
							focus-within:ring-[color-mix(in_srgb,var(--husk-n950)_10%,transparent)]`
						)}
					>
						<Search
							size={15}
							className="text-text-muted shrink-0"
							aria-hidden="true"
						/>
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
									shrink-0 cursor-pointer items-center justify-center
									rounded-full transition-colors"
							>
								<X size={13} aria-hidden="true" />
							</button>
						)}
					</div>

					{showDropdown && (
						<div
							role="listbox"
							aria-label="快速打开建议"
							className={cn(
								SURFACE_OVERLAY,
								`shadow-popup absolute inset-x-0 top-full z-20 mt-1.5 max-h-64
								overflow-y-auto overscroll-contain p-1`
							)}
						>
							{noFileMatch ? (
								<p className="text-text-muted px-2.5 py-2 text-[12px]">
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
												`flex w-full cursor-pointer items-center gap-2
													rounded-lg px-2.5 py-1.5 text-left text-[12.5px]
													transition-colors`,
												selected
													? SURFACE_OVERLAY_SELECTED
													: SURFACE_OVERLAY_HOVER
											)}
										>
											{item.kind === 'url' ? (
												<>
													<Globe
														size={14}
														className="text-text-secondary shrink-0"
														aria-hidden="true"
													/>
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
													<WorkspaceFileIcon
														name={item.file.name}
														className="shrink-0"
													/>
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
					)}
				</div>

				{/* Action section */}
				<div className="flex flex-col gap-2.5">
					<div className="flex items-center justify-between gap-3 px-0.5">
						<span className="text-text-secondary text-[12px] font-medium">
							打开
						</span>
						<span
							className="text-text-muted min-w-0 truncate text-[11px]"
							title={root}
						>
							{root || '选择项目，或直接打开本机终端'}
						</span>
					</div>

					<div
						className={cn(
							'grid grid-cols-2 gap-2.5',
							officeMode ? '@[320px]:grid-cols-3' : '@[400px]:grid-cols-4'
						)}
					>
						<button
							type="button"
							className={tile}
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
							<span className="flex w-full items-center justify-between gap-1">
								<FolderOpen size={16} className={iconCls} aria-hidden="true" />
								{filesShortcut && <kbd className={kbdCls}>{filesShortcut}</kbd>}
							</span>
							<span className={tileLabel}>文件</span>
						</button>

						<button
							type="button"
							className={tile}
							aria-label="打开浏览器"
							title="在侧栏打开并浏览网页"
							onClick={onBrowser}
						>
							<span className="flex w-full items-center justify-between gap-1">
								<Globe size={16} className={iconCls} aria-hidden="true" />
							</span>
							<span className={tileLabel}>浏览器</span>
						</button>

						{!officeMode && (
							<button
								type="button"
								className={tile}
								aria-label="查看工作区改动"
								title={changesStatus ?? '查看工作区改动'}
								onClick={onReview}
								disabled={!hasChanges}
							>
								<span className="flex w-full items-center justify-between gap-1">
									<FileDiff size={16} className={iconCls} aria-hidden="true" />
									{hasChanges && changesCount > 0 && (
										<span
											className="text-text-secondary rounded-full
												bg-[color-mix(in_srgb,var(--husk-n300)_45%,transparent)]
												px-1.5 py-0.5 font-mono text-[10px] leading-none
												tabular-nums"
										>
											{changesCount}
										</span>
									)}
								</span>
								<span className={tileLabel}>改动</span>
							</button>
						)}

						<button
							type="button"
							className={tile}
							aria-label="打开终端"
							title="打开本机终端"
							onClick={() => openTerminal(true)}
						>
							<span className="flex w-full items-center justify-between gap-1">
								<SquareTerminal
									size={16}
									data-icon="square-terminal"
									className={iconCls}
									aria-hidden="true"
								/>
								{terminalShortcut && (
									<kbd className={kbdCls}>{terminalShortcut}</kbd>
								)}
							</span>
							<span className={tileLabel}>终端</span>
						</button>
					</div>

					{changesStatus && (
						<p className="text-text-muted px-0.5 text-[11px] leading-4">
							{changesStatus}
						</p>
					)}
				</div>
			</div>
		</div>
	);
});
