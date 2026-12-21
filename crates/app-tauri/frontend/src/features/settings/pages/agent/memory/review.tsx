import { useState, useRef, type ReactNode } from 'react';
import { toast } from '@/lib/toast';
import {
	FileText,
	Clock,
	ChevronRight,
	Eye,
	CircleAlert,
} from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { ScrollBody } from '@/components/ui/scroll-edges';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import {
	Collapsible,
	CollapsibleContent,
	CollapsibleTrigger,
} from '@/components/ui/collapsible';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { FormDialog } from '@/features/settings/components/form-dialog';
import { DeleteButton } from '@/features/settings/components/delete-button';
import { Tag, Field, ItemIcon } from '../shared';
import {
	type MemoryRevision,
	correctMemory,
	explainMemory,
	reviewMemory,
	type FactRow,
	type MemoryBasis,
	type MemoryDecision,
	type MemoryExplanation,
	type MemoryLayer,
	type MemoryState,
} from '@/lib/agent-ipc/sessions';

export const stateLabel: Record<MemoryState, string> = {
	candidate: '待确认',
	tentative: '待核实线索',
	active: '已生效',
	stale: '待复核',
	disputed: '有冲突',
	superseded: '已替代',
	archived: '已归档',
	retracted: '已撤回',
};
export const layerLabel: Record<MemoryLayer, string> = {
	fact: '事实',
	preference: '偏好',
	procedure: '流程',
	assessment: '知识缺口',
	evidence: '证据',
	episode: '经历',
};
const basis: Record<MemoryBasis, string> = {
	user: '用户提供',
	observed: '实际观察',
	inferred: '推断',
	legacy: '旧版导入',
	unknown: '来源未知',
};
function date(at: number) {
	return new Date(at * 1000).toLocaleString('zh-CN', {
		year: 'numeric',
		month: '2-digit',
		day: '2-digit',
		hour: '2-digit',
		minute: '2-digit',
		hour12: false,
	});
}

export function MemoryStatus({ state }: { state: MemoryState }) {
	const tone =
		state === 'active'
			? 'success'
			: state === 'disputed'
				? 'danger'
				: state === 'stale' || state === 'candidate'
					? 'warn'
					: 'neutral';
	return <Tag tone={tone}>{stateLabel[state]}</Tag>;
}

const reasons: Record<string, string> = {
	'legacy import': '从旧版记忆库导入',
	'user confirmation': '用户确认',
	'user replacement': '用户采纳',
	'explicit note': '用户添加',
	'requires confirmation': '等待用户确认',
	'verification due': '已到复核时间',
	'source changed': '来源已变化',
	'file digest changed or unavailable': '来源文件已变化或无法读取',
	'failed workflow validation': '流程验证失败',
	'checked assertion': '已核实事实',
	observed: '记录观察结果',
	archived: '已归档',
	retracted: '用户撤回',
	maintenance: '自动归档',
};
function revisionReason(reason: string) {
	return (
		reasons[reason] ??
		reason
			.replace(/^correction of #/, '更正记录 #')
			.replace(/^corrected by #/, '已由此记录更正 #')
			.replace(/^unchanged portion of #/, '沿用原记录 #')
			.replace(/^superseded by /, '已被替代 #')
	);
}

function sourceName(n: MemoryRevision) {
	if (n.layer === 'episode' && n.subject === 'turn') return '回合摘要';
	if (n.layer === 'episode' && n.subject === 'workflow') return '工具调用记录';
	if (n.basis === 'legacy')
		return n.subject === 'persona' ? '旧版偏好' : '旧版记忆库';
	const names: Record<string, string> = {
		turn: '对话原文',
		proposal: '模型建议',
		confirmation: '用户确认',
		correction: '用户更正',
		note: '用户添加',
		'user request': '用户原话',
		'tool sequence': '工具调用',
	};
	return (
		(n.layer === 'evidence' && names[n.predicate]) ||
		n.subject ||
		layerLabel[n.layer]
	);
}

function SourceText({ item }: { item: MemoryRevision }) {
	if (item.layer === 'evidence' && item.predicate === 'turn') {
		try {
			const turn = JSON.parse(item.value);
			const fields = [
				['用户请求', turn.task],
				['助手回复', turn.reply],
				['补充说明', turn.steered_with],
				['纠正内容', turn.correction],
				['涉及文件', Array.isArray(turn.files) ? turn.files.join('、') : null],
			].filter(([, v]) => typeof v === 'string' && v);
			if (fields.length)
				return (
					<>
						{fields.map(([k, v]) => (
							<div key={k}>
								<div className="mb-1 text-neutral-500 dark:text-neutral-600">
									{k}
								</div>
								{v}
							</div>
						))}
					</>
				);
		} catch {
			/* Older records may be plain text. */
		}
	}
	return <>{item.value}</>;
}

function Disclosure({
	icon,
	title,
	meta,
	children,
}: {
	icon: ReactNode;
	title: string;
	meta: string;
	children: ReactNode;
}) {
	return (
		<Collapsible>
			<CollapsibleTrigger
				className="group flex w-full cursor-pointer items-center gap-2.5 px-3
					py-2.5 text-left
					hover:bg-[color-mix(in_srgb,var(--husk-n50)_40%,transparent)]
					focus-visible:outline-offset-[-2px]"
			>
				<ItemIcon className="mt-0 h-7 w-7 dark:text-neutral-600">
					{icon}
				</ItemIcon>
				<span className="shrink-0 text-xs font-medium text-neutral-800">
					{title}
				</span>
				<span
					className="ml-auto truncate text-xs text-neutral-500
						dark:text-neutral-600"
				>
					{meta}
				</span>
				<ChevronRight
					className="size-3.5 shrink-0 text-neutral-400 transition-transform
						group-data-[state=open]:rotate-90 motion-reduce:transition-none
						dark:text-neutral-600"
				/>
			</CollapsibleTrigger>
			<CollapsibleContent>
				<div
					className="mx-3 divide-y divide-neutral-100 border-t
						border-neutral-100 text-xs text-neutral-700"
				>
					{children}
				</div>
			</CollapsibleContent>
		</Collapsible>
	);
}

function Records({ details }: { details: MemoryExplanation }) {
	const { current, inputs, history } = details;
	return (
		<KvList className="rounded-xl">
			<KvListContent>
				{inputs.length > 0 && (
					<Disclosure
						icon={<FileText className="size-3.5" />}
						title="记忆来源"
						meta={
							inputs.length === 1
								? sourceName(inputs[0])
								: inputs.length + ' 条关联记录'
						}
					>
						{inputs.map((n) => (
							<div key={n.id} className="space-y-2 py-3">
								<div
									className="flex flex-wrap items-center gap-1.5 text-[11px]
										text-neutral-500 dark:text-neutral-600"
								>
									{current.contradicts.includes(n.id) && (
										<Tag tone="danger">冲突记录</Tag>
									)}
									<span className="break-all">
										{sourceName(n)} · #{n.id}
									</span>
									{n.recorded_at && (
										<span className="ml-auto">{date(n.recorded_at)}</span>
									)}
								</div>
								<div
									className="space-y-2 leading-relaxed [overflow-wrap:anywhere]
										whitespace-pre-wrap select-text"
								>
									<SourceText item={n} />
								</div>
							</div>
						))}
					</Disclosure>
				)}
				<Disclosure
					icon={<Clock className="size-3.5" />}
					title="版本记录"
					meta={history.length + ' 个版本'}
				>
					{history
						.slice()
						.reverse()
						.map((n) => (
							<div
								key={n.tx}
								className="flex flex-wrap items-center gap-2 py-2.5"
							>
								<Tag mono>#{n.tx}</Tag>
								<MemoryStatus state={n.state} />
								<span className="break-all">
									{revisionReason(n.reason) || stateLabel[n.state]}
								</span>
								{n.recorded_at && (
									<span
										className="ml-auto text-[11px] text-neutral-500
											dark:text-neutral-600"
									>
										{date(n.recorded_at)}
									</span>
								)}
							</div>
						))}
				</Disclosure>
			</KvListContent>
		</KvList>
	);
}

function Overview({ details }: { details: MemoryExplanation }) {
	const { current: n, assessment } = details;
	const message =
		n.state === 'candidate' && n.basis === 'legacy'
			? '这条旧版记忆缺少原始依据，确认后才会用于回答。'
			: n.state === 'disputed'
				? '采纳此值后，同一条件下的其他值将失效。'
				: assessment?.next;
	const times = [
		['生效', n.valid_from === n.recorded_at ? null : n.valid_from],
		['截止', n.valid_until],
		[
			'验证',
			n.verified_at === n.recorded_at || n.verified_at === n.valid_from
				? null
				: n.verified_at,
		],
	] as const;
	return (
		<>
			<div className="space-y-2">
				{n.subject && (
					<div
						className="text-xs break-all text-neutral-500 dark:text-neutral-600"
					>
						{n.subject} · {n.predicate}
					</div>
				)}
				<p
					className="text-sm leading-relaxed [overflow-wrap:anywhere]
						whitespace-pre-wrap text-neutral-900 select-text"
				>
					{n.value}
				</p>
				<div
					className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs
						text-neutral-500 dark:text-neutral-600"
				>
					<MemoryStatus state={n.state} />
					<span>{basis[n.basis]}</span>
					{n.recorded_at && <span>记录于 {date(n.recorded_at)}</span>}
				</div>
				{times.some(([, t]) => t != null) && (
					<div
						className="flex flex-wrap gap-x-3 gap-y-1 text-[11px]
							text-neutral-500 dark:text-neutral-600"
					>
						{times.map(([label, t]) =>
							t == null ? null : (
								<span key={label}>
									{label}于 {date(t)}
								</span>
							)
						)}
					</div>
				)}
				{Object.entries(n.conditions).map(([k, v]) => (
					<p
						className="text-xs break-all text-neutral-500 dark:text-neutral-600"
						key={k}
					>
						{k} · {v}
					</p>
				))}
				{message && (
					<div
						className="flex items-start gap-1.5 text-xs leading-relaxed
							text-neutral-500 dark:text-neutral-600"
					>
						<CircleAlert className="mt-0.5 size-3.5 shrink-0" />
						<span>
							{message}
							{!!assessment?.missing.length &&
								' 需验证的依赖 #' + assessment.missing.join('、#')}
						</span>
					</div>
				)}
			</div>
			<Records details={details} />
		</>
	);
}

export function ReviewMemory({
	row,
	label,
	onChange,
}: {
	row: Pick<FactRow, 'id'>;
	label?: string;
	onChange: () => void;
}) {
	const [details, setDetails] = useState<MemoryExplanation | null>(null);
	const [busy, setBusy] = useState(false);
	const [edit, setEdit] = useState(false);
	const [value, setValue] = useState('');
	const [effective, setEffective] = useState('');
	const current = details?.current;
	const load = async () => {
		setBusy(true);
		try {
			const data = await explainMemory(row.id);
			setValue(data.current.value);
			setEdit(false);
			setEffective('');
			setDetails(data);
		} catch (e) {
			toast.error('无法读取记忆', { description: String(e) });
		} finally {
			setBusy(false);
		}
	};
	const apply = async (action: MemoryDecision | 'correct') => {
		if (!current || !details) return;
		setBusy(true);
		try {
			if (action === 'correct') {
				const timestamp = effective
					? Math.floor(new Date(effective).getTime() / 1000)
					: undefined;
				await correctMemory(
					row.id,
					String(current.tx),
					value.trim(),
					timestamp
				);
			} else {
				await reviewMemory(row.id, String(current.tx), action, details.view);
			}
			setDetails(null);
			toast.success('记忆已更新');
			onChange();
		} catch (e) {
			setDetails(null);
			toast.error('更新失败，请重新查看记录', { description: String(e) });
			onChange();
		} finally {
			setBusy(false);
		}
	};
	const trigger = useRef<HTMLButtonElement>(null);
	const closed =
		current?.state === 'superseded' || current?.state === 'retracted';
	const canCorrect =
		current?.layer === 'fact' && current.state !== 'archived' && !closed;
	const confirm = !closed && current?.state !== 'active';
	const startEdit = () => {
		setValue(current?.value ?? '');
		setEffective('');
		setEdit(true);
	};
	return (
		<>
			<Button
				ref={trigger}
				variant="ghost"
				size={label ? 'sm' : 'icon'}
				className={label ? 'h-5 px-1 text-xs' : 'h-6 w-6'}
				disabled={busy}
				aria-label={label ? '查看依据 ' + label : '查看'}
				title="查看记忆详情"
				aria-haspopup="dialog"
				onClick={() => void load()}
			>
				{label ?? <Eye className="size-3.5" />}
			</Button>
			{details && current && (
				<FormDialog
					open
					compact
					title={
						<span className="flex items-center gap-2 pr-6 text-base">
							{edit ? '更正记忆' : '记忆详情'}
							<Tag className="dark:text-neutral-600">
								{layerLabel[current.layer]}
							</Tag>
						</span>
					}
					onOpenChange={(open) => {
						if (!open && !busy) setDetails(null);
					}}
					returnFocus={trigger.current}
					busy={busy}
					disabled={edit && (!value.trim() || value.trim() === current.value)}
					secondary={
						edit ? (
							<Button
								size="sm"
								variant="ghost"
								disabled={busy}
								onClick={() => setEdit(false)}
							>
								取消
							</Button>
						) : closed ? undefined : (
							<div className="flex flex-1 items-center gap-1">
								<DeleteButton
									variant="text"
									label="撤回"
									confirmTitle="撤回记忆"
									confirmDescription="撤回后，这条记忆将不再用于回答，版本记录仍会保留。"
									confirmLabel="撤回"
									busy={busy}
									onConfirm={() => void apply('retract')}
								/>
								{current.state === 'active' && (
									<Button
										variant="ghost"
										size="sm"
										disabled={busy}
										onClick={() => void apply('archive')}
									>
										归档
									</Button>
								)}
								{canCorrect && confirm && (
									<Button
										size="sm"
										variant="outline"
										className="ml-auto"
										disabled={busy}
										onClick={startEdit}
									>
										更正
									</Button>
								)}
							</div>
						)
					}
					submitLabel={
						edit
							? '保存更正'
							: confirm
								? current.state === 'disputed'
									? '采纳此值'
									: '确认记忆'
								: canCorrect
									? '更正'
									: '完成'
					}
					onSubmit={() => {
						if (edit) void apply('correct');
						else if (confirm)
							void apply(current.state === 'disputed' ? 'replace' : 'confirm');
						else if (canCorrect) startEdit();
						else setDetails(null);
					}}
				>
					<ScrollBody
						className="max-h-[min(62vh,calc(100dvh-10rem))] min-w-0"
						contentClassName="flex flex-col gap-4 py-1"
					>
						{edit ? (
							<>
								<Field label="更正后的值">
									<Textarea
										autoFocus
										aria-label="更正后的值"
										rows={4}
										value={value}
										onChange={(e) => setValue(e.target.value)}
									/>
								</Field>
								<Field label="生效时间（留空表示现在）">
									<Input
										className="h-8 text-xs"
										type="datetime-local"
										aria-label="生效时间"
										value={effective}
										onChange={(e) => setEffective(e.target.value)}
									/>
								</Field>
							</>
						) : (
							<Overview details={details} />
						)}
					</ScrollBody>
				</FormDialog>
			)}
		</>
	);
}
