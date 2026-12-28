import { useId, useMemo, useRef, useState } from 'react';
import {
	BookOpen,
	Clock,
	Download,
	Eye,
	FileText,
	Folder,
	Plus,
	Search,
	Upload,
} from '@keyline-icons/react';
import { ReviewMemory } from './review';
import { Streamdown } from 'streamdown';
import { AnimatedHeight } from '@/components/ui/animated-height';
import { MemoryListFooter, PREVIEW_COUNT, revealClass } from './memory-list';
import { Button } from '@/components/ui/button';
import { ConfirmDialog } from '@/components/ui/confirm-dialog';
import { Input } from '@/components/ui/input';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { ScrollBody } from '@/components/ui/scroll-edges';
import { Tabs, TabsList, TabsTrigger, TabsContent } from '@/components/ui/tabs';
import { Textarea } from '@/components/ui/textarea';
import { TooltipSimple } from '@/components/ui/tooltip';
import { SettingsSection } from '@/features/settings/components';
import { DeleteButton } from '@/features/settings/components/delete-button';
import { FormDialog } from '@/features/settings/components/form-dialog';
import {
	EmptyState,
	Field,
	ItemRow,
	ItemIcon,
	PaneToolbar,
	ScopeTabs,
	SearchBox,
	Tag,
	matchQuery,
} from '../shared/index';
import {
	backupPages,
	restorePages,
	lockMemoryPage,
	deleteMemoryPage,
	memoryPageRevision,
	saveMemoryPage,
	type MemoryPage,
	type PageDraft,
} from '@/lib/agent-ipc/sessions';
import { timeAgo } from '@/lib/time';
import { toast } from '@/lib/toast';

type Props = {
	inactive?: boolean;
	workspace: string;
	pages: MemoryPage[];
	onChange: () => void;
};
type Kind = PageDraft['kind'];
const kinds = { note: 'Markdown', wiki: 'Wiki' };
function blank(kind: Kind, title = '', markdown = ''): MemoryPage {
	return {
		kind,
		title,
		markdown,
		id: 0,
		version: 0,
		updated: 0,
		previous: 0,
		sources: [],
		review_days: kind === 'wiki' ? 90 : 0,
		review_reason: null,
	};
}
function links(text: string) {
	return new Set(
		Array.from(text.matchAll(/\[\[([^\[\]\n]{1,80})\]\]/g), (m) =>
			m[1].trim()
		).filter(Boolean)
	);
}

function body(p: MemoryPage) {
	return [p.generated, p.markdown].filter(Boolean).join('\n\n');
}
function downloadFile(name: string, content: string, type: string) {
	const a = document.createElement('a');
	a.href = URL.createObjectURL(new Blob([content], { type }));
	a.download = name;
	document.body.append(a);
	a.click();
	a.remove();
	URL.revokeObjectURL(a.href);
}

export function Knowledge({ workspace, pages, onChange, inactive }: Props) {
	const [scope, setScope] = useState<Kind | 'due'>('note');
	const [query, setQuery] = useState('');
	const [selected, setSelected] = useState<MemoryPage | null>(null);
	const listId = useId();
	const [limit, setLimit] = useState(PREVIEW_COUNT);
	const backupFile = useRef<HTMLInputElement>(null);
	const [archive, setArchive] = useState<File | null>(null);
	const [busy, setBusy] = useState(false);
	async function transfer(file?: File) {
		setBusy(true);
		try {
			if (file) {
				if (file.size > 32 * 1024 * 1024) throw new Error('备份最大 32 MiB');
				const count = await restorePages(workspace, await file.text());
				toast.success(
					count ? '已恢复 ' + count + ' 篇，复核后生效' : '没有可新增的页面'
				);
				onChange();
			} else {
				downloadFile(
					'husk-knowledge.json',
					await backupPages(workspace),
					'application/json'
				);
			}
		} catch (e) {
			toast.error(file ? '恢复失败' : '备份失败', { description: String(e) });
		} finally {
			setBusy(false);
			setArchive(null);
		}
	}
	const file = useRef<HTMLInputElement>(null);
	const due = pages.filter((p) => p.review_reason);
	const kind = scope === 'due' ? 'wiki' : scope;
	const scoped = scope === 'due' ? due : pages.filter((p) => p.kind === scope);
	const visible = scoped.filter((p) =>
		matchQuery(query, p.title, body(p), ...p.sources)
	);
	const shown = visible.slice(0, limit);
	const searching = !!query.trim();
	const EmptyIcon = searching
		? Search
		: scope === 'due'
			? Clock
			: scope === 'wiki'
				? BookOpen
				: FileText;
	const actions =
		scope === 'due' ? null : (
			<>
				<Button
					className="h-7 gap-1.5 text-xs text-neutral-600"
					size="sm"
					variant="ghost"
					onClick={() => file.current?.click()}
				>
					<Upload className="h-3.5 w-3.5" aria-hidden="true" />
					导入 .md
				</Button>
				<Button
					className="h-7 gap-1.5 text-xs"
					size="sm"
					variant="outline"
					onClick={() => setSelected(blank(kind))}
				>
					<Plus className="h-3.5 w-3.5" aria-hidden="true" />
					新建 {kinds[kind]}
				</Button>
			</>
		);
	async function load(f: File) {
		try {
			if (f.size > 65536) throw new Error('单篇 Markdown 最大 64 KiB');
			const text = new TextDecoder('utf-8', { fatal: true }).decode(
				await f.arrayBuffer()
			);
			setSelected(blank(kind, f.name.replace(/\.(md|markdown)$/i, ''), text));
		} catch (e) {
			toast.error('导入失败', { description: String(e) });
		}
	}
	return (
		<SettingsSection
			title={
				<span className="flex h-7 items-center gap-2">
					知识库<Tag icon={<Folder className="h-2.5 w-2.5" />}>工作区</Tag>
				</span>
			}
			actions={
				<ScopeTabs
					value={scope}
					onChange={(s: Kind | 'due') => {
						setScope(s);
						setQuery('');
						setLimit(PREVIEW_COUNT);
					}}
					options={[
						{
							value: 'note',
							label: 'Markdown',
							count: pages.filter((p) => p.kind === 'note').length,
						},
						{
							value: 'wiki',
							label: 'Wiki',
							count: pages.filter((p) => p.kind === 'wiki').length,
						},
						{ value: 'due', label: '待复核', count: due.length },
					]}
				/>
			}
		>
			<input
				ref={file}
				hidden
				type="file"
				accept=".md,.markdown"
				aria-label="选择 Markdown 文件"
				onChange={(e) => {
					const f = e.target.files?.[0];
					e.target.value = '';
					if (f) void load(f);
				}}
			/>

			{scoped.length > 0 && (
				<PaneToolbar>
					<div className="min-w-0 flex-1">
						<div className="w-full sm:w-56">
							<SearchBox
								value={query}
								onChange={(v) => {
									setQuery(v);
									setLimit(PREVIEW_COUNT);
								}}
								placeholder="搜索标题、正文或来源"
							/>
						</div>
					</div>
					{actions}
				</PaneToolbar>
			)}
			<KvList className={inactive ? 'opacity-60' : undefined}>
				<AnimatedHeight>
					<KvListContent id={listId}>
						{shown.length ? (
							shown.map((p, i) => {
								const Icon = p.kind === 'wiki' ? BookOpen : FileText;
								return (
									<ItemRow
										key={p.id}
										className={revealClass(i)}
										icon={
											<ItemIcon
												className={
													p.kind === 'wiki'
														? 'text-violet-600 dark:text-violet-300'
														: 'text-sky-600 dark:text-sky-300'
												}
											>
												<Icon className="h-4 w-4" />
											</ItemIcon>
										}
										title={p.title}
										tags={
											p.review_reason ? (
												<Tag
													tone="warn"
													icon={<Clock className="h-2.5 w-2.5" />}
												>
													待复核
												</Tag>
											) : p.managed ? (
												<Tag>
													{p.managed.locked
														? '已锁定'
														: p.markdown
															? '自动 · 有批注'
															: '自动'}
												</Tag>
											) : undefined
										}
										description={
											p.review_reason ||
											[
												p.generated && p.kind === 'note'
													? p.generated.split('\n').at(-1)?.slice(0, 42)
													: timeAgo(p.updated) + '更新',
												p.sources.length ? p.sources.length + ' 个来源' : '',
												p.review_days ? p.review_days + ' 天复核' : '长期保留',
											]
												.filter(Boolean)
												.join(' · ')
										}
										actions={
											<TooltipSimple
												content={p.review_reason ? '复核' : '查看'}
											>
												<Button
													className="h-6 w-6"
													size="icon"
													variant="ghost"
													aria-label={'打开 ' + p.title}
													onClick={() => setSelected(p)}
												>
													<Eye className="h-3.5 w-3.5" aria-hidden="true" />
												</Button>
											</TooltipSimple>
										}
									/>
								);
							})
						) : (
							<EmptyState
								icon={<EmptyIcon className="h-4 w-4" />}
								title={
									searching
										? '没有匹配的页面'
										: scope === 'due'
											? '暂无待复核页面'
											: scope === 'wiki'
												? '暂无 Wiki 页面'
												: '暂无 Markdown 记忆'
								}
								description={
									searching
										? '换个关键词试试'
										: scope === 'due'
											? '到期或来源变更的页面会暂停召回，在这里等你复核'
											: scope === 'wiki'
												? '用 [[页面标题]] 关联笔记和页面，自动生成反向链接'
												: '记录项目约定和决策，相关片段会在对话中自动召回'
								}
								action={
									!searching &&
									actions && (
										<div className="flex items-center gap-1">{actions}</div>
									)
								}
							/>
						)}
					</KvListContent>
				</AnimatedHeight>
				<MemoryListFooter
					label="知识库页面"
					listId={listId}
					total={visible.length}
					visible={shown.length}
					onMore={() => setLimit((n) => n + PREVIEW_COUNT)}
					onCollapse={() => setLimit(PREVIEW_COUNT)}
				/>
			</KvList>
			<div className="flex justify-end gap-1">
				<Button
					size="sm"
					variant="ghost"
					className="h-7 gap-1.5 text-xs text-neutral-500"
					disabled={busy || !pages.length}
					onClick={() => void transfer()}
				>
					<Download className="h-3.5 w-3.5" aria-hidden="true" />
					备份知识库
				</Button>
				<Button
					size="sm"
					variant="ghost"
					className="h-7 gap-1.5 text-xs text-neutral-500"
					disabled={busy}
					onClick={() => backupFile.current?.click()}
				>
					<Upload className="h-3.5 w-3.5" aria-hidden="true" />
					从备份恢复
				</Button>
			</div>
			<input
				type="file"
				hidden
				ref={backupFile}
				accept=".json"
				aria-label="选择知识库备份"
				onChange={(e) => {
					setArchive(e.target.files?.[0] ?? null);
					e.target.value = '';
				}}
			/>
			<ConfirmDialog
				open={!!archive}
				onOpenChange={(v) => {
					if (!v) setArchive(null);
				}}
				title="恢复此工作区的知识库？"
				description="将导入页面和历史版本，包括备份后删除的页面。同名页面会跳过。自动内容将转为手写快照，复核后才参与召回。"
				confirmLabel="恢复页面"
				onConfirm={() => {
					if (archive) void transfer(archive);
				}}
			/>
			{selected && (
				<PageDialog
					key={selected.id + ':' + selected.title}
					head={selected}
					workspace={workspace}
					pages={pages}
					navigate={setSelected}
					onChange={() => {
						onChange();
						if (!selected.id) {
							setScope(selected.kind);
							setQuery('');
						}
						setSelected(null);
					}}
				/>
			)}
		</SettingsSection>
	);
}

function MarkdownBody({ text }: { text: string }) {
	return (
		<Streamdown
			mode="static"
			controls={false}
			skipHtml
			rehypePlugins={[]}
			components={{
				img: ({ alt }) => <span>{alt}</span>,
				a: ({ children }) => <span>{children}</span>,
			}}
			className="text-sm leading-relaxed [overflow-wrap:anywhere] select-text"
		>
			{text}
		</Streamdown>
	);
}

function PageDialog({
	head,
	workspace,
	pages,
	navigate,
	onChange,
}: Props & { head: MemoryPage; navigate: (p: MemoryPage | null) => void }) {
	const [page, setPage] = useState(head);
	const [edit, setEdit] = useState(!head.id);
	const [busy, setBusy] = useState(false);
	const [discard, setDiscard] = useState(false);
	const [error, setError] = useState('');
	const historical = page.version !== head.version;
	const outgoing = useMemo(
		() => (edit ? new Set<string>() : links(body(page))),
		[edit, page]
	);
	const incoming = useMemo(
		() =>
			edit
				? []
				: pages.filter(
						(p) => p.id !== head.id && links(body(p)).has(page.title)
					),
		[edit, pages, head.id, page.title]
	);
	const update = (patch: Partial<PageDraft>) =>
		setPage((p) => ({ ...p, ...patch }));
	const dirty = edit && (page !== head || (!head.id && !!page.markdown));
	async function run(task: () => Promise<void>) {
		setBusy(true);
		setError('');
		try {
			await task();
		} catch (e) {
			setError(String(e));
		} finally {
			setBusy(false);
		}
	}
	const save = () =>
		run(async () => {
			const { kind, title, markdown, review_days } = page;
			await saveMemoryPage(workspace, {
				kind,
				title,
				markdown,
				review_days,
				sources: page.sources.map((v) => v.trim()).filter(Boolean),
				id: head.id,
				version: head.version,
			});
			toast.success(historical ? '已恢复为新版本' : '已保存');
			onChange();
		});
	const link = (title: string) => {
		const target = pages.find((p) => p.title === title);
		return (
			<Button
				size="sm"
				variant="outline"
				key={title}
				className="max-w-full truncate"
				disabled={busy}
				onClick={() => navigate(target ?? blank('wiki', title))}
			>
				{target ? '' : '+ '}
				{title}
				{target?.review_reason ? ' · 待复核' : ''}
			</Button>
		);
	};
	const reason = page.review_reason;
	return (
		<>
			<FormDialog
				open
				width="lg"
				title={
					<span
						className="block max-w-[min(85vw,36rem)] truncate pr-5 text-left
							text-sm leading-5"
						title={head.title}
					>
						{head.id ? head.title : '新建 ' + kinds[page.kind]}
					</span>
				}
				busy={busy}
				onOpenChange={(open) => {
					if (!open && !busy) {
						if (dirty) setDiscard(true);
						else navigate(null);
					}
				}}
				disabled={
					edit &&
					((!page.managed && !page.markdown.trim()) ||
						!page.title.trim() ||
						!Number.isInteger(page.review_days) ||
						page.review_days < 0 ||
						page.review_days > 3650)
				}
				submitLabel={
					edit && page.managed
						? historical
							? '恢复批注'
							: '保存批注'
						: edit
							? historical
								? '恢复为新版本'
								: reason
									? '确认有效并保存'
									: '保存'
							: historical
								? '检查并恢复'
								: reason
									? '开始复核'
									: '编辑'
				}
				onSubmit={() => {
					if (edit) void save();
					else setEdit(true);
				}}
				secondary={
					<div className="flex flex-wrap items-center gap-1">
						{head.id > 0 && !edit && !historical && (
							<DeleteButton
								variant="text"
								busy={busy}
								label="删除"
								confirmTitle="删除页面和所有版本？"
								confirmDescription={
									page.managed
										? '此页面和所有版本将永久删除，不再自动生成。原始记忆仍可召回，如需遗忘请同时删除对应记忆。'
										: '此页面将停止召回，所有历史版本也会永久删除。'
								}
								onConfirm={() =>
									void run(async () => {
										await deleteMemoryPage(workspace, head.id, head.version);
										onChange();
									})
								}
							/>
						)}
						{head.managed && !historical && !edit && (
							<Button
								size="sm"
								variant="ghost"
								disabled={busy}
								onClick={() =>
									void run(async () => {
										await lockMemoryPage(
											workspace,
											head.id,
											head.version,
											!head.managed?.locked
										);
										onChange();
									})
								}
							>
								{head.managed.locked ? '解除锁定' : '锁定页面'}
							</Button>
						)}
						{body(page) && (
							<Button
								size="sm"
								variant="ghost"
								disabled={busy}
								onClick={() =>
									downloadFile(
										page.title.replace(/[\\/:*?"<>|]/g, '-') + '.md',
										body(page),
										'text/markdown;charset=utf-8'
									)
								}
							>
								导出 .md
							</Button>
						)}
						{!edit && page.previous > 0 && (
							<Button
								size="sm"
								variant="ghost"
								disabled={busy}
								onClick={() =>
									void run(async () =>
										setPage(
											await memoryPageRevision(
												workspace,
												head.id,
												page.previous
											)
										)
									)
								}
							>
								上一版
							</Button>
						)}
						{!edit && historical && (
							<Button
								size="sm"
								variant="ghost"
								disabled={busy}
								onClick={() => setPage(head)}
							>
								当前版
							</Button>
						)}
					</div>
				}
			>
				<ScrollBody
					key={String(edit) + page.version}
					className="max-h-[min(64dvh,calc(100dvh-12rem))] min-w-0
						overflow-hidden"
					contentClassName="space-y-3 py-3"
				>
					{reason && (
						<p className="text-xs text-amber-700 dark:text-amber-300">
							{reason} · 暂停召回
						</p>
					)}
					{page.managed && (
						<div className="space-y-2">
							<div
								className="flex flex-wrap items-center gap-0.5 text-xs
									text-neutral-500"
							>
								<span>
									{page.managed.locked ? '已锁定' : '自动整理'} ·{' '}
									{timeAgo(page.managed.verified)}核对 · 依据
								</span>
								{page.managed.references.map((r) =>
									edit || historical ? (
										<span key={r.id}>#{r.id}</span>
									) : (
										<ReviewMemory
											key={r.id}
											row={r}
											label={'#' + r.id}
											onChange={onChange}
										/>
									)
								)}
							</div>
							{page.generated && <MarkdownBody text={page.generated} />}
							{(edit || page.markdown) && (
								<div className="border-t pt-3 text-xs text-neutral-500">
									个人批注{historical ? ' · 仅恢复批注和复核设置' : ''}
								</div>
							)}
						</div>
					)}
					{edit ? (
						<fieldset disabled={busy} className="min-w-0 space-y-3">
							{!head.id && (
								<Field label="页面标题（保存后固定）">
									<Input
										aria-label="页面标题"
										maxLength={80}
										value={page.title}
										onChange={(e) => update({ title: e.target.value })}
									/>
								</Field>
							)}
							<Tabs defaultValue="write">
								<div className="flex items-center justify-between gap-3">
									<TabsList
										aria-label="编辑模式"
										className="h-7 rounded-full p-0.5"
									>
										<TabsTrigger
											value="write"
											className="rounded-full px-3 py-1 text-xs"
										>
											撰写
										</TabsTrigger>
										<TabsTrigger
											value="preview"
											className="rounded-full px-3 py-1 text-xs"
										>
											预览
										</TabsTrigger>
									</TabsList>
									<span className="text-xs text-neutral-500 tabular-nums">
										{Array.from(page.markdown).length} 字符
									</span>
								</div>
								<TabsContent value="write">
									<Textarea
										aria-label={page.managed ? '个人批注' : 'Markdown 正文'}
										rows={9}
										className="font-mono text-[13px] leading-5"
										placeholder="使用 [[页面标题]] 关联其他页面"
										value={page.markdown}
										onChange={(e) => update({ markdown: e.target.value })}
									/>
								</TabsContent>
								<TabsContent
									value="preview"
									className="min-h-48 rounded-xl border border-neutral-200 p-3"
								>
									{page.markdown.trim() ? (
										<MarkdownBody text={page.markdown} />
									) : (
										<EmptyState
											icon={<FileText className="h-4 w-4" />}
											title="暂无预览内容"
										/>
									)}
								</TabsContent>
							</Tabs>
							<div
								className="grid min-w-0 gap-3
									sm:grid-cols-[minmax(0,1fr)_10rem]"
							>
								<Field label="关联来源（可选）">
									<Textarea
										aria-label="关联来源"
										rows={2}
										placeholder="每行一个相对路径，如 src/main.rs"
										value={page.sources.join('\n')}
										onChange={(e) =>
											update({ sources: e.target.value.split('\n') })
										}
									/>
								</Field>
								<Field label="复核间隔（天）">
									<Input
										type="number"
										min={0}
										max={3650}
										aria-label="复核间隔"
										value={
											Number.isNaN(page.review_days) ? '' : page.review_days
										}
										onChange={(e) =>
											update({ review_days: e.target.valueAsNumber })
										}
									/>
									<span className="text-[11px] text-neutral-500">
										0 表示长期有效
									</span>
								</Field>
							</div>
							<p className="text-xs leading-5 text-neutral-500">
								到期或来源变更时暂停召回，原文和历史版本保留。
							</p>
						</fieldset>
					) : (
						<>
							<div className="text-xs text-neutral-500">
								{kinds[page.kind]} ·{' '}
								{new Date(page.updated * 1000).toLocaleString()}
								{page.review_days > 0
									? ' · 复核日期 ' +
										new Date(
											(page.updated + 86400 * page.review_days) * 1000
										).toLocaleDateString()
									: ' · 长期保留'}
							</div>
							<MarkdownBody text={page.markdown} />
							{page.sources.length > 0 && (
								<p className="text-xs break-all text-neutral-500 select-text">
									来源 · {page.sources.join('、')}
								</p>
							)}
							{outgoing.size > 0 && (
								<Field label="关联页面">
									<div className="flex flex-wrap gap-1">
										{[...outgoing].map(link)}
									</div>
								</Field>
							)}
							{incoming.length > 0 && (
								<Field label="反向链接">
									<div className="flex flex-wrap gap-1">
										{incoming.map((p) => link(p.title))}
									</div>
								</Field>
							)}
						</>
					)}
				</ScrollBody>
				{error && (
					<div role="alert" className="text-xs break-words text-red-600">
						{error}
					</div>
				)}
			</FormDialog>
			<ConfirmDialog
				open={discard}
				onOpenChange={setDiscard}
				title="放弃未保存的修改？"
				description="已保存的版本不会受影响。"
				confirmLabel="放弃修改"
				onConfirm={() => navigate(null)}
			/>
		</>
	);
}
