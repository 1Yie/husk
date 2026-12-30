import { useSshProjects } from '@/features/terminal/stores/ssh-projects';
import { Skeleton } from '@/components/ui/skeleton';
import { ShortcutHint, TerminalToggle } from '@/components/layout-controls';
import { bindingLabel, type ShortcutAction } from '@/lib/shortcuts';
import { useShortcutStore } from '@/lib/shortcuts-store';
import iconUrl from '@/assets/husk-icon.png';
import {
	Plus,
	Code,
	CalendarClock,
	ChevronRight,
	ChevronDown,
	Download,
	FileText,
	Folder,
	FolderOpen,
	FolderPlus,
	Folders,
	MessageSquarePlus,
	Search,
	Plug,
	Settings,
	SquareArrowOutUpRight as ExternalLink,
	Bell,
	MoreHorizontal,
	GitFork,
	Bin,
	Bookmark,
	X,
	Pen,
	Copy,
	Archive,
	Globe,
	Terminal,
} from '@keyline-icons/react';
import {
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type ReactNode,
} from 'react';
import { runCommand, useRegisterCommand } from '@/lib/command-registry';
import { previewOfficeFile } from '@/lib/workspace-navigation';
import { toast } from '@/lib/toast';
import type {
	ProjectOverview,
	ProjectSessionRow,
	SessionRow,
	SidebarEntry,
} from '@/types';
import type { SidebarPaging } from '@/features/chat/hooks/use-agent-session';
import { useDelayedFlag } from '@/hooks/use-delayed-flag';
import {
	loadOnDownwardWheel,
	loadOnPageKey,
	loadReachedPage,
	SidebarPageTail,
} from './pagination';
import { Orb } from '@/features/chat/components/agent-orb/index';
import { ExtIcon } from '@/features/chat/components/artifacts-panel';
import {
	openPath,
	recentArtifacts,
	revealPath,
	saveArtifact,
	type RecentArtifact,
} from '@/lib/agent-ipc/index';
import {
	useActiveViewSelector,
	useHasRunningChildren,
} from '@/stores/agent-store';
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuSeparator,
	DropdownMenuSub,
	DropdownMenuSubContent,
	DropdownMenuSubTrigger,
	DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuSeparator,
	ContextMenuSub,
	ContextMenuSubContent,
	ContextMenuSubTrigger,
	ContextMenuTrigger,
} from '@/components/ui/context-menu';
import {
	Tooltip,
	TooltipContent,
	TooltipProvider,
	TooltipTrigger,
	TooltipSimple,
} from '@/components/ui/tooltip';
import {
	Popover,
	PopoverContent,
	PopoverTrigger,
} from '@/components/ui/popover';
import { Collapsible, CollapsibleContent } from '@/components/ui/collapsible';
import { framedShell, isMac } from '@/lib/platform';
import {
	LinkedRootsDialog,
	type PrimaryDraft,
	type LinkTarget,
} from '@/components/linked-roots';
import { SidebarScroll } from '@/components/sidebar-scroll';
import { cn } from '@/lib/utils';
import { FOCUS_RING, INK_OVERLAY_DESTRUCTIVE } from '@/lib/theme';
import { useUnreadCount } from '@/lib/notifications';
import { NotificationPanel } from './notification-panel';

/** Cross-project recent list cap — everything beyond it stays reachable by
 *  opening the owning project in 项目. */
const RECENT_LIMIT = 6;

/** Binary office documents that cannot render inside the read-only text/image
 *  dock preview — default clicks open them directly in the system app. */
function isSystemOpenDoc(path: string): boolean {
	return /\.(?:docx?|xlsx?|pptx?|pdf)$/i.test(path);
}

/** 产物 categories — the file tree's fixed buckets. `rep` is the ext used
 * for the group's icon; `asset` also matches anything under an
 * `assets/` directory (the mode prompt puts media there regardless of
 * ext). */
const ART_GROUPS: { key: string; label: string; rep: string }[] = [
	{ key: 'pdf', label: 'PDF', rep: 'pdf' },
	{ key: 'doc', label: 'DOC', rep: 'docx' },
	{ key: 'ppt', label: 'PPT', rep: 'pptx' },
	{ key: 'xls', label: 'XLS', rep: 'xlsx' },
	{ key: 'asset', label: '素材', rep: 'png' },
	{ key: 'other', label: '其他', rep: '' },
];
/** Extract lowercase extension from a filename; extensionless names (`pdf`,
 *  `Makefile`) and dotfiles (`.env`) return `''`. */
function fileExt(name: string): string {
	const dot = name.lastIndexOf('.');
	return dot > 0 && dot < name.length - 1
		? name.slice(dot + 1).toLowerCase()
		: '';
}

function artCategory(f: RecentArtifact): string {
	if (/(^|\/)assets\//.test(f.path)) return 'asset';
	switch (fileExt(f.name)) {
		case 'pdf':
			return 'pdf';
		case 'docx':
		case 'doc':
		case 'md':
		case 'txt':
		case 'rtf':
			return 'doc';
		case 'pptx':
		case 'ppt':
			return 'ppt';
		case 'xlsx':
		case 'xls':
		case 'csv':
			return 'xls';
		case 'png':
		case 'jpg':
		case 'jpeg':
		case 'gif':
		case 'webp':
		case 'svg':
		case 'bmp':
		case 'mp4':
		case 'mov':
		case 'webm':
		case 'mp3':
		case 'wav':
		case 'flac':
		case 'ttf':
		case 'otf':
		case 'woff':
		case 'woff2':
			return 'asset';
		default:
			return 'other';
	}
}

interface Props {
	/** Metadata totals are independent of each project's loaded rows. */
	projects: (ProjectOverview & { total?: number; archived_total?: number })[];
	recents?: SidebarEntry[];
	paging?: SidebarPaging;
	error?: string;
	onRetry?: () => void;
	/** The first project list has landed. Until it has, an empty `projects`
	 * means "still loading", not "no sessions" — the lists draw placeholder
	 * rows instead of the empty-state text. */
	projectsLoaded?: boolean;
	activeId?: number;
	version?: string;
	hasWorkspace?: boolean;
	onNew: () => void;
	/** Open a conversation anywhere in the tree — `root` lets the shell switch
	 * workspaces when the row belongs to another project. */
	onOpenSession: (root: string, id: number) => void;
	onPickWorkspace?: () => void;
	onPrimary?: (draft: PrimaryDraft) => void;
	onSwitchWorkspace?: (path: string) => void;
	/** The 编程 ↔ 工作 mode switch. Separate from `onSwitchWorkspace` because
	 * only a mode switch gets the full-window veil; a plain project switch
	 * stays in the sidebar and the chat pane. Null returns to the welcome page. */
	onSwitchMode?: (path: string | null) => void;
	onRemoveWorkspace?: (project: ProjectOverview) => void;
	onOpenAutomations?: () => void;
	onOpenPlugins?: () => void;
	onOpenSettings?: () => void;
	onToggleTerminal?: () => void;
	terminalOpen?: boolean;
	/** Per-row session actions — see `SessionActions`. */
	actions?: SessionActions;
}

/** Which pin a list orders by — see `SessionItem.pinMark`. */
type PinMark = 'workspace' | 'global' | 'single';

/** What a session row's menu can do. Every handler gets the row's workspace
 *  `root`: meta edits (rename, pins, archive, export) work on any listed
 *  project, while fork/delete need the session's live actor and so are only
 *  offered on the active workspace's rows. */
export interface SessionActions {
	rename?: (root: string, row: SessionRow) => void;
	pin?: (root: string, id: number, pinned: boolean) => void;
	pinGlobal?: (root: string, id: number, pinned: boolean) => void;
	archive?: (root: string, row: SessionRow, archived: boolean) => void;
	exportRecord?: (root: string, id: number) => void;
	fork?: (root: string, row: SessionRow) => void;
	delete?: (root: string, row: SessionRow) => void;
}

/** Height-capped collapsible strip for office sessions. Animates from the
 *  actual rendered (capped) height so a long scrolled list never snaps past
 *  `maxFraction` or jumps when closing starts. */
function CappedCollapsible({
	open,
	maxFraction,
	children,
}: {
	open: boolean;
	maxFraction: number;
	children: ReactNode;
}) {
	const ref = useRef<HTMLDivElement>(null);
	const mounted = useRef(false);
	const openRef = useRef(open);
	openRef.current = open;

	useLayoutEffect(() => {
		const el = ref.current;
		if (!el) return;
		if (!mounted.current) {
			mounted.current = true;
			if (!open) el.style.height = '0px';
			return;
		}
		const reduced =
			typeof window.matchMedia === 'function' &&
			window.matchMedia('(prefers-reduced-motion: reduce)').matches;
		if (reduced) {
			el.style.height = open ? '' : '0px';
			return;
		}
		const current = el.getBoundingClientRect().height;
		el.style.height = `${current}px`;
		void el.offsetHeight;
		if (open) {
			// Measure the inner list directly: the flex-clipped scroller reports
			// `el.scrollHeight === 0` whenever the container is collapsed to 0px.
			const scroller = el.firstElementChild as HTMLElement | null;
			const content = scroller?.firstElementChild as HTMLElement | null;
			const contentHeight = Math.ceil(
				content?.getBoundingClientRect().height || scroller?.scrollHeight || 0
			);
			const parentHeight = el.parentElement?.clientHeight ?? 0;
			const cap =
				parentHeight > 0
					? Math.floor(parentHeight * maxFraction)
					: contentHeight;
			const target = Math.min(contentHeight, cap);
			if (target <= 0 || target === Math.round(current)) {
				el.style.height = '';
			} else {
				el.style.height = `${target}px`;
			}
		} else {
			el.style.height = '0px';
		}
	}, [open, maxFraction]);

	return (
		<div
			ref={ref}
			aria-hidden={!open}
			inert={!open}
			data-state={open ? 'open' : 'closed'}
			onTransitionEnd={(e) => {
				if (e.target === e.currentTarget && e.propertyName === 'height') {
					if (openRef.current) e.currentTarget.style.height = '';
				}
			}}
			className={cn(
				`flex max-h-[45%] min-h-0 flex-none flex-col overflow-hidden
				transition-[height,opacity] duration-200
				[transition-timing-function:cubic-bezier(0.16,1,0.3,1)]
				motion-reduce:transition-none`,
				open ? 'opacity-100' : 'opacity-0'
			)}
		>
			{children}
		</div>
	);
}

/** Collapsible sidebar section header with a right-aligned rotating chevron. */
function SectionToggle({
	label,
	open,
	onToggle,
}: {
	label: string;
	open: boolean;
	onToggle: () => void;
}) {
	return (
		<button
			type="button"
			data-nodrag
			data-tauri-drag-region="false"
			aria-expanded={open}
			onClick={onToggle}
			className={cn(
				`group flex cursor-pointer items-center gap-1 rounded-md px-1 py-0.5
				text-[13px] font-medium text-neutral-600 transition-colors
				hover:text-neutral-900`,
				FOCUS_RING
			)}
		>
			<span>{label}</span>
			<ChevronDown
				aria-hidden="true"
				className={cn(
					`h-3 w-3 shrink-0 text-neutral-400 transition-transform duration-200
					[transition-timing-function:cubic-bezier(0.16,1,0.3,1)]
					group-hover:text-neutral-600 motion-reduce:transition-none`,
					!open && '-rotate-90'
				)}
			/>
		</button>
	);
}

/** Top-of-sidebar primary navigation row with live shortcut hint. */
function SidebarNavButton({
	icon,
	label,
	action,
	disabled,
	onClick,
}: {
	icon: ReactNode;
	label: string;
	action: ShortcutAction;
	disabled?: boolean;
	onClick: () => void;
}) {
	const shortcut = bindingLabel(useShortcutStore((s) => s.bindings[action]));
	return (
		<TooltipSimple
			side="right"
			content={<ShortcutHint action={action}>{label}</ShortcutHint>}
		>
			<button
				type="button"
				data-nodrag
				data-tauri-drag-region="false"
				disabled={disabled}
				onClick={onClick}
				className={cn(
					`group flex h-8 min-h-8 w-full flex-none shrink-0 cursor-pointer
					items-center gap-2 rounded-md px-2 text-[13px] font-normal
					text-neutral-700 transition-colors select-none
					hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
					hover:text-neutral-900 disabled:cursor-default disabled:opacity-50`,
					FOCUS_RING
				)}
			>
				{icon}
				<span className="min-w-0 flex-1 truncate text-left">{label}</span>
				{shortcut ? (
					<kbd
						aria-hidden="true"
						className="text-text-secondary shrink-0 [font-family:inherit]
							text-[11px] opacity-0 transition-opacity group-hover:opacity-70
							group-focus-visible:opacity-70"
					>
						{shortcut}
					</kbd>
				) : null}
			</button>
		</TooltipSimple>
	);
}

/** Placeholder rows shaped like a session row — drawn while the project list
 * is still loading, so the sidebar doesn't say "no sessions" before it knows. */
function SidebarRowSkeleton({
	rows,
	small = false,
}: {
	rows: number;
	small?: boolean;
}) {
	return (
		<div className="flex animate-pulse flex-col gap-0.5" aria-hidden="true">
			{Array.from({ length: rows }, (_, i) => (
				<div
					key={i}
					className={cn('flex items-center pl-7', small ? 'h-7' : 'h-8')}
				>
					<Skeleton className={cn('h-3 rounded', small ? 'w-24' : 'w-32')} />
				</div>
			))}
		</div>
	);
}

export function SessionSidebar({
	projects,
	recents: summaryRecents,
	paging,
	error,
	onRetry,
	projectsLoaded = true,
	activeId,
	version: propVersion,
	hasWorkspace = true,
	onNew,
	onOpenSession,
	onPickWorkspace,
	onPrimary,
	onSwitchWorkspace,
	onSwitchMode,
	onRemoveWorkspace,
	onOpenAutomations,
	onOpenPlugins,
	onOpenSettings,
	onToggleTerminal,
	terminalOpen,
	actions = {},
}: Props) {
	const sshProjects = useSshProjects((s) => s.projects);
	const [linkTarget, setLinkTarget] = useState<LinkTarget | null>(null);
	const [notifyOpen, setNotifyOpen] = useState(false);
	const [recentsOpen, setRecentsOpen] = useState(true);
	const [projectsOpen, setProjectsOpen] = useState(true);
	const [artifactsOpen, setArtifactsOpen] = useState(true);

	const initialBusyShown = useDelayedFlag(!projectsLoaded);
	const unreadCount = useUnreadCount();
	// The office pseudo-workspace arrives in the same project list flagged
	// `office`. It's never a project row — it drives the header tab (工作 ↔
	// 编程 switch) and, while office mode is active, supplies the flat
	// session archive rendered where the project tree normally sits.
	const officeProject = projects.find((p) => p.office);
	const projectList = projects.filter((p) => !p.office);
	const officeMode = officeProject?.current === true;
	const switchToBuild = () => {
		if (officeMode) onSwitchMode?.(projectList[0]?.root ?? null);
	};
	useRegisterCommand('mode-build', switchToBuild);
	useRegisterCommand('mode-office', () => {
		if (officeProject) onSwitchMode?.(officeProject.root);
	});
	// Global recents: every *project's* conversations merged. Globally pinned
	// sessions are always listed, ahead of the RECENT_LIMIT newest others, so
	// the top of the sidebar answers "what was I just doing" while global pins
	// stay reachable. Workspace pins order only their own project's list.
	// Archived sessions are out; office sessions too — modes are separate: the
	// 会话 list is build-mode content, office sessions show on the 工作 tab.
	const recents = useMemo(() => {
		if (summaryRecents) return summaryRecents;
		const all = projectList.flatMap((p) =>
			p.sessions
				.filter((s) => !s.archived)
				.map((s) => ({
					root: p.root,
					project: p.name,
					current: p.current,
					row: s,
				}))
		);
		// Same-second stamps fall back to project, then id — a tie must not
		// reorder between polls.
		all.sort(
			(a, b) =>
				b.row.updated_at - a.row.updated_at ||
				a.root.localeCompare(b.root) ||
				b.row.id - a.row.id
		);
		const pinned = all.filter((e) => e.row.pinned_global);
		const rest = all.filter((e) => !e.row.pinned_global).slice(0, RECENT_LIMIT);
		return [...pinned, ...rest];
	}, [projectList, summaryRecents]);

	// Projects open/close independently — opening one reveals its full
	// conversation list without switching the active workspace. The current
	// workspace's project starts expanded by default.
	const currentRoot = projects.find((p) => p.current)?.root;
	const [expanded, setExpanded] = useState<Set<string>>(() =>
		currentRoot ? new Set([currentRoot]) : new Set()
	);
	// When the current workspace changes (first tree load lands async, or a
	// switch lands), its project opens by default. A manual collapse still
	// wins — this only fires when `currentRoot` itself changes.
	const lastCurrentRef = useRef(currentRoot);
	useEffect(() => {
		if (!currentRoot || currentRoot === lastCurrentRef.current) return;
		lastCurrentRef.current = currentRoot;
		setExpanded((prev) => {
			if (prev.has(currentRoot)) return prev;
			const next = new Set(prev);
			next.add(currentRoot);
			return next;
		});
	}, [currentRoot]);
	const toggleProject = (root: string) => {
		setExpanded((prev) => {
			const next = new Set(prev);
			if (next.has(root)) next.delete(root);
			else next.add(root);
			return next;
		});
	};

	const officeLinksTrigger = useRef<HTMLButtonElement>(null);

	// 产物 list — office mode's counterpart of the project tree: files the
	// sessions produced, grouped by day (今天/昨天/date) like projects group
	// conversations. Refetches whenever the active view updates an artifact,
	// finishes streaming a turn, bumps a session stamp, or on tab entry.
	const viewArtifactStamp = useActiveViewSelector((view) => {
		if (!officeMode) return '';
		const latest = view.artifacts.reduce(
			(max, a) => (a.updatedAt > max ? a.updatedAt : max),
			0
		);
		return `${view.artifacts.length}:${latest}:${view.streaming ? 1 : 0}`;
	});
	const sessionsStamp = officeMode
		? (officeProject?.sessions
				.map((s) => `${s.id}:${s.updated_at}`)
				.join('|') ?? '')
		: '';
	const [officeFiles, setOfficeFiles] = useState<RecentArtifact[] | null>(null);
	const [officeFilesError, setOfficeFilesError] = useState(false);
	const [officeFilesRetry, setOfficeFilesRetry] = useState(0);
	const officeFilesBusy = useDelayedFlag(
		officeMode && officeFiles === null && !officeFilesError
	);
	useEffect(() => {
		if (!officeMode) {
			setOfficeFiles(null);
			setOfficeFilesError(false);
			return;
		}
		let alive = true;
		setOfficeFilesError(false);
		void recentArtifacts()
			.then((r) => {
				if (!alive) return;
				setOfficeFiles(r);
				setOfficeFilesError(false);
			})
			.catch(() => {
				if (alive) setOfficeFilesError(true);
			});
		return () => {
			alive = false;
		};
	}, [officeMode, viewArtifactStamp, sessionsStamp, officeFilesRetry]);

	interface ArtGroup {
		key: string;
		label: string;
		/** Representative ext — drives the group's ExtIcon. */
		rep: string;
		files: RecentArtifact[];
	}
	interface ArtDayGroup {
		key: string;
		label: string;
		types: ArtGroup[];
	}
	const artifactGroups = useMemo<ArtDayGroup[]>(() => {
		// Top level: calendar days (今天/昨天/M月D日) — the time classification.
		const days: { key: string; label: string; files: RecentArtifact[] }[] = [];
		const startOfDay = (t: number) => {
			const d = new Date(t);
			d.setHours(0, 0, 0, 0);
			return d.getTime();
		};
		const today = startOfDay(Date.now());
		for (const f of officeFiles ?? []) {
			const day = startOfDay(f.mtime * 1000);
			const key = String(day);
			let g = days.find((x) => x.key === key);
			if (!g) {
				const diff = Math.round((today - day) / 86400000);
				const d = new Date(f.mtime * 1000);
				g = {
					key,
					label:
						diff <= 0
							? '今天'
							: diff === 1
								? '昨天'
								: d.getFullYear() === new Date().getFullYear()
									? `${d.getMonth() + 1}月${d.getDate()}日`
									: `${d.getFullYear()}年${d.getMonth() + 1}月${d.getDate()}日`,
					files: [],
				};
				days.push(g);
			}
			g.files.push(f);
		}
		// Second level: inside each day, split into the fixed type buckets
		// (PDF / DOC / PPT / 素材 / 其他) — files keep mtime-desc order.
		return days.map((g) => ({
			key: g.key,
			label: g.label,
			types: ART_GROUPS.map((t) => ({
				...t,
				files: g.files.filter((f) => artCategory(f) === t.key),
			})).filter((t) => t.files.length > 0),
		}));
	}, [officeFiles]);
	// Only the newest day starts expanded — mirrors the current project
	// opening by default while older days stay folded. Re-opens the newest day
	// when crossing midnight into a new day or re-entering office mode.
	const [openArt, setOpenArt] = useState<Set<string>>(() => new Set());
	const lastNewestDay = useRef<string | undefined>(undefined);
	useEffect(() => {
		if (!officeMode) {
			lastNewestDay.current = undefined;
			return;
		}
		const newest = artifactGroups[0]?.key;
		if (!newest || newest === lastNewestDay.current) return;
		lastNewestDay.current = newest;
		setOpenArt((prev) => {
			if (prev.has(newest)) return prev;
			const next = new Set(prev);
			next.add(newest);
			return next;
		});
	}, [officeMode, artifactGroups]);
	const toggleArtGroup = (key: string) =>
		setOpenArt((prev) => {
			const next = new Set(prev);
			if (next.has(key)) next.delete(key);
			else next.add(key);
			return next;
		});

	return (
		<TooltipProvider delayDuration={300}>
			<aside
				data-tauri-drag-region="deep"
				className={cn(
					`session-navigation-panel border-hairline bg-panel flex h-full w-full
					flex-none flex-col text-neutral-800 select-none`,
					!framedShell && 'border-r'
				)}
			>
				<div
					data-tauri-drag-region="deep"
					className={cn(
						`session-navigation-surface border-hairline bg-panel flex h-9
						flex-none cursor-default items-center gap-2 px-3 select-none`,
						!framedShell && 'border-b'
					)}
				>
					{isMac && <div className="w-[55px] shrink-0" />}

					{!isMac && (
						<>
							<img
								className="session-navigation-brand h-4 w-4 shrink-0"
								src={iconUrl}
								alt=""
								draggable={false}
							/>
							<span
								className="session-navigation-brand min-w-0 truncate text-[12px]
									font-semibold tracking-tight text-neutral-700"
							>
								Husk
							</span>
						</>
					)}

					{/* Mode toggle — the 编程 ↔ 工作 switch lives in the sidebar header,
              not the composer. Uses native pressed buttons instead of ARIA tabs
              without tabpanels (no dangling aria-controls). */}
					{onSwitchMode && (
						<div
							role="group"
							aria-label="工作模式"
							data-nodrag
							data-tauri-drag-region="false"
							className="relative ml-auto inline-flex h-auto items-center gap-0
								rounded-md
								bg-[color-mix(in_srgb,var(--husk-black)_5%,transparent)] p-0.5
								dark:bg-[var(--husk-border)]"
						>
							{/* Sliding active pill — buttons are fixed-width so the translate
                  is a constant. Theme overrides rounded-md to 10px, so 8px keeps
                  nested radii concentric inside p-0.5. */}
							<span
								aria-hidden
								className={cn(
									`absolute inset-y-0.5 left-0.5 w-12 transform-gpu
									rounded-[8px] bg-white shadow-[0_1px_2px_rgba(0,0,0,0.08)]
									transition-transform duration-200 ease-out
									will-change-transform dark:bg-[var(--husk-hover)]
									dark:shadow-[0_1px_2px_rgba(0,0,0,0.6)]`,
									officeMode && 'translate-x-12'
								)}
							/>
							<TooltipSimple
								content={
									<ShortcutHint action="mode-build">
										读写代码、运行命令
									</ShortcutHint>
								}
								side="bottom"
							>
								<span className="inline-flex" data-nodrag>
									<button
										type="button"
										data-nodrag
										aria-label="切换到编程模式"
										aria-pressed={!officeMode}
										onClick={switchToBuild}
										className={cn(
											`relative inline-flex h-[22px] w-12 cursor-pointer
											items-center justify-center gap-1 rounded px-0 py-0
											text-[11px] font-normal transition-none
											focus-visible:outline-2
											focus-visible:outline-offset-[-2px]`,
											!officeMode
												? 'text-neutral-800'
												: 'text-text-secondary hover:text-neutral-700'
										)}
									>
										<Code className="h-3 w-3" />
										编程
									</button>
								</span>
							</TooltipSimple>
							<TooltipSimple
								content={
									<ShortcutHint action="mode-office">
										{officeProject ? '创建与编辑办公文档' : '尚无工作目录'}
									</ShortcutHint>
								}
								side="bottom"
							>
								<span className="inline-flex" data-nodrag>
									<button
										type="button"
										data-nodrag
										aria-label="切换到工作模式"
										aria-pressed={officeMode}
										disabled={!officeProject}
										onClick={() => {
											if (officeMode || !officeProject) return;
											onSwitchMode(officeProject.root);
										}}
										className={cn(
											`relative inline-flex h-[22px] w-12 cursor-pointer
											items-center justify-center gap-1 rounded px-0 py-0
											text-[11px] font-normal transition-none
											focus-visible:outline-2
											focus-visible:outline-offset-[-2px]
											disabled:cursor-default disabled:opacity-100`,
											officeMode
												? 'text-neutral-800'
												: 'text-text-secondary hover:text-neutral-700'
										)}
									>
										<FileText className="h-3 w-3" />
										工作
									</button>
								</span>
							</TooltipSimple>
						</div>
					)}
				</div>

				<div className="flex min-h-0 flex-1 flex-col">
					{/* Primary navigation — 新对话 is available in both build and office
              modes; 自动任务 and 插件 stay build-mode only above the merged
              recents 会话 block. */}
					<nav
						aria-label="主导航"
						className="flex flex-none flex-col gap-0.5 px-2 pt-2.5 pb-1"
					>
						<SidebarNavButton
							icon={
								<MessageSquarePlus
									className="h-4 w-4 shrink-0 text-neutral-500
										group-hover:text-neutral-700"
								/>
							}
							label="新对话"
							action="new-session"
							disabled={!hasWorkspace && !onPickWorkspace}
							onClick={() => {
								if (hasWorkspace) onNew();
								else onPickWorkspace?.();
							}}
						/>
						<SidebarNavButton
							icon={<Search className="size-4 shrink-0 text-neutral-500 group-hover:text-neutral-700" />}
							label="搜索"
							action="global-search"
							onClick={() => runCommand('global-search')}
						/>
						{!officeMode && onOpenAutomations && (
							<SidebarNavButton
								icon={
									<CalendarClock
										className="h-4 w-4 shrink-0 text-neutral-500
											group-hover:text-neutral-700"
									/>
								}
								label="自动任务"
								action="automations"
								onClick={onOpenAutomations}
							/>
						)}
						{!officeMode && onOpenPlugins && (
							<SidebarNavButton
								icon={
									<Plug
										className="h-4 w-4 shrink-0 text-neutral-500
											group-hover:text-neutral-700"
									/>
								}
								label="插件"
								action="plugins"
								onClick={onOpenPlugins}
							/>
						)}
					</nav>
					{!officeMode && (
						<>
							<div className="flex flex-none items-center px-3 pt-2 pb-1">
								<SectionToggle
									label="会话"
									open={recentsOpen}
									onToggle={() => setRecentsOpen((v) => !v)}
								/>
							</div>
							<Collapsible
								open={recentsOpen}
								className="flex flex-none flex-col"
							>
								<CollapsibleContent>
									<div className="flex flex-none flex-col gap-0.5 px-2 pb-1">
										{recents.length === 0 && !projectsLoaded ? (
											initialBusyShown ? (
												<SidebarRowSkeleton rows={3} />
											) : null
										) : recents.length === 0 ? (
											<div
												className="text-text-secondary flex h-8 flex-none
													shrink-0 items-center pl-7 text-[13px]"
											>
												暂无会话
											</div>
										) : (
											recents.map(({ root, project, current, row }) => (
												<SessionItem
													key={`${root}:${row.id}`}
													row={row}
													root={root}
													hint={current ? undefined : project}
													isActive={
														current &&
														(activeId ? row.id === activeId : row.active)
													}
													live={current}
													pinMark="global"
													onOpen={() => onOpenSession(root, row.id)}
													actions={actions}
												/>
											))
										)}
									</div>
								</CollapsibleContent>
							</Collapsible>
						</>
					)}

					{/* Section header —「项目」in build mode,「会话」in office mode
              (the scroll area below it is then the office session archive;
              no project tree shows there). "+" starts a session in the
              active workspace either way; the folder picks a project dir
              and so only exists in build mode. */}
					<div
						className="flex flex-none items-center justify-between pt-2 pr-4
							pb-1 pl-3"
					>
						<SectionToggle
							label={officeMode ? '会话' : '项目'}
							open={officeMode ? recentsOpen : projectsOpen}
							onToggle={() =>
								officeMode
									? setRecentsOpen((v) => !v)
									: setProjectsOpen((v) => !v)
							}
						/>
						<div className="flex items-center gap-0.5">
							{hasWorkspace && (
								<Tooltip>
									<TooltipTrigger asChild>
										<button
											type="button"
											data-nodrag
											data-tauri-drag-region="false"
											onClick={onNew}
											aria-label="新建会话"
											className="flex h-5 w-5 items-center justify-center
												rounded-full text-neutral-500 transition-colors
												hover:bg-[color-mix(in_srgb,var(--husk-n200)_60%,transparent)]
												hover:text-neutral-700"
										>
											<Plus className="h-3.5 w-3.5" />
										</button>
									</TooltipTrigger>
									<TooltipContent
										side="top"
										className="pointer-events-none text-xs"
									>
										<ShortcutHint action="new-session">新建会话</ShortcutHint>
									</TooltipContent>
								</Tooltip>
							)}
							{officeMode && officeProject && (
								<Tooltip>
									<TooltipTrigger asChild>
										<button
											ref={officeLinksTrigger}
											type="button"
											data-nodrag
											data-tauri-drag-region="false"
											onClick={() =>
												setLinkTarget({
													root: officeProject.root,
													returnFocus: officeLinksTrigger.current,
												})
											}
											aria-label="关联工作区"
											className="flex h-5 w-5 items-center justify-center
												rounded-full text-neutral-500 transition-colors
												hover:bg-[color-mix(in_srgb,var(--husk-n200)_60%,transparent)]
												hover:text-neutral-700"
										>
											<Folders className="h-3.5 w-3.5" />
										</button>
									</TooltipTrigger>
									<TooltipContent side="right" className="text-xs">
										关联工作区
									</TooltipContent>
								</Tooltip>
							)}
							{onPickWorkspace && !officeMode && (
								<Tooltip>
									<TooltipTrigger asChild>
										<button
											type="button"
											data-nodrag
											data-tauri-drag-region="false"
											onClick={onPickWorkspace}
											aria-label="创建项目"
											className="flex h-5 w-5 items-center justify-center
												rounded-full text-neutral-500 transition-colors
												hover:bg-[color-mix(in_srgb,var(--husk-n200)_60%,transparent)]
												hover:text-neutral-700"
										>
											<FolderPlus className="h-3.5 w-3.5" />
										</button>
									</TooltipTrigger>
									<TooltipContent side="right" className="text-xs">
										创建项目
									</TooltipContent>
								</Tooltip>
							)}
						</div>
					</div>

					{officeMode ? (
						/* 工作: sessions shrink-wrap to a capped strip; the 产物 file
               tree owns the remaining scroller — the same "header then
               contents" split the 项目 tree gives build mode. */
						<>
							<CappedCollapsible open={recentsOpen} maxFraction={0.45}>
								<SidebarScroll
									data-tauri-drag-region="false"
									className="min-h-0 flex-1 overflow-y-auto"
									data-testid="sidebar-office-scroll"
									role="region"
									aria-label="工作会话列表"
									tabIndex={recentsOpen ? 0 : -1}
									onScroll={(event) => loadReachedPage(event, paging)}
									onWheel={(event) => loadOnDownwardWheel(event, paging)}
									onKeyDown={(event) => loadOnPageKey(event, paging)}
								>
									<div className="flex flex-col gap-0.5 px-2 pb-1">
										{error && (
											<button
												type="button"
												onClick={onRetry}
												className="text-text-secondary pl-7 text-[12px]"
											>
												会话列表加载失败，重试
											</button>
										)}
										{!projectsLoaded && !officeProject ? (
											initialBusyShown ? (
												<SidebarRowSkeleton rows={2} />
											) : null
										) : !paging &&
										  officeProject &&
										  officeProject.sessions.every((s) => s.archived) ? (
											<div
												className="text-text-secondary flex h-8 items-center
													pl-7 text-[13px]"
											>
												暂无会话
											</div>
										) : (
											<SessionList
												sessions={officeProject?.sessions ?? []}
												root={officeProject?.root ?? ''}
												paging={paging}
												total={officeProject?.total}
												archivedTotal={officeProject?.archived_total}
												activeId={activeId}
												live
												pinMark="single"
												onOpenSession={onOpenSession}
												actions={actions}
											/>
										)}
									</div>
								</SidebarScroll>
							</CappedCollapsible>
							<div
								className="flex flex-none items-center justify-between gap-2
									pt-2 pr-4 pb-1 pl-3"
							>
								<SectionToggle
									label="产物"
									open={artifactsOpen}
									onToggle={() => setArtifactsOpen((v) => !v)}
								/>
							</div>
							{/* Same scroller rules as the project list — `false` outer,
                  `deep` inner so the empty tail still drags the window. */}
							<div
								aria-hidden={!artifactsOpen}
								inert={!artifactsOpen}
								className={cn(
									`flex min-h-0 basis-0 flex-col overflow-hidden
										transition-[flex-grow,opacity] duration-200
										[transition-timing-function:cubic-bezier(0.16,1,0.3,1)]
										motion-reduce:transition-none`,
									artifactsOpen ? 'flex-1 opacity-100' : 'grow-0 opacity-0'
								)}
							>
								<SidebarScroll
									data-tauri-drag-region="false"
									data-testid="sidebar-artifacts-scroll"
									className="min-h-0 flex-1 transform-gpu overflow-y-auto"
								>
									<div
										data-tauri-drag-region="deep"
										className="flex min-h-full flex-col gap-0.5 px-2 pb-2"
									>
										{officeFilesError && officeFiles === null ? (
											<button
												type="button"
												onClick={() => setOfficeFilesRetry((n) => n + 1)}
												className="text-text-secondary flex h-8 items-center
													pl-7 text-[12px] hover:text-neutral-700"
											>
												产物列表加载失败，重试
											</button>
										) : officeFiles === null ? (
											officeFilesBusy ? (
												<SidebarRowSkeleton rows={2} small />
											) : null
										) : artifactGroups.length === 0 ? (
											<div
												className="text-text-secondary flex h-8 items-center
													pl-7 text-[13px]"
											>
												暂无产物
											</div>
										) : (
											artifactGroups.map((g) => (
												<OfficeFileGroup
													key={g.key}
													label={g.label}
													types={g.types}
													open={openArt.has(g.key)}
													onToggle={() => toggleArtGroup(g.key)}
												/>
											))
										)}
									</div>
								</SidebarScroll>
							</div>
						</>
					) : (
						/* Project list: the content area's only scroller. It must stay
                `false` — the scrollbar's mousedown targets this element, and a
                drag region here makes scrollbar drags move the window. The
                inner wrapper re-enables `deep` so row gaps and the empty tail
                still drag the window (rows opt out themselves). */
						<div
							aria-hidden={!projectsOpen}
							inert={!projectsOpen}
							className={cn(
								`flex min-h-0 basis-0 flex-col overflow-hidden
									transition-[flex-grow,opacity] duration-200
									[transition-timing-function:cubic-bezier(0.16,1,0.3,1)]
									motion-reduce:transition-none`,
								projectsOpen ? 'flex-1 opacity-100' : 'grow-0 opacity-0'
							)}
						>
							<SidebarScroll
								data-tauri-drag-region="false"
								className="min-h-0 flex-1 transform-gpu overflow-y-auto"
								data-testid="sidebar-project-scroll"
								role="region"
								aria-label="项目列表"
								tabIndex={projectsOpen ? 0 : -1}
								onScroll={(event) => loadReachedPage(event, paging)}
								onWheel={(event) => loadOnDownwardWheel(event, paging)}
								onKeyDown={(event) => loadOnPageKey(event, paging)}
							>
								<div
									data-tauri-drag-region="deep"
									className="flex min-h-full flex-col gap-0.5 px-2 pb-2"
								>
									{error && (
										<button
											type="button"
											onClick={onRetry}
											className="text-text-secondary pl-7 text-[12px]"
										>
											会话列表加载失败，重试
										</button>
									)}
									{sshProjects.map((project) => (
										<div
											key={project.address}
											className="group hover:bg-hover flex h-8 items-center
												gap-1 rounded-lg px-2"
											data-tauri-drag-region="false"
										>
											<button
												type="button"
												className="flex min-w-0 flex-1 items-center gap-2
													text-[13px]"
												title={project.address}
												onClick={() => useSshProjects.getState().open(project)}
											>
												<Terminal className="size-4 shrink-0 text-neutral-500" />
												<span className="truncate">{project.name}</span>
												<span className="ml-auto text-xs text-neutral-500">
													SSH
												</span>
											</button>
											<button
												type="button"
												aria-label={'移除 SSH 项目 ' + project.name}
												title="移除项目"
												className="p-1 text-neutral-500 opacity-0
													group-focus-within:opacity-100 group-hover:opacity-100
													focus-visible:opacity-100
													[@media(hover:none)]:opacity-100"
												onClick={() =>
													useSshProjects.getState().remove(project.address)
												}
											>
												<X className="size-3.5" />
											</button>
										</div>
									))}
									{projectList.length === 0 && !projectsLoaded ? (
										initialBusyShown ? (
											<SidebarRowSkeleton rows={3} />
										) : null
									) : projectList.length === 0 && !sshProjects.length ? (
										// Same inset as 暂无会话 — the two empty states are the same kind
										// of thing, so they read at the same level.
										<div
											className="text-text-secondary flex h-8 items-center pl-7
												text-[13px]"
										>
											暂无项目
										</div>
									) : (
										projectList.map((p) => (
											<ProjectItem
												key={p.root}
												project={p}
												onManageLinks={setLinkTarget}
												paging={paging}
												open={expanded.has(p.root)}
												activeId={activeId}
												projectsLoaded={projectsLoaded}
												onToggle={() => toggleProject(p.root)}
												onOpenSession={onOpenSession}
												onSwitchWorkspace={onSwitchWorkspace}
												onRemoveWorkspace={onRemoveWorkspace}
												actions={actions}
											/>
										))
									)}
								</div>
							</SidebarScroll>
						</div>
					)}
				</div>

				<div
					className="session-navigation-surface bg-panel flex h-11 flex-none
						items-center px-4 select-none"
				>
					<div
						data-nodrag
						data-tauri-drag-region="false"
						className="flex items-center gap-3.5"
					>
						<Tooltip>
							<TooltipTrigger asChild>
								<button
									type="button"
									onClick={onOpenSettings}
									aria-label="设置"
									className="rounded p-1 text-neutral-500 transition-colors
										hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
										hover:text-neutral-800"
								>
									<Settings className="h-4 w-4" />
								</button>
							</TooltipTrigger>
							<TooltipContent side="top" className="text-xs">
								<ShortcutHint action="settings">设置</ShortcutHint>
							</TooltipContent>
						</Tooltip>

						<Popover open={notifyOpen} onOpenChange={setNotifyOpen}>
							<Tooltip>
								<TooltipTrigger asChild>
									<PopoverTrigger asChild>
										<button
											type="button"
											aria-label="通知"
											className="relative rounded p-1 text-neutral-500
												transition-colors
												hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
												hover:text-neutral-800"
										>
											<Bell className="h-4 w-4" />
											{unreadCount > 0 && (
												<span
													className="absolute -top-0.5 -right-0.5 h-3.5
														min-w-3.5 rounded-full bg-red-500 px-0.5 text-center
														text-[9px] leading-[14px] font-semibold text-zinc-50
														select-none"
												>
													{unreadCount > 99 ? '99+' : unreadCount}
												</span>
											)}
										</button>
									</PopoverTrigger>
								</TooltipTrigger>
								<TooltipContent side="top" className="text-xs">
									通知
								</TooltipContent>
							</Tooltip>
							<PopoverContent
								side="top"
								align="start"
								collisionPadding={8}
								aria-label="通知中心"
								onOpenAutoFocus={(event) => {
									event.preventDefault();
									(event.currentTarget as HTMLElement).focus();
								}}
								tabIndex={-1}
								className="w-[min(340px,calc(100vw-16px))] overflow-hidden p-0
									text-xs"
							>
								<NotificationPanel
									projects={projects}
									onOpen={(root, session) => {
										setNotifyOpen(false);
										onOpenSession(root, session);
									}}
								/>
							</PopoverContent>
						</Popover>
					</div>
					{/* The terminal is a panel of the main column, not an app-level
              setting like the two on the left — it sits at the far end. */}
					{onToggleTerminal && (
						<div
							data-nodrag
							data-tauri-drag-region="false"
							className="ml-auto flex items-center"
						>
							<TerminalToggle open={terminalOpen} onToggle={onToggleTerminal} />
						</div>
					)}
				</div>
			</aside>
			{linkTarget && (
				<LinkedRootsDialog
					target={linkTarget}
					onPrimary={onPrimary}
					onClose={() => setLinkTarget(null)}
				/>
			)}
		</TooltipProvider>
	);
}

/** A project's (or office's) sessions: live rows first, archived ones folded
 *  under a collapsed 已归档 toggle at the bottom. */
function SessionList({
	sessions,
	root,
	paging,
	total,
	archivedTotal,
	activeId,
	live,
	small = false,
	pinMark = 'workspace',
	onOpenSession,
	actions,
}: {
	sessions: ProjectSessionRow[];
	root: string;
	paging?: SidebarPaging;
	total?: number;
	archivedTotal?: number;
	activeId?: number;
	/** The rows belong to the active workspace (fork/delete available). */
	live: boolean;
	small?: boolean;
	/** See `SessionItem.pinMark`. */
	pinMark?: PinMark;
	onOpenSession: (root: string, id: number) => void;
	actions: SessionActions;
}) {
	const [showArchived, setShowArchived] = useState(false);
	useEffect(() => {
		if (!root) return;
		const stopVisible = paging?.ensurePage(root);
		const stopArchived = showArchived
			? paging?.ensurePage(root, true)
			: undefined;
		return () => {
			stopVisible?.();
			stopArchived?.();
		};
	}, [paging?.ensurePage, paging?.generation, root, showArchived]);
	const visible = sessions.filter((s) => !s.archived);
	const archived = sessions.filter((s) => s.archived);
	const archiveCount = archivedTotal ?? archived.length;
	const item = (s: ProjectSessionRow) => (
		<SessionItem
			key={s.id}
			row={s}
			root={root}
			isActive={live && (activeId ? s.id === activeId : s.active)}
			live={live}
			pinMark={pinMark}
			onOpen={() => onOpenSession(root, s.id)}
			actions={actions}
		/>
	);
	return (
		<>
			{/* The active row can live outside the prefix, including in archives. */}
			{!showArchived &&
				archived
					.filter((s) => live && (activeId ? s.id === activeId : s.active))
					.map(item)}
			{visible.map(item)}
			{paging?.get(root).loaded && (total ?? visible.length) === 0 && (
				<div
					className="text-text-secondary flex h-7 items-center pl-7 text-[12px]"
				>
					暂无对话记录
				</div>
			)}
			<SidebarPageTail root={root} paging={paging} />
			{archiveCount > 0 && (
				<button
					type="button"
					data-nodrag
					data-tauri-drag-region="false"
					onClick={() => setShowArchived((v) => !v)}
					className={cn(
						`text-text-secondary flex flex-none items-center gap-1 pl-7
						hover:text-neutral-700`,
						small ? 'h-7 text-[12px]' : 'h-8 text-[13px]'
					)}
				>
					{showArchived ? (
						<ChevronDown className="h-3 w-3" />
					) : (
						<ChevronRight className="h-3 w-3" />
					)}
					已归档 {archiveCount}
				</button>
			)}
			{showArchived && archived.map(item)}
			{showArchived && <SidebarPageTail root={root} archived paging={paging} />}
		</>
	);
}

function SessionItem({
	row,
	root,
	isActive,
	hint,
	live,
	pinMark,
	onOpen,
	actions,
}: {
	row: SessionRow;
	root: string;
	isActive: boolean;
	/** Trailing project label — set on the cross-project recent list so rows
	 * from different projects stay tellable apart. */
	hint?: string;
	/** The row belongs to the active workspace. Fork/delete need its live
	 *  actor (ids are per-workspace), so other projects' rows omit them. */
	live: boolean;
	/** Which pin the row shows and its menu offers — each list orders by its
	 *  own. `single`: office mode is one workspace, so there is no workspace vs
	 *  global distinction — one plain 置顶 (the workspace pin) is the whole of it. */
	pinMark: PinMark;
	onOpen: () => void;
	actions: SessionActions;
}) {
	const displayTitle =
		row.title === 'new session' ? '新会话' : row.title || `会话 ${row.id}`;
	const [menuOpen, setMenuOpen] = useState(false);
	// A row whose session delegated work reads differently from one merely
	// streaming: the orb names which of the two is going on.
	const subagentRunning = useHasRunningChildren(root, row.id);
	const pinnedHere = pinMark === 'global' ? row.pinned_global : row.pinned;

	const copyId = () => {
		void navigator.clipboard
			.writeText(String(row.id))
			.then(() => toast.success(`已复制会话 ID：${row.id}`))
			.catch(() => toast.error('复制失败'));
	};

	// Identical items for the "···" dropdown and the row's right-click menu.
	// The two Radix families keep separate `Menu` contexts, so the same JSX
	// can't be shared — one builder renders the items with whichever
	// primitives the host menu provides.
	const renderActionItems = (M: {
		Item: typeof DropdownMenuItem;
		Separator: typeof DropdownMenuSeparator;
		Sub: typeof DropdownMenuSub;
		SubTrigger: typeof DropdownMenuSubTrigger;
		SubContent: typeof DropdownMenuSubContent;
	}) => {
		const item = (
			icon: ReactNode,
			label: string,
			run: () => void,
			danger = false
		) => (
			<M.Item
				className={cn(
					'cursor-pointer gap-2 text-xs',
					danger && INK_OVERLAY_DESTRUCTIVE
				)}
				onSelect={run}
			>
				{icon}
				{label}
			</M.Item>
		);
		const icon = 'h-3.5 w-3.5';
		return (
			<>
				{actions.rename &&
					item(<Pen className={icon} />, '重命名', () =>
						actions.rename?.(root, row)
					)}
				{!row.archived &&
					pinMark === 'single' &&
					item(
						<Bookmark className={cn(icon, row.pinned && 'fill-current')} />,
						row.pinned ? '取消置顶' : '置顶',
						() => actions.pin?.(root, row.id, !row.pinned)
					)}
				{!row.archived && pinMark !== 'single' && (
					<M.Sub>
						<M.SubTrigger className="gap-2 text-xs">
							<Bookmark
								className={cn(
									icon,
									(row.pinned || row.pinned_global) && 'fill-current'
								)}
							/>
							置顶
						</M.SubTrigger>
						<M.SubContent className="min-w-[140px]">
							{item(
								<Folder className={icon} />,
								row.pinned ? '取消工作区置顶' : '在工作区置顶',
								() => actions.pin?.(root, row.id, !row.pinned)
							)}
							{item(
								<Globe className={icon} />,
								row.pinned_global ? '取消全局置顶' : '在全局置顶',
								() => actions.pinGlobal?.(root, row.id, !row.pinned_global)
							)}
						</M.SubContent>
					</M.Sub>
				)}
				{live &&
					actions.fork &&
					item(<GitFork className={icon} />, 'Fork 会话', () =>
						actions.fork?.(root, row)
					)}
				<M.Separator />
				{item(<Copy className={icon} />, '复制会话 ID', copyId)}
				{actions.exportRecord &&
					item(<Download className={icon} />, '导出记录', () =>
						actions.exportRecord?.(root, row.id)
					)}
				<M.Separator />
				{item(
					<Archive className={icon} />,
					row.archived ? '取消归档' : '归档',
					() => actions.archive?.(root, row, !row.archived)
				)}
				{live &&
					actions.delete &&
					item(
						<Bin className={icon} />,
						'删除会话',
						() => actions.delete?.(root, row),
						true
					)}
			</>
		);
	};

	const rowEl = (
		<div
			role="button"
			tabIndex={0}
			data-nodrag
			data-tauri-drag-region="false"
			onClick={onOpen}
			onKeyDown={(e) => {
				if (e.target !== e.currentTarget) return;
				if (e.key === 'Enter') onOpen();
				else if (e.key === ' ') e.preventDefault();
			}}
			onKeyUp={(e) => {
				if (e.target === e.currentTarget && e.key === ' ') onOpen();
			}}
			className={cn(
				`group relative flex h-8 min-h-8 w-full flex-none shrink-0
				cursor-pointer items-center gap-1.5 rounded-md pr-2 pl-7 text-[13px]
				transition-colors select-none`,
				isActive
					? `bg-[color-mix(in_srgb,var(--husk-black)_6%,transparent)]
						text-neutral-900`
					: `font-normal text-neutral-600
						hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
						hover:text-neutral-900`,
				row.archived && 'text-text-secondary'
			)}
		>
			<span className="min-w-0 flex-1 truncate text-left">{displayTitle}</span>
			{pinnedHere && (
				<Bookmark
					className="h-3 w-3 flex-none fill-current text-amber-500
						dark:text-amber-400"
				/>
			)}
			{hint && (
				<span
					className="text-text-secondary max-w-[64px] flex-none truncate
						text-[11px]"
				>
					{hint}
				</span>
			)}
			{/* Trailing: the running orb keeps its slot; the more menu floats
          over the row's right edge on hover/focus — a non-running row
          reserves nothing (the old fixed w-5 cell read as a dead gap). */}
			{row.running && (
				<span className="relative h-5 w-5 flex-none">
					{!menuOpen && (
						<Orb
							variant={subagentRunning ? 'G2' : 'C3'}
							size={14}
							label={subagentRunning ? '子代理运行中' : undefined}
							className="absolute inset-0 flex items-center justify-center
								text-neutral-800 group-focus-within:opacity-0
								group-hover:opacity-0"
						/>
					)}
				</span>
			)}
			<DropdownMenu onOpenChange={setMenuOpen}>
				<DropdownMenuTrigger asChild>
					<button
						type="button"
						data-nodrag
						data-tauri-drag-region="false"
						aria-label="会话操作"
						onClick={(e) => e.stopPropagation()}
						onKeyDown={(e) => e.stopPropagation()}
						// Keep in the tab order (`opacity-0` rather than `invisible`) so
						// keyboard users can Tab to it and `group-focus-within` keeps it
						// visible while focused.
						className="pointer-events-none absolute top-1/2 right-2 flex h-5 w-5
							-translate-y-1/2 items-center justify-center rounded-full
							bg-[color-mix(in_srgb,var(--husk-panel)_85%,transparent)]
							text-neutral-500 opacity-0 backdrop-blur-sm transition-opacity
							group-focus-within:pointer-events-auto
							group-focus-within:opacity-100 group-hover:pointer-events-auto
							group-hover:opacity-100
							hover:bg-[color-mix(in_srgb,var(--husk-n300)_60%,transparent)]
							hover:text-neutral-700 focus-visible:pointer-events-auto
							focus-visible:opacity-100 data-[state=open]:pointer-events-auto
							data-[state=open]:opacity-100
							[@media(hover:none)]:pointer-events-auto
							[@media(hover:none)]:opacity-100"
					>
						<MoreHorizontal className="h-3.5 w-3.5" />
					</button>
				</DropdownMenuTrigger>
				{/* The menu portals out of the DOM but stays inside this row in the
            React tree, so its clicks and keys bubble to the row's
            onClick/onKeyDown and open the session. Stop them all here, once. */}
				<DropdownMenuContent
					side="right"
					align="start"
					sideOffset={4}
					className="min-w-[150px]"
					onClick={(e) => e.stopPropagation()}
					onKeyDown={(e) => e.stopPropagation()}
				>
					{renderActionItems({
						Item: DropdownMenuItem,
						Separator: DropdownMenuSeparator,
						Sub: DropdownMenuSub,
						SubTrigger: DropdownMenuSubTrigger,
						SubContent: DropdownMenuSubContent,
					})}
				</DropdownMenuContent>
			</DropdownMenu>
		</div>
	);

	// Right-click on the row opens the same menu the "···" button does.
	return (
		<ContextMenu>
			<ContextMenuTrigger asChild>{rowEl}</ContextMenuTrigger>
			<ContextMenuContent
				className="min-w-[150px]"
				onClick={(e) => e.stopPropagation()}
				onKeyDown={(e) => e.stopPropagation()}
			>
				{renderActionItems({
					Item: ContextMenuItem as typeof DropdownMenuItem,
					Separator: ContextMenuSeparator as typeof DropdownMenuSeparator,
					Sub: ContextMenuSub as typeof DropdownMenuSub,
					SubTrigger: ContextMenuSubTrigger as typeof DropdownMenuSubTrigger,
					SubContent: ContextMenuSubContent as typeof DropdownMenuSubContent,
				})}
			</ContextMenuContent>
		</ContextMenu>
	);
}

/** One day group in the office 产物 tree — mirrors `ProjectItem`: a
 * collapsible header (chevron + folder + label + count) whose children are
 * type sub-groups (PDF/DOC/PPT/素材), each collapsible down to file rows. */
function OfficeFileGroup({
	label,
	types,
	open,
	onToggle,
}: {
	label: string;
	types: { key: string; label: string; rep: string; files: RecentArtifact[] }[];
	open: boolean;
	onToggle: () => void;
}) {
	const count = types.reduce((n, t) => n + t.files.length, 0);
	// Type sub-groups start COLLAPSED — positive `openTypes` set ensures newly
	// arriving categories (e.g. a fresh pptx or asset) stay collapsed too.
	const [openTypes, setOpenTypes] = useState<Set<string>>(() => new Set());
	const toggleType = (key: string) =>
		setOpenTypes((prev) => {
			const next = new Set(prev);
			if (next.has(key)) next.delete(key);
			else next.add(key);
			return next;
		});
	return (
		<div className="flex flex-col">
			<div
				data-nodrag
				data-tauri-drag-region="false"
				className={cn(
					'session-navigation-surface',
					open && 'sidebar-heading bg-panel sticky top-0 z-10 pb-0.5'
				)}
			>
				<div
					role="button"
					tabIndex={0}
					data-nodrag
					data-tauri-drag-region="false"
					onClick={onToggle}
					onKeyDown={(e) => {
						if (e.key === 'Enter' || e.key === ' ') {
							e.preventDefault();
							onToggle();
						}
					}}
					className="group flex w-full cursor-pointer items-center gap-1.5
						rounded-md px-2 py-1.5 text-left text-[13px] text-neutral-800
						transition-colors
						hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]"
				>
					<span className="shrink-0 text-neutral-500">
						{open ? (
							<ChevronDown className="h-3.5 w-3.5" />
						) : (
							<ChevronRight className="h-3.5 w-3.5" />
						)}
					</span>
					<span className="shrink-0 text-neutral-500">
						{open ? (
							<FolderOpen className="h-4 w-4" />
						) : (
							<Folder className="h-4 w-4" />
						)}
					</span>
					<span className="min-w-0 flex-1 truncate font-medium">{label}</span>
					<span
						className="text-text-secondary flex-none text-[11px] tabular-nums"
					>
						{count}
					</span>
				</div>
			</div>
			{open && (
				<div className="flex flex-col gap-0.5">
					{types.map((t) => {
						const tOpen = openTypes.has(t.key);
						return (
							<div key={t.key} className="flex flex-col">
								<div
									role="button"
									tabIndex={0}
									data-nodrag
									data-tauri-drag-region="false"
									onClick={() => toggleType(t.key)}
									onKeyDown={(e) => {
										if (e.key === 'Enter' || e.key === ' ') {
											e.preventDefault();
											toggleType(t.key);
										}
									}}
									className="group relative flex h-8 min-h-8 w-full
										cursor-pointer items-center gap-1.5 rounded-md pr-2 pl-4
										text-[13px] text-neutral-600 transition-colors select-none
										hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
										hover:text-neutral-900"
								>
									<span className="shrink-0 text-neutral-400">
										{tOpen ? (
											<ChevronDown className="h-3 w-3" />
										) : (
											<ChevronRight className="h-3 w-3" />
										)}
									</span>
									<ExtIcon ext={t.rep} />
									<span className="min-w-0 flex-1 truncate text-[12px]">
										{t.label}
									</span>
									<span
										className="text-text-secondary flex-none text-[11px]
											tabular-nums"
									>
										{t.files.length}
									</span>
								</div>
								{tOpen && (
									<div className="flex flex-col gap-0.5">
										{t.files.map((f) => (
											<OfficeFileRow key={f.path} file={f} />
										))}
									</div>
								)}
							</div>
						);
					})}
				</div>
			)}
		</div>
	);
}

/** One produced file row under an 产物 date group — binary office docs open
 *  in the system app while images/text preview in the dock; hover chips offer
 *  external open / save-as / reveal matching the artifacts dock. */
function OfficeFileRow({ file }: { file: RecentArtifact }) {
	const dir = file.path.includes('/')
		? file.path.slice(0, file.path.lastIndexOf('/'))
		: '';
	const external = () =>
		void openPath(file.path).catch((err) =>
			toast.error(`打开失败：${err instanceof Error ? err.message : err}`)
		);
	const open = () =>
		isSystemOpenDoc(file.path) ? external() : previewOfficeFile(file.path);
	return (
		<div
			role="button"
			tabIndex={0}
			data-nodrag
			data-tauri-drag-region="false"
			onClick={open}
			onKeyDown={(e) => {
				if (e.target !== e.currentTarget) return;
				if (e.key === 'Enter') open();
				else if (e.key === ' ') e.preventDefault();
			}}
			onKeyUp={(e) => {
				if (e.target === e.currentTarget && e.key === ' ') open();
			}}
			title={file.path}
			className="group relative flex h-8 min-h-8 w-full cursor-pointer
				items-center gap-1.5 rounded-md pr-2 pl-9 text-[13px] text-neutral-600
				transition-colors select-none
				hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
				hover:text-neutral-900"
		>
			<ExtIcon ext={fileExt(file.name)} />
			<span className="min-w-0 flex-1 truncate">{file.name}</span>
			{dir && (
				<span
					className="text-text-secondary max-w-[72px] flex-none truncate
						text-[11px]"
				>
					{dir}
				</span>
			)}
			{/* Floating hover/focus actions — stay in the tab order via opacity so
          keyboard users can reach 打开 / 另存为 / 在文件夹中显示. */}
			<span
				className="pointer-events-none absolute top-1/2 right-1 flex
					-translate-y-1/2 items-center gap-0.5 rounded-full
					bg-[color-mix(in_srgb,var(--husk-panel)_85%,transparent)] p-0.5
					opacity-0 backdrop-blur-sm transition-opacity
					group-focus-within:pointer-events-auto group-focus-within:opacity-100
					group-hover:pointer-events-auto group-hover:opacity-100
					[@media(hover:none)]:pointer-events-auto
					[@media(hover:none)]:opacity-100"
			>
				<button
					type="button"
					aria-label="打开"
					onClick={(e) => {
						e.stopPropagation();
						external();
					}}
					className="flex h-5 w-5 items-center justify-center rounded-full
						text-neutral-500
						hover:bg-[color-mix(in_srgb,var(--husk-n300)_60%,transparent)]
						hover:text-neutral-700"
				>
					<ExternalLink className="h-3 w-3" />
				</button>
				<button
					type="button"
					aria-label="另存为"
					onClick={(e) => {
						e.stopPropagation();
						void saveArtifact(file.path).catch((err) =>
							toast.error(
								`另存为失败：${err instanceof Error ? err.message : err}`
							)
						);
					}}
					className="flex h-5 w-5 items-center justify-center rounded-full
						text-neutral-500
						hover:bg-[color-mix(in_srgb,var(--husk-n300)_60%,transparent)]
						hover:text-neutral-700"
				>
					<Download className="h-3 w-3" />
				</button>
				<button
					type="button"
					aria-label="在文件夹中显示"
					onClick={(e) => {
						e.stopPropagation();
						void revealPath(file.path).catch((err) =>
							toast.error(
								`打开文件夹失败：${err instanceof Error ? err.message : err}`
							)
						);
					}}
					className="flex h-5 w-5 items-center justify-center rounded-full
						text-neutral-500
						hover:bg-[color-mix(in_srgb,var(--husk-n300)_60%,transparent)]
						hover:text-neutral-700"
				>
					<FolderOpen className="h-3 w-3" />
				</button>
			</span>
		</div>
	);
}

/** One project row: click toggles its full conversation list; non-active
 * projects expose a hover "switch to this project" action. */
function ProjectItem({
	project,
	onManageLinks,
	paging,
	open,
	activeId,
	projectsLoaded,
	onToggle,
	onOpenSession,
	onSwitchWorkspace,
	onRemoveWorkspace,
	actions,
}: {
	onManageLinks: (target: LinkTarget) => void;
	project: ProjectOverview & { total?: number; archived_total?: number };
	paging?: SidebarPaging;
	open: boolean;
	activeId?: number;
	projectsLoaded: boolean;
	onToggle: () => void;
	onOpenSession: (root: string, id: number) => void;
	onSwitchWorkspace?: (path: string) => void;
	onRemoveWorkspace?: (project: ProjectOverview) => void;
	actions: SessionActions;
}) {
	const trigger = useRef<HTMLDivElement>(null);
	// Menu focus (including portalled items) bubbles back through the row.
	// Ignore it and pending hover timers until the next visit.
	const [overlay, setOverlay] = useState<
		'idle' | 'path' | 'menu' | 'dismissed'
	>('idle');
	const menuChanged = (visible: boolean) =>
		setOverlay(visible ? 'menu' : 'dismissed');
	const resetPath = () =>
		setOverlay((current) => (current === 'dismissed' ? 'idle' : current));
	const count =
		project.total ?? project.sessions.filter((s) => !s.archived).length;
	const menuItems = (
		Item: typeof DropdownMenuItem | typeof ContextMenuItem
	) => (
		<>
			{!project.current && onSwitchWorkspace && (
				<Item
					className="gap-2 text-xs"
					onSelect={() => onSwitchWorkspace(project.root)}
				>
					<FolderOpen className="size-3.5" />
					切换到此项目
				</Item>
			)}
			<Item
				className="gap-2 text-xs"
				onSelect={() =>
					onManageLinks({ root: project.root, returnFocus: trigger.current })
				}
			>
				<Folders className="size-3.5" />
				关联工作区
			</Item>
			{onRemoveWorkspace && (
				<Item
					className={cn('gap-2 text-xs', INK_OVERLAY_DESTRUCTIVE)}
					onSelect={() => onRemoveWorkspace(project)}
				>
					<X className="size-3.5" />
					移除项目
				</Item>
			)}
		</>
	);
	return (
		<div className="flex flex-col">
			<div
				data-nodrag
				data-tauri-drag-region="false"
				className={cn(
					'session-navigation-surface',
					open && 'sidebar-heading bg-panel sticky top-0 z-10 pb-0.5'
				)}
			>
				<ContextMenu onOpenChange={menuChanged}>
					<ContextMenuTrigger asChild>
						<div>
							<Tooltip
								open={overlay === 'path'}
								onOpenChange={(visible) =>
									setOverlay((current) =>
										current === 'menu' || current === 'dismissed'
											? current
											: visible
												? 'path'
												: 'idle'
									)
								}
							>
								<TooltipTrigger
									asChild
									onPointerEnter={resetPath}
									onBlur={resetPath}
								>
									<div
										ref={trigger}
										role="button"
										aria-label={
											count ? project.name + ' ' + count : project.name
										}
										aria-expanded={open}
										tabIndex={0}
										data-nodrag
										data-tauri-drag-region="false"
										onClick={onToggle}
										onKeyDown={(e) => {
											if (e.key === 'Enter' || e.key === ' ') {
												e.preventDefault();
												onToggle();
											}
										}}
										className="group relative flex w-full cursor-pointer
											items-center gap-1.5 rounded-md px-2 py-1.5 text-left
											text-[13px] text-neutral-800 transition-colors
											hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]"
									>
										<span className="shrink-0 text-neutral-500">
											{open ? (
												<FolderOpen className="h-4 w-4" aria-hidden="true" />
											) : (
												<Folder className="h-4 w-4" aria-hidden="true" />
											)}
										</span>
										<span className="min-w-0 flex-1 truncate font-medium">
											{project.name}
										</span>
										{/* Hover actions float over the count badge / current dot —
                `invisible`-in-flow used to reserve ~40px of dead space on
                every row. */}
										<span
											className="pointer-events-none absolute top-1/2 right-1
												flex -translate-y-1/2 items-center gap-0.5 rounded-full
												bg-[color-mix(in_srgb,var(--husk-panel)_85%,transparent)]
												p-0.5 opacity-0 backdrop-blur-sm transition-opacity
												group-focus-within:pointer-events-auto
												group-focus-within:opacity-100
												group-hover:pointer-events-auto group-hover:opacity-100
												has-[[data-state=open]]:pointer-events-auto
												has-[[data-state=open]]:opacity-100
												[@media(hover:none)]:pointer-events-auto
												[@media(hover:none)]:opacity-100"
										>
											{!project.current && onSwitchWorkspace && (
												<button
													type="button"
													data-nodrag
													data-tauri-drag-region="false"
													aria-label="切换到此项目"
													onClick={(e) => {
														e.stopPropagation();
														onSwitchWorkspace(project.root);
													}}
													onKeyDown={(e) => e.stopPropagation()}
													className="flex h-5 w-5 flex-none items-center
														justify-center rounded-full text-neutral-500
														hover:bg-[color-mix(in_srgb,var(--husk-n200)_60%,transparent)]
														hover:text-neutral-700"
												>
													<FolderOpen className="h-3.5 w-3.5" />
												</button>
											)}
											<DropdownMenu onOpenChange={menuChanged}>
												<DropdownMenuTrigger asChild>
													<button
														type="button"
														aria-label="项目操作"
														onClick={(e) => e.stopPropagation()}
														onKeyDown={(e) => e.stopPropagation()}
														className="flex size-5 items-center justify-center
															rounded-full text-neutral-500 hover:bg-neutral-200
															hover:text-neutral-800"
													>
														<MoreHorizontal className="size-3.5" />
													</button>
												</DropdownMenuTrigger>
												<DropdownMenuContent
													side="right"
													align="start"
													className="min-w-[150px]"
													onClick={(e) => e.stopPropagation()}
													onKeyDown={(e) => e.stopPropagation()}
												>
													{menuItems(DropdownMenuItem)}
												</DropdownMenuContent>
											</DropdownMenu>
										</span>
										{/* Archived sessions are out of sight, so out of the count too. */}
										{count > 0 && (
											<span
												className="text-text-secondary flex-none text-[11px]
													tabular-nums"
											>
												{count}
											</span>
										)}
										{project.current && (
											<span
												className="h-1.5 w-1.5 shrink-0 rounded-full
													bg-neutral-800"
											/>
										)}
									</div>
								</TooltipTrigger>
								{overlay === 'path' && (
									<TooltipContent side="right" sideOffset={8}>
										{project.root}
									</TooltipContent>
								)}
							</Tooltip>
						</div>
					</ContextMenuTrigger>
					<ContextMenuContent className="min-w-[150px]">
						{menuItems(ContextMenuItem)}
					</ContextMenuContent>
				</ContextMenu>
			</div>

			{open && (
				<div className="flex flex-col gap-0.5">
					{!paging && project.sessions.length === 0 && !projectsLoaded ? (
						<SidebarRowSkeleton rows={2} small />
					) : !paging && project.sessions.length === 0 ? (
						<div
							className="text-text-secondary flex h-7 items-center pl-7
								text-[12px]"
						>
							暂无对话记录
						</div>
					) : (
						<SessionList
							sessions={project.sessions}
							root={project.root}
							paging={paging}
							total={project.total}
							archivedTotal={project.archived_total}
							activeId={activeId}
							live={project.current}
							small
							onOpenSession={onOpenSession}
							actions={actions}
						/>
					)}
				</div>
			)}
		</div>
	);
}
