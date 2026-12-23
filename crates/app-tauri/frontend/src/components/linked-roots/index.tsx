import { useState } from 'react';
import {
	ArrowUp,
	Folder,
	FolderPlus,
	Monitor,
	X,
	Terminal,
	Globe,
	GitBranch,
	ChevronDown,
	RotateCcw,
} from '@keyline-icons/react';
import { useSshProjects } from '@/features/terminal/stores/ssh-projects';
import { toast } from '@/lib/toast';
import { useLinkedRoots } from '@/lib/linked-roots';
import { Button } from '@/components/ui/button';
import { ScrollBody } from '@/components/ui/scroll-edges';
import {
	DropdownMenu,
	DropdownMenuTrigger,
	DropdownMenuContent,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { TooltipSimple } from '@/components/ui/tooltip';
import { Skeleton } from '@/components/ui/skeleton';
import { TruncatedText } from '@/components/ui/truncated-text';
import { FormDialog } from '@/features/settings/components/form-dialog';
import {
	ItemIcon,
	ItemRow,
	Tag,
	SettingSelect,
} from '@/features/settings/components';
import {
	getWorkspaceSetup,
	openWorkspaceShare,
	type WorkspaceSelection,
	pickLinkDir,
	pickWorkspaceDir,
	pickWorkspaceDestination,
	prepareWorkspaceDir,
	type LinkedRoot,
	type LinkAccess,
	type WorkspaceLinkDraft,
	type WorkspaceSource,
} from '@/lib/agent-ipc/sessions';

export interface LinkTarget {
	root: string;
	returnFocus: HTMLElement | null;
}

function folderName(path: string) {
	return path.split(/[\\/]/).pop() || path;
}

export interface PrimaryDraft {
	selected: WorkspaceSelection;
	added: LinkedRoot[];
}

async function changePrimary(
	root: string,
	path: string,
	added: LinkedRoot[]
): Promise<PrimaryDraft> {
	const selected = await getWorkspaceSetup(path);
	const reserved = new Set([
		selected.path,
		...selected.links.map((link) => link.path),
	]);
	return {
		selected,
		added: [{ path: root, access: 'read' as const }, ...added].filter(
			(link) => !reserved.has(link.path)
		),
	};
}

function DirectoryList({
	onPrimary,
	rows,
	busy,
	onAdd,
	hideAdd,
	onAccess,
	onRemove,
	root,
}: {
	rows: LinkedRoot[];
	onPrimary?: (path: string) => void;
	busy: boolean;
	/** Only the creation draft edits the primary row and adds folders inline. */
	onAdd?: () => void;
	hideAdd?: boolean;
	onAccess: (path: string, access: LinkAccess) => void;
	onRemove: (path: string) => void;
	root: string;
}) {
	const draft = !!onAdd;
	const folders = [{ path: root, access: null }, ...rows];
	return (
		<KvList className={draft ? undefined : 'rounded-xl'}>
			<ScrollBody
				className={
					draft ? 'max-h-[36vh]' : 'max-h-[min(50vh,calc(100dvh-12rem))]'
				}
			>
				<KvListContent
					role="list"
					aria-label="工作区目录"
					className={draft ? 'divide-neutral-200' : undefined}
				>
					{folders.map(({ path, access }) => {
						const primary = path === root;
						const label = !draft
							? '取消关联'
							: primary && rows.length
								? '移除主目录及列表中的关联目录'
								: '移除 ' + path;
						const controls = (
							<>
								{!primary && access && onPrimary && (
									<TooltipSimple content={draft ? null : '设为主目录'}>
										<Button
											disabled={busy}
											variant="ghost"
											size={draft ? 'sm' : 'icon-sm'}
											className={
												draft
													? 'shrink-0 px-1.5 text-neutral-600'
													: 'text-neutral-500 dark:text-neutral-600'
											}
											aria-label={'将 ' + path + ' 设为主目录'}
											onClick={() => onPrimary(path)}
										>
											{draft ? '设为主目录' : <ArrowUp className="size-3.5" />}
										</Button>
									</TooltipSimple>
								)}
								{primary ? (
									draft &&
									rows.length > 0 && (
										<span className="text-xs text-neutral-500">主目录</span>
									)
								) : access === null ? (
									draft ? (
										<span className="text-xs text-neutral-500">已失效</span>
									) : (
										<Tag tone="warn">已失效</Tag>
									)
								) : (
									<SettingSelect
										ariaLabel={path + ' 的权限'}
										triggerClassName={
											draft
												? 'min-w-20 shrink-0'
												: 'mx-1 h-7 min-w-16 shrink-0 gap-1 rounded-lg px-2'
										}
										disabled={busy}
										value={access}
										onChange={(v) => onAccess(path, v as LinkAccess)}
										options={[
											{ value: 'read', label: '只读' },
											{ value: 'readwrite', label: '读写' },
										]}
									/>
								)}
								<Button
									size="icon-sm"
									variant="ghost"
									className="text-neutral-500 dark:text-neutral-600"
									disabled={busy}
									aria-label={label}
									title={label}
									onClick={() => onRemove(path)}
								>
									<X />
								</Button>
							</>
						);
						if (draft)
							return (
								<div
									role="listitem"
									key={path}
									className="flex min-h-12 min-w-0 items-center gap-2 pl-3 pr-2"
								>
									<Folder className="size-4 shrink-0 text-neutral-500" />
									<TooltipSimple content={path} side="top">
										<span className="min-w-0 flex-1 truncate text-sm">
											{folderName(path)}
										</span>
									</TooltipSimple>
									{controls}
								</div>
							);
						return (
							<ItemRow
								key={path}
								role="listitem"
								className="items-center gap-2.5 px-3 py-3"
								icon={
									<ItemIcon className="mt-0 dark:text-neutral-600">
										<Folder className="size-4" />
									</ItemIcon>
								}
								title={folderName(path)}
								tags={
									primary ? (
										<Tag className="dark:text-neutral-600">主目录</Tag>
									) : undefined
								}
								description={
									<TruncatedText
										text={path}
										className="block truncate dark:text-neutral-600"
										side="top"
									/>
								}
								actions={primary ? undefined : controls}
							/>
						);
					})}
				</KvListContent>
			</ScrollBody>
			{onAdd && !hideAdd && (
				<Button
					variant="ghost"
					className="h-11 w-full justify-start rounded-none border-t
						border-neutral-200 px-3"
					disabled={busy}
					onClick={onAdd}
				>
					<FolderPlus className="text-neutral-500" />
					添加文件夹
				</Button>
			)}
		</KvList>
	);
}

export function LinkedRootsDialog({
	onPrimary,
	target,
	onClose,
}: {
	target: LinkTarget;
	onPrimary?: (draft: PrimaryDraft) => void;
	onClose: () => void;
}) {
	const links = useLinkedRoots(target.root);
	const [switching, setSwitching] = useState(false);
	const promote = async (path: string) => {
		setSwitching(true);
		try {
			const draft = await changePrimary(target.root, path, []);
			onClose();
			onPrimary?.(draft);
		} catch (error) {
			toast.error(String(error));
		} finally {
			setSwitching(false);
		}
	};
	return (
		<FormDialog
			open
			compact
			title={<span className="block text-left text-base">关联工作区</span>}
			secondary={
				!links.loading &&
				links.ready && (
					<Button
						size="sm"
						variant="outline"
						className="mr-auto"
						disabled={switching || links.busy}
						onClick={() => void links.pickAndAdd('readwrite')}
					>
						<FolderPlus className="size-3.5" />
						添加目录
					</Button>
				)
			}
			returnFocus={target.returnFocus}
			onOpenChange={(open) => {
				if (!open && !switching) onClose();
			}}
			submitLabel="完成"
			disabled={links.busy || switching}
			onSubmit={onClose}
		>
			<p
				className="text-xs leading-relaxed text-neutral-500
					dark:text-neutral-600"
			>
				新添加的目录默认可读写，可单独设为只读。
			</p>
			{links.failed && (
				<div role="alert" className="flex items-center justify-between text-xs">
					关联目录读取失败
					<Button
						variant="outline"
						size="sm"
						className="h-7 gap-1.5 text-xs"
						onClick={() => void links.reload()}
					>
						<RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
						重试
					</Button>
				</div>
			)}
			{links.loading ? (
				<div role="status" aria-label="正在读取关联目录">
					<Skeleton className="h-16 w-full rounded-xl" />
				</div>
			) : (
				<DirectoryList
					rows={links.all}
					onPrimary={onPrimary ? promote : undefined}
					busy={switching || links.busy || !links.ready}
					root={target.root}
					onAccess={links.setAccess}
					onRemove={links.remove}
				/>
			)}
		</FormDialog>
	);
}

const sources = {
	local: {
		label: '此电脑',
		icon: Monitor,
		prefix: '在',
		suffix: '上添加文件夹',
	},
	remote: {
		label: '网络共享',
		icon: Globe,
		prefix: '从',
		suffix: '添加文件夹',
	},
	ssh: {
		label: 'SSH',
		icon: Terminal,
		prefix: '通过 ',
		suffix: ' 连接远程文件夹',
	},
	git: {
		label: 'Git',
		icon: GitBranch,
		prefix: '从 ',
		suffix: ' 仓库克隆到本地',
	},
} satisfies Record<
	WorkspaceSource,
	{ label: string; icon: typeof Monitor; prefix: string; suffix: string }
>;

function SourceMenu({
	source,
	onChange,
	disabled,
	compact,
}: {
	source: WorkspaceSource;
	onChange: (value: WorkspaceSource) => void;
	disabled: boolean;
	compact: boolean;
}) {
	const { label, icon: Icon, prefix, suffix } = sources[source];
	return (
		<DropdownMenu>
			<DropdownMenuTrigger asChild>
				<Button
					variant="ghost"
					size="sm"
					disabled={disabled}
					aria-label={'工作区来源：' + prefix + label + suffix}
					className={
						compact
							? 'h-6 gap-1.5 px-1 text-neutral-500'
							: 'h-7 gap-1 px-2 text-sm font-normal text-neutral-500'
					}
				>
					{compact && <Icon className="size-3.5" />}
					<span>
						{prefix}
						<span className="font-medium text-neutral-900">{label}</span>
						{suffix}
					</span>
					<ChevronDown className="size-3.5" />
				</Button>
			</DropdownMenuTrigger>
			<DropdownMenuContent
				align={compact ? 'end' : 'center'}
				className="min-w-40"
			>
				<DropdownMenuRadioGroup
					value={source}
					onValueChange={(value) => onChange(value as WorkspaceSource)}
				>
					{Object.entries(sources).map(
						([value, { label, icon: SourceIcon }]) => (
							<DropdownMenuRadioItem
								key={value}
								value={value}
								className="gap-2 pl-7 text-xs font-medium"
							>
								<SourceIcon
									className="size-3.5 text-neutral-500"
									aria-hidden="true"
								/>
								{label}
							</DropdownMenuRadioItem>
						)
					)}
				</DropdownMenuRadioGroup>
			</DropdownMenuContent>
		</DropdownMenu>
	);
}

function SourceModes<T extends string>({
	value,
	options,
	disabled,
	onChange,
}: {
	value: T;
	options: readonly (readonly [T, string])[];
	disabled: boolean;
	onChange: (mode: T) => void;
}) {
	return (
		<div className="flex gap-1 rounded-xl bg-neutral-100 p-1">
			{options.map(([mode, label]) => (
				<Button
					key={mode}
					variant={value === mode ? 'outline' : 'ghost'}
					size="sm"
					aria-pressed={value === mode}
					disabled={disabled}
					onClick={() => onChange(mode)}
				>
					{label}
				</Button>
			))}
		</div>
	);
}

export function CreateWorkspaceDialog({
	initial,
	onClose,
	onCreate,
}: {
	onClose: () => void;
	initial?: PrimaryDraft;
	onCreate: (root: string, links: WorkspaceLinkDraft) => Promise<void>;
}) {
	const [source, setSource] = useState<WorkspaceSource>('local');
	const [remoteMode, setRemoteMode] = useState<'server' | 'mounted'>('server');
	const [share, setShare] = useState('');
	const [sshMode, setSshMode] = useState<'terminal' | 'mount'>('terminal');

	const [destinations, setDestinations] = useState({ git: '', ssh: '' });
	const [preparing, setPreparing] = useState(false);
	const [addresses, setAddresses] = useState({ git: '', ssh: '' });
	const needsAddress = source === 'git' || source === 'ssh';
	const destination = needsAddress ? destinations[source] : '';
	const address = needsAddress ? addresses[source] : '';
	const [name, setName] = useState<string>();
	const [savedName, setSavedName] = useState(initial?.selected.name ?? '');
	const [root, setRoot] = useState(initial?.selected.path ?? '');
	const remoteShell = source === 'ssh' && !root && sshMode === 'terminal';
	const [before, setBefore] = useState<LinkedRoot[]>(
		initial?.selected.links ?? []
	);
	const [rows, setRows] = useState<LinkedRoot[]>(
		initial ? [...initial.selected.links, ...initial.added] : []
	);
	const [busy, setBusy] = useState(false);
	const run = async (fn: () => Promise<void>) => {
		if (busy) return;
		setBusy(true);
		try {
			await fn();
		} catch (e) {
			toast.error(String(e));
		} finally {
			setBusy(false);
		}
	};
	const promote = (path: string) =>
		run(async () => {
			const saved = new Set(before.map((r) => r.path));
			const { selected, added } = await changePrimary(
				root,
				path,
				rows.filter((r) => !saved.has(r.path))
			);
			setRoot(selected.path);
			setBefore(selected.links);
			setRows([...selected.links, ...added]);
			setSavedName(selected.name ?? '');
		});
	const connect = () => {
		const target = address.trim();
		if (
			!/^(?:[a-zA-Z0-9_.][a-zA-Z0-9_.-]*@)?[a-zA-Z0-9_.][a-zA-Z0-9_.-]*:\/[^\r\n]*$/.test(
				target
			)
		) {
			toast.error('请输入 user@host:/path 格式的 SSH 地址');
			return;
		}
		useSshProjects.getState().open({
			address: target,
			name: name?.trim() || folderName(target) || target,
		});
		onClose();
	};
	const remove = (path: string) => {
		if (path !== root) {
			setRows(rows.filter((r) => r.path !== path));
			return;
		}
		// Grants belong to this root. Never promote a read-only link to primary.
		setRoot('');
		setSavedName('');
		setBefore([]);
		setRows([]);
	};
	const duplicate = (path: string) => {
		if (path !== root && !rows.some((r) => r.path === path)) return false;
		toast.error('目录已在工作区中');
		return true;
	};
	const chooseDestination = () =>
		run(async () => {
			if (!needsAddress) return;
			const path = await pickWorkspaceDestination(source);
			if (path && (source === 'git' || !duplicate(path)))
				setDestinations({ ...destinations, [source]: path });
		});
	const add = () =>
		run(async () => {
			if (root && source === 'local') {
				const path = await pickLinkDir();
				if (path && !duplicate(path))
					setRows([...rows, { path, access: 'readwrite' }]);
				return;
			}
			const pick = async () => {
				if (!needsAddress) return pickWorkspaceDir(source);
				if (
					!destination ||
					!address.trim() ||
					(source === 'ssh' && duplicate(destination))
				)
					return null;
				setPreparing(true);
				try {
					return await prepareWorkspaceDir(source, address, destination);
				} finally {
					setPreparing(false);
				}
			};
			const picked = await pick();
			if (!picked || duplicate(picked.path)) return;
			if (!root) {
				setRoot(picked.path);
				setSavedName(picked.name ?? '');
				setBefore(picked.links);
				setRows(picked.links);
			} else {
				setRows([...rows, { path: picked.path, access: 'readwrite' }]);
			}
			if (needsAddress) {
				setAddresses({ ...addresses, [source]: '' });
				setDestinations({ ...destinations, [source]: '' });
				setSource('local');
			}
		});
	const menu = (
		<SourceMenu
			source={source}
			disabled={busy}
			compact={!!root}
			onChange={setSource}
		/>
	);
	const repo = addresses.git
		.trim()
		.split(/[?#]/)[0]
		.replace(/\/+$/, '')
		.split(/[/:]/)
		.pop()
		?.replace(/\.git$/, '');
	const controls =
		source === 'remote' ? (
			<>
				<SourceModes
					value={remoteMode}
					options={[
						['server', '连接服务器'],
						['mounted', '已挂载'],
					]}
					disabled={busy}
					onChange={setRemoteMode}
				/>
				{remoteMode === 'server' ? (
					<>
						<Input
							aria-label="SMB 共享地址"
							placeholder="smb://nas/projects"
							disabled={busy}
							value={share}
							onChange={(e) => setShare(e.target.value)}
						/>
						<Button
							variant="secondary"
							size="sm"
							disabled={busy || !share.trim()}
							onClick={() =>
								void run(async () => {
									await openWorkspaceShare(share);
									setRemoteMode('mounted');
									toast.info('在系统中完成连接后，请选择共享文件夹');
								})
							}
						>
							<Globe />
							在系统中连接
						</Button>
					</>
				) : (
					<Button variant="secondary" size="sm" disabled={busy} onClick={add}>
						<FolderPlus />
						选择已挂载的文件夹
					</Button>
				)}
			</>
		) : needsAddress ? (
			<>
				{source === 'ssh' && !root && (
					<SourceModes
						value={sshMode}
						options={[
							['terminal', '远程终端'],
							['mount', '挂载到本地'],
						]}
						disabled={busy}
						onChange={setSshMode}
					/>
				)}
				<Input
					aria-label={source === 'git' ? 'Git 仓库地址' : 'SSH 目录地址'}
					placeholder={
						source === 'git' ? 'https://host/team/repo.git' : 'user@host:/path'
					}
					disabled={busy}
					value={address}
					onChange={(e) =>
						setAddresses({ ...addresses, [source]: e.target.value })
					}
				/>
				{!remoteShell && (
					<>
						<div className="flex w-full min-w-0 flex-col gap-1.5">
							<span className="text-xs font-medium text-neutral-700">
								{source === 'git' ? '本地父目录' : '本地挂载位置'}
							</span>
							<Button
								variant="outline"
								disabled={busy}
								onClick={chooseDestination}
								className="h-auto min-h-9 w-full justify-start rounded-xl py-2
									text-xs"
							>
								<Folder className="text-neutral-500" />
								{destination ? (
									<>
										<span
											className="min-w-0 flex-1 whitespace-normal break-all
												text-left"
										>
											{destination}
											{source === 'git' && repo && (
												<span className="text-neutral-500">
													{destination.endsWith('/') ||
													destination.endsWith('\\')
														? ''
														: destination.includes('\\')
															? '\\'
															: '/'}
													{repo}
												</span>
											)}
										</span>
										<span className="text-neutral-500">更改</span>
									</>
								) : (
									<span className="text-neutral-500">
										{source === 'git' ? '选择本地父目录' : '选择本地空文件夹'}
									</span>
								)}
							</Button>
						</div>
						<Button
							variant="secondary"
							size="sm"
							disabled={busy || !destination || !address.trim()}
							onClick={add}
						>
							{source === 'git'
								? preparing
									? '正在克隆…'
									: '克隆并添加'
								: preparing
									? '正在挂载…'
									: '挂载并添加'}
						</Button>
					</>
				)}
			</>
		) : (
			<Button variant="secondary" size="sm" disabled={busy} onClick={add}>
				<FolderPlus />
				添加
			</Button>
		);
	return (
		<FormDialog
			open
			title={initial ? '设置主目录' : '创建项目'}
			onOpenChange={(open) => {
				if (!open && !busy) onClose();
			}}
			submitLabel={
				remoteShell ? '连接远程终端' : initial ? '确认并切换' : '创建'
			}
			disabled={busy || (remoteShell ? !address.trim() : !root)}
			onSubmit={() =>
				remoteShell
					? connect()
					: void run(() =>
							onCreate(root, {
								before,
								after: rows,
								...(name !== undefined ? { name: name.trim() } : {}),
							})
						)
			}
			secondary={
				<Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
					取消
				</Button>
			}
		>
			<div className="relative">
				<span
					className="pointer-events-none absolute inset-y-px left-px flex w-10
						items-center justify-center border-r border-neutral-200"
				>
					<Folder className="size-4" />
				</span>
				<Input
					className="h-10 pl-[52px]"
					aria-label="项目名称"
					placeholder={root ? folderName(root) : '项目名称'}
					value={name ?? savedName}
					onChange={(e) => setName(e.target.value)}
					disabled={busy}
				/>
			</div>
			{initial && (
				<p className="text-xs text-neutral-600">
					原项目和会话保留在原目录。确认后打开新主目录，并保存下方关联。
				</p>
			)}
			<ScrollBody
				className="max-h-[calc(100dvh-12rem)] min-w-0"
				contentClassName="flex flex-col gap-2"
				role="region"
				aria-label="工作区"
			>
				<div className="flex items-center justify-between">
					<span className="text-sm font-medium">工作区</span>
					{root && menu}
				</div>
				{root ? (
					<>
						<DirectoryList
							root={root}
							onPrimary={promote}
							rows={rows}
							busy={busy}
							onAdd={add}
							hideAdd={source !== 'local'}
							onAccess={(path, access) =>
								setRows(
									rows.map((r) => (r.path === path ? { ...r, access } : r))
								)
							}
							onRemove={remove}
						/>
						{source !== 'local' && (
							<div className="flex flex-col items-center gap-2">{controls}</div>
						)}
					</>
				) : (
					<KvList
						className="flex min-h-28 flex-col items-center justify-center gap-2
							p-4"
					>
						{menu}
						{controls}
					</KvList>
				)}
			</ScrollBody>
		</FormDialog>
	);
}
