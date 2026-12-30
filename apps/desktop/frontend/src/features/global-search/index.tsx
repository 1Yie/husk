import {
	useId,
	useLayoutEffect,
	useRef,
	useState,
	type ReactNode,
} from 'react';
import {
	Layers,
	FileText,
	Folder,
	MessageSquare,
	Settings,
	SquareTerminal,
	Plug,
	CalendarClock,
} from '@keyline-icons/react';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { SearchBox } from '@/components/ui/search-box';
import {
	MENU_LABEL_CLASS,
	MENU_ITEM_BASE_CLASS,
	MENU_SHORTCUT_CLASS,
} from '@/components/ui/menu-styles';
import { Skeleton } from '@/components/ui/skeleton';
import { WorkspaceFileIcon } from '@/features/workspace-files/components/file-icon';
import { runCommand } from '@/lib/command-registry';
import { bindingLabel, shortcutDefinition } from '@/lib/shortcuts';
import { useShortcutStore } from '@/lib/shortcuts-store';
import {
	SURFACE_OVERLAY,
	SURFACE_OVERLAY_SELECTED,
	BORDER_OVERLAY_DIVIDER,
} from '@/lib/theme';
import { cn } from '@/lib/utils';
import { useWorkspaceNavigation } from '@/lib/workspace-navigation';
import { filters, useResultsFor, type Filter } from './results';

const filterIcons = {
	全部: Layers,
	聊天: MessageSquare,
	操作: SquareTerminal,
	文件: Folder,
	文本: FileText,
};

const actions = [
	['settings', Settings, '设置'],
	['terminal', SquareTerminal, '终端'],
	['automations', CalendarClock, '自动任务'],
	['plugins', Plug, '插件'],
] as const;

interface Row {
	key: string;
	section: string;
	label: string;
	icon: ReactNode;
	hint?: string;
	excerpt?: string | null;
	shortcut?: string;
	run: () => void;
}

interface Props {
	root: string;
	onClose: () => void;
	onSession?: (root: string, id: number) => void;
}

// Keep the portal mounted so Radix can finish both exit animations.
// The query state and IPC calls live only as long as the content.
export function GlobalSearch({
	open = true,
	...props
}: Props & { open?: boolean }) {
	return (
		<Dialog
			open={open}
			onOpenChange={(open) => {
				if (!open) props.onClose();
			}}
		>
			<DialogContent
				hideClose
				aria-describedby={undefined}
				className={cn(
					SURFACE_OVERLAY,
					// The dialog scrim dims the backdrop before the menu tint is composited.
					// Restore light surfaces under the panel only, leaving the scrim intact.
					'backdrop-brightness-[2.4] dark:backdrop-brightness-100',
					`@container flex h-[min(27rem,82dvh)] w-[calc(100vw-2rem)]
					max-w-[43rem] flex-col gap-0 overflow-hidden rounded-2xl p-0`
				)}
			>
				<DialogTitle className="sr-only">全局搜索</DialogTitle>
				<SearchResults open={open} key={props.root} {...props} />
			</DialogContent>
		</Dialog>
	);
}

function SearchResults({
	root,
	onClose,
	onSession,
	open,
}: Props & { open: boolean }) {
	const [query, setQuery] = useState('');
	const [filter, setFilter] = useState<Filter>('全部');
	const [selected, setSelected] = useState('');
	const input = useRef<HTMLInputElement>(null);
	const list = useRef<HTMLDivElement>(null);
	const id = useId();
	const nav = useWorkspaceNavigation();
	const bindings = useShortcutStore((s) => s.bindings);
	const result = useResultsFor(root, filter, query, open);
	const q = query.trim().toLowerCase();
	const rows: Row[] = [];
	if (filter === '操作' || (filter === '全部' && q)) {
		const matches = actions
			.map(([action, Icon, label]) => {
				const shortcut = bindingLabel(bindings[action]);
				const score = Math.min(
					...[label, shortcutDefinition(action).label, action, shortcut].map(
						(value) => {
							const name = value.toLowerCase();
							if (!q || name === q) return 0;
							if (name.includes(q)) return 1;
							let pos = 0;
							for (const char of q) {
								const index = name.indexOf(char, pos);
								if (index < 0) return Infinity;
								pos = index + char.length;
							}
							return 2;
						}
					)
				);
				return { action, Icon, label, shortcut, score };
			})
			.sort((a, b) => a.score - b.score);
		for (const { action, Icon, label, shortcut, score } of matches) {
			if (!Number.isFinite(score)) continue;
			rows.push({
				key: action,
				section: '快捷操作',
				label,
				icon: <Icon />,
				shortcut,
				run: () => runCommand(action),
			});
		}
	}
	for (const chat of result.sessions) {
		rows.push({
			key: JSON.stringify([chat.root, chat.id]),
			section: '聊天',
			label: chat.title && chat.title !== 'new session' ? chat.title : '新会话',
			excerpt: chat.excerpt,
			hint: chat.project,
			icon: <MessageSquare />,
			run: () => onSession?.(chat.root, chat.id),
		});
	}
	for (const path of result.files) {
		const split = path.lastIndexOf('/');
		const name = path.slice(split + 1);
		rows.push({
			key: 'file:' + path,
			section: q ? '文件' : '最近的文件',
			label: name,
			hint: split > 0 ? path.slice(0, split) : undefined,
			icon: <WorkspaceFileIcon name={name} />,
			run: () => nav?.openFile({ path }),
		});
	}
	for (const { path, line, excerpt } of result.text) {
		rows.push({
			key: 'text:' + line + ':' + path,
			section: '文本',
			label: excerpt,
			hint: path + ':' + line,
			icon: <WorkspaceFileIcon name={path.split('/').pop()!} />,
			run: () => nav?.openFile({ path, line }),
		});
	}
	const active = Math.max(
		0,
		rows.findIndex((row) => row.key === selected)
	);
	const activeKey = rows[active]?.key;
	useLayoutEffect(() => {
		if (list.current) list.current.scrollTop = 0;
	}, [query, filter]);

	function selectWithKeyboard(index: number) {
		setSelected(rows[index].key);
		const box = list.current;
		const option = box?.querySelector<HTMLElement>(`[id="${id}-${index}"]`);
		if (!box || !option) return;
		if (!index) box.scrollTop = 0;
		else if (option.offsetTop < box.scrollTop) box.scrollTop = option.offsetTop;
		else if (
			option.offsetTop + option.offsetHeight >
			box.scrollTop + box.clientHeight
		)
			box.scrollTop = option.offsetTop + option.offsetHeight - box.clientHeight;
	}
	function pick(row: Row) {
		onClose();
		row.run();
	}
	function switchFilter(value: Filter) {
		setSelected('');
		setFilter(value);
		input.current?.focus();
	}
	function statusMessage() {
		if (result.error) return '部分结果加载失败';
		if (result.skipped) return '部分文件或会话无法检索';
		if (!root && (filter === '文件' || filter === '文本'))
			return '请先打开文件夹';
		if (!q && filter === '文本') return '输入要查找的文本';
		if (!q && filter === '文件') return '暂无最近打开的文件';
		return '无匹配项';
	}
	return (
		<>
			<SearchBox
				integrated
				inputRef={input}
				inputProps={{
					role: 'combobox',
					'aria-autocomplete': 'list',
					'aria-expanded': true,
					'aria-controls': id,
					'aria-activedescendant': activeKey ? id + '-' + active : undefined,
					autoComplete: 'off',
				}}
				placeholder="搜索..."
				className="shrink-0 sm:w-full"
				value={query}
				onChange={(value) => {
					if (!value) input.current?.focus();
					setQuery(value);
					setSelected('');
				}}
				onKeyDown={(e) => {
					if (e.nativeEvent.isComposing || e.keyCode === 229) return;
					if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
						e.preventDefault();
						if (
							e.key === 'ArrowDown' &&
							result.loadMore &&
							active >= rows.length - 4
						) {
							result.loadMore();
							if (active === rows.length - 1) return;
						}
						if (rows.length)
							selectWithKeyboard(
								(active + (e.key === 'ArrowDown' ? 1 : -1) + rows.length) %
									rows.length
							);
					} else if (e.key === 'Enter') {
						e.preventDefault();
						if (rows[active]) pick(rows[active]);
					} else if (e.key === 'Tab') {
						e.preventDefault();
						switchFilter(
							filters[
								(filters.indexOf(filter) +
									(e.shiftKey ? -1 : 1) +
									filters.length) %
									filters.length
							]
						);
					}
				}}
			/>
			<div
				role="group"
				aria-label="搜索范围"
				className={cn(
					`no-scrollbar flex shrink-0 gap-1 overflow-x-auto border-b px-3
					@[26rem]:gap-4`,
					BORDER_OVERLAY_DIVIDER
				)}
			>
				{filters.map((item) => {
					const Icon = filterIcons[item];
					return (
						<button
							key={item}
							type="button"
							aria-pressed={item === filter}
							onClick={() => switchFilter(item)}
							className={cn(
								`flex h-9 flex-1 shrink-0 cursor-pointer items-center
								justify-center gap-1.5 border-b-2 px-1 text-[13px] font-medium
								whitespace-nowrap transition-colors @[26rem]:flex-none
								@[26rem]:px-2`,
								item === filter
									? 'border-neutral-900 text-neutral-900'
									: 'text-text-muted border-transparent hover:text-neutral-900'
							)}
						>
							<Icon aria-hidden className="hidden size-3.5 @[26rem]:block" />
							{item}
						</button>
					);
				})}
			</div>
			<div
				id={id}
				ref={list}
				onScroll={({ currentTarget: box }) => {
					if (box.scrollHeight - box.scrollTop - box.clientHeight < 120)
						result.loadMore?.();
				}}
				role="listbox"
				aria-label="搜索结果"
				aria-busy={!!result.pending}
				className="no-scrollbar relative min-h-0 flex-1 overflow-y-auto
					overscroll-contain p-2"
			>
				{rows.map((row, i) => (
					<div key={row.key}>
						{filter === '全部' && row.section !== rows[i - 1]?.section && (
							<div
								role="presentation"
								className={cn(
									MENU_LABEL_CLASS,
									'flex h-8 items-center px-2.5 font-medium opacity-70'
								)}
							>
								{row.section}
							</div>
						)}
						<div
							role="option"
							id={id + '-' + i}
							aria-selected={i === active}
							title={
								row.key.startsWith('file:')
									? row.key.slice(5)
									: [row.label, row.excerpt, row.hint]
											.filter(Boolean)
											.join(' · ')
							}
							className={cn(
								MENU_ITEM_BASE_CLASS,
								'h-9 gap-2.5 rounded-[10px] px-2.5 text-neutral-800',
								row.excerpt && 'h-13',
								i === active && SURFACE_OVERLAY_SELECTED,
								i === active && 'text-neutral-950'
							)}
							onMouseMove={(e) => {
								if (i !== active && (e.movementX || e.movementY))
									setSelected(row.key);
							}}
							onMouseDown={(e) => e.preventDefault()}
							onClick={() => pick(row)}
						>
							<span
								aria-hidden
								className="flex size-4 shrink-0 items-center justify-center
									[&>svg]:size-4"
							>
								{row.icon}
							</span>
							<span
								className={cn(
									'min-w-0 truncate',
									row.section === '快捷操作' && 'font-medium',
									row.key.startsWith('file:') &&
										'max-w-[62%] text-left [direction:rtl]'
								)}
							>
								<bdi dir="auto">{row.label}</bdi>
								{row.excerpt && (
									<span className="text-text-muted block truncate text-xs">
										{row.excerpt}
									</span>
								)}
							</span>
							{row.shortcut && (
								<kbd
									className={cn(
										MENU_SHORTCUT_CLASS,
										SURFACE_OVERLAY_SELECTED,
										`hidden shrink-0 rounded-md px-1.5 [font-family:inherit]
										text-[11px] leading-[18px] tracking-normal
										@[26rem]:inline-block`
									)}
								>
									{row.shortcut}
								</kbd>
							)}
							{row.hint && (
								<span
									dir="rtl"
									className={cn(
										'text-text-muted min-w-0 truncate text-xs',
										row.key.startsWith('file:')
											? 'flex-1 text-left'
											: 'ml-auto max-w-[42%] shrink-0'
									)}
								>
									<bdi dir="auto">{row.hint}</bdi>
								</span>
							)}
						</div>
					</div>
				))}
				{result.pending && (
					<div aria-hidden className="space-y-4 p-3">
						{['w-2/5', 'w-3/5', 'w-1/3'].map((w) => (
							<Skeleton key={w} className={cn('h-4', w)} />
						))}
					</div>
				)}
				{!result.pending && (result.error || !rows.length) && (
					<div
						role="status"
						className="text-text-muted p-4 text-center text-sm"
					>
						{statusMessage()}
					</div>
				)}
			</div>
		</>
	);
}
