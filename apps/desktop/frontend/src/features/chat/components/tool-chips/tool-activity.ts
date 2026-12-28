import { controlStatus, parseControlReceipt } from './control-receipt';
import type { ComponentType } from 'react';
import {
	ArrowUpDown,
	Blocks,
	BookmarkPlus,
	Camera,
	CircleCheck,
	CircleQuestion as CircleHelp,
	ClipboardList,
	Clock,
	Cursor,
	CursorSparkles,
	Download,
	Eye,
	FilePen as FilePenLine,
	FilePlus as FilePlus2,
	FileText,
	FileX,
	FlaskConical,
	FolderOpen,
	FolderArrowUpRight as FolderSymlink,
	Globe,
	Hourglass,
	Image,
	FileArrowDown as Import,
	Keyboard,
	ListChecks,
	MessageQuestion as MessageCircleQuestion,
	Reply as MessageSquareReply,
	Minus,
	Move,
	Network,
	OctagonAlert,
	Play,
	Save,
	Search,
	Server,
	Sparkles,
	SquareTerminal,
	Target,
	TextCursor,
	Users,
	Wrench,
} from '@keyline-icons/react';
import {
	activity as actions,
	displayToolLabel,
	toolPresentation,
} from './display-label';
import { DESKTOP_ACTION_VERBS, parseComputerBatch } from './desktop-batch';
import { parseTodos } from '@/features/chat/components/todo-view/index';
import type { OperationDisplay } from '@/lib/agent-ipc/code-mode';
import type { ToolChipRow } from './index';

type ToolActivityIcon = ComponentType<{
	className?: string;
	size?: number | string;
	strokeWidth?: number | string;
	'aria-hidden'?: boolean | 'true' | 'false';
}>;

type Action = [icon: ToolActivityIcon, running: string, done: string];
// Only component references live here. The catalog assigns icons to tools.
const icons: Record<string, ToolActivityIcon> = {
	ArrowUpDown,
	Clock,
	Cursor,
	TextCursor,
	Keyboard,
	Blocks,
	BookmarkPlus,
	Camera,
	CircleCheck,
	CircleHelp,
	ClipboardList,
	CursorSparkles,
	Download,
	Eye,
	FilePenLine,
	FilePlus2,
	FileText,
	FileX,
	FlaskConical,
	FolderOpen,
	FolderSymlink,
	Globe,
	Hourglass,
	Image,
	Import,
	ListChecks,
	MessageCircleQuestion,
	MessageSquareReply,
	Minus,
	Move,
	Network,
	OctagonAlert,
	Play,
	Save,
	Search,
	Server,
	Sparkles,
	SquareTerminal,
	Target,
	Users,
};
function presentation(name: string) {
	return (
		toolPresentation(name) ??
		(Object.hasOwn(actions.retired, name) ? actions.retired[name] : undefined)
	);
}
export function toolIconFor(name: string): ToolActivityIcon {
	const text = presentation(name);
	return text && Object.hasOwn(icons, text.icon) ? icons[text.icon] : Wrench;
}
function catalogAction(name: string): Action | undefined {
	const text = presentation(name);
	if (text) return [toolIconFor(name), text.running, text.done];
}

/** The call's own args, as far as the row can read them. */
function todoArgs(row: ToolChipRow): {
	action: string;
	text: string;
	id: string;
} {
	let action = '';
	let text = '';
	let id = '';
	try {
		const args = JSON.parse(row.chip || '{}') as Record<string, unknown>;
		if (typeof args.action === 'string') action = args.action;
		if (typeof args.text === 'string') text = args.text.trim();
		if (typeof args.id === 'number') id = String(args.id);
		else if (typeof args.id === 'string') id = args.id.trim();
	} catch {
		// Not the tool's JSON args — the row still shows the action word alone.
	}
	return { action, text, id };
}

/** The list this call printed. The text of the item a call names only exists
 *  in that block, so every todo summary resolves through the same parser the
 *  detail list uses. */
function todoList(row: ToolChipRow) {
	return parseTodos(row.detail?.join('\n') ?? '');
}

/** The task a `start`/`done`/`remove` call points at, or the text it adds. */
function todoTarget(row: ToolChipRow): string {
	const { text, id } = todoArgs(row);
	if (text) return text;
	if (!id) return '';
	const item = todoList(row).items.find(
		(t) => t.label === id || String(t.id) === id
	);
	return item?.text ?? `#${id}`;
}

/** `list`/`clear` have no single target — they report the board instead. */
function todoCounts(row: ToolChipRow): string {
	const { doneCount, totalCount } = todoList(row);
	return totalCount > 0 ? `${doneCount}/${totalCount}` : '';
}

export function computerStepIcon(action: string): ToolActivityIcon {
	const icon = Object.hasOwn(actions.icons, action)
		? actions.icons[action]
		: '';
	return Object.hasOwn(icons, icon) ? icons[icon] : Wrench;
}

function skillObject(text: string): Record<string, unknown> | undefined {
	if (!text.startsWith('{')) return;
	try {
		return JSON.parse(text);
	} catch {
		// Tool results can be truncated.
	}
}

// Live and replayed previews can be just a query, a name, or an argument.
// Only the result frame confirms which skill was loaded.
function skillAction(row: ToolChipRow) {
	const chip = row.chip.trim();
	const args = skillObject(chip);
	const result = row.detail?.join('\n').trim() ?? '';
	const catalog = skillObject(result);
	const listed =
		Array.isArray(catalog?.skills) &&
		Number.isSafeInteger(catalog?.total) &&
		Number.isSafeInteger(catalog?.offset);
	const loaded =
		/^Skill `([^`\r\n]+)` — follow its instructions exactly\.\r?\n\(source: [^\r\n]+\)\r?\n\r?\n---\r?\n/.exec(
			result
		);
	const running = row.status === 'running';
	const done = row.status === 'done';
	let action: string | undefined;
	let detail = args ? '' : chip;
	if (loaded && done) {
		action = displayToolLabel('skill');
		detail = loaded[1];
	} else if (listed || args?.list === true) {
		action = actions.skill_query;
		if (typeof args?.query === 'string') detail = args.query.trim();
	} else if (typeof args?.name === 'string' && args.name.trim()) {
		if (!done) action = displayToolLabel('skill');
		detail = args.name.trim();
	}
	const prefix = done ? '已' : running ? '正在' : '';
	const text = toolPresentation('skill')!;
	const activity =
		action === displayToolLabel('skill') && (done || running)
			? done
				? text.done
				: text.running
			: undefined;
	return {
		Icon: toolIconFor('skill'),
		name: action ?? actions.skill_generic,
		label: activity ?? (action ? prefix + action : actions.skill_generic),
		detail,
		localized: running || done,
	};
}

export function toolAction(row: ToolChipRow) {
	if (row.label === 'skill') return skillAction(row);
	if (row.batchStep) {
		return {
			Icon: computerStepIcon(row.batchStep.action),
			name: displayToolLabel(row.label),
			label: row.batchStep.verb,
			detail: row.batchStep.target,
			localized: true,
		};
	}
	// A todo row speaks the task, not the action: `已更新任务 start` told the
	// reader nothing about what the agent is doing.
	if (row.label === 'todo') {
		const { action } = todoArgs(row);
		const fallback = toolPresentation('todo')!;
		const { running, done } = Object.hasOwn(actions.todo, action)
			? actions.todo[action]
			: fallback;
		const name = displayToolLabel('todo');
		return {
			Icon: toolIconFor('todo'),
			name,
			label:
				row.status === 'done'
					? done
					: row.status === 'running'
						? running
						: name,
			detail:
				action === 'list' || action === 'clear'
					? todoCounts(row)
					: todoTarget(row),
			localized: row.status === 'done' || row.status === 'running',
		};
	}
	const action = catalogAction(row.label);
	const name = displayToolLabel(row.label);
	const [Icon, running, done] = action ?? [Wrench, name, name];
	const complete = row.status === 'done';
	const active = row.status === 'running';
	const issue =
		complete && controlStatus(row.label, row.detail?.join('\n') ?? '');
	const label =
		issue && issue.noActions ? name : complete ? done : active ? running : name;
	return {
		Icon,
		name,
		label,
		detail: formatChipArgs(row),
		localized: !!action && (active || complete) && label !== name,
	};
}

// Count a group once or count its operations, never both. Trace operations
// can mirror child tool events, so prefer the trace when it has mixed results.
export function mixedOperations(operations: OperationDisplay[]) {
	const completed = operations.filter((op) => op.state === 'completed');
	const failed = completed.filter((op) => op.error_kind).length;
	return failed && failed < completed.length
		? { total: completed.length, failed }
		: undefined;
}

export function partialFailures(
	row: ToolChipRow
): { total: number; failed: number } | undefined {
	if (
		row.kind === 'agent' ||
		(row.status !== 'done' && row.status !== 'aborted')
	)
		return;
	const operations = row.codeMode?.operations;
	const mixed = operations && mixedOperations(operations);
	if (mixed) return mixed;
	if (!row.children?.length) {
		if (row.label === 'computer') {
			const batch = parseComputerBatch(row.detail?.join('\n') ?? '');
			if (batch?.failed) {
				return { total: batch.total, failed: batch.failed };
			}
		}
		if (row.label === 'browser_act') {
			const batch = parseControlReceipt(row.detail?.join('\n') ?? '')?.report;
			if (batch?.failed) {
				return { total: batch.total, failed: batch.failed };
			}
		}
		return;
	}
	const counts = countCalls(row.children);
	if (counts.failed && counts.hasSuccess) return counts;
}

function countCalls(rows: ToolChipRow[]) {
	let total = 0;
	let failed = 0;
	let hasSuccess = false;
	for (const row of rows) {
		const group = partialFailures(row);
		const incomplete =
			!group &&
			row.status === 'done' &&
			(row.label === 'computer' || row.label === 'browser_act') &&
			!!controlStatus(row.label, row.detail?.join('\n') ?? '');
		hasSuccess ||= group
			? group.total > group.failed
			: row.status === 'done' && !incomplete;
		total += group?.total ?? 1;
		failed +=
			group?.failed ??
			Number(
				incomplete || row.status === 'aborted' || row.status === 'rejected'
			);
	}
	return { total, failed, hasSuccess };
}

// Only the activity summary counts leaf operations. The list always
// retains its batch header, report and independently expandable children.
function activityRows(rows: ToolChipRow[]): ToolChipRow[] {
	return rows.flatMap((row) =>
		row.label === 'batch_execute' &&
		row.children?.length &&
		!row.approval &&
		(row.status === 'running' || row.status === 'done')
			? row.children
			: [row]
	);
}

export function summarizeActivity(
	rows: ToolChipRow[],
	live: boolean,
	thought: string | undefined,
	hasThinking: boolean
) {
	const calls = activityRows(rows);
	const pending = calls.find((row) => row.approval && !row.approval.resolved);
	const running = calls.filter((row) => row.status === 'running');
	const active = running.at(-1);
	if (live && pending) {
		const { name, detail } = toolAction(pending);
		return {
			mode: 'tools',
			label: '等待确认',
			detail: [name, detail].filter(Boolean).join(' '),
		} as const;
	}
	if (live && active) {
		const child = active.children
			?.filter((row) => row.status === 'running')
			.at(-1);
		const current = child ?? active;
		const { label, detail, localized } = toolAction(current);
		const generic =
			!localized &&
			!['wait_child', 'delegate', 'codemode'].includes(current.label);
		return {
			mode: 'tools',
			label: generic ? '正在调用' : label,
			detail: [
				active.label === 'codemode' && child
					? displayToolLabel(active.label)
					: '',
				generic ? label : '',
				detail,
				running.length > 1 ? `${running.length} 项并行` : '',
			]
				.filter(Boolean)
				.join(' '),
		} as const;
	}
	if (live && thought != null)
		return { mode: 'thinking', label: '思考中', detail: thought } as const;
	const queued = calls.filter((row) => row.status === 'queued');
	if (live && queued.length)
		return {
			mode: 'tools',
			label: '排队中',
			detail: [
				formatChipArgs(queued[0]),
				queued.length > 1 ? `共 ${queued.length} 项` : '',
			]
				.filter(Boolean)
				.join(' '),
		} as const;
	const batch =
		live &&
		rows.find(
			(row) => row.label === 'batch_execute' && row.status === 'running'
		);
	if (batch)
		return {
			mode: 'tools',
			label: '正在汇总批量结果',
			detail: formatChipArgs(batch),
		} as const;
	const { total, failed } = countCalls(calls);
	if (calls.length === 1 && !calls[0].batchStep && calls[0].status === 'done') {
		const issue = controlStatus(
			calls[0].label,
			calls[0].detail?.join('\n') ?? ''
		);
		if (issue)
			return {
				mode: 'tools_done',
				label: displayToolLabel(calls[0].label),
				detail: issue.summary,
				failed: true,
			} as const;
	}
	const single = total === 1 ? toolAction(calls[0]) : null;
	const label = hasThinking
		? `已思考并调用 ${total} 次工具`
		: single?.localized
			? single.label
			: `${total} 次工具调用`;
	const script = !hasThinking && single && calls[0].label === 'codemode';
	const detail = failed
		? failed < total
			? `${failed} 个失败`
			: `${failed} 项未完成`
		: script
			? [single.name, single.detail].filter(Boolean).join(' ')
			: single?.localized && !hasThinking
				? single.detail
				: '';
	return { mode: 'tools_done', label, detail, failed: failed > 0 } as const;
}

function desktopDetail(label: string, chip: string): string {
	let args: unknown = chip;
	try {
		args = JSON.parse(chip);
	} catch {
		// Older activity previews can contain just the action or app name.
	}
	if (typeof args === 'string') {
		if (label === 'ui_snapshot') return args;
		args = { action: args };
	}
	if (!args || typeof args !== 'object') return '';
	const { app, action, list_windows } = args as Record<string, unknown>;
	const target = typeof app === 'string' ? app : '';
	if (label === 'ui_snapshot') {
		if (!target) return '应用列表';
		return list_windows === true ? target + ' · 窗口列表' : target;
	}
	const key = typeof action === 'string' ? action.trim().toLowerCase() : '';
	const verb = Object.hasOwn(DESKTOP_ACTION_VERBS, key)
		? DESKTOP_ACTION_VERBS[key]
		: '';
	return [verb, target].filter(Boolean).join(' · ');
}

export function formatChipArgs(row: ToolChipRow): string {
	const { label, chip, children } = row;
	if (label === 'skill') return skillAction(row).detail;
	// Never infer calls from source. Replayed scripts may have no child events.
	if (label === 'codemode') {
		return children?.length ? `调用工具 ${children.length} 次` : '';
	}
	if (label === 'batch_execute') {
		const count =
			row.detail?.[0]?.match(/^\[batch_execute — (\d+) calls?\b/)?.[1] ??
			chip?.match(/^(\d+) calls?$/)?.[1];
		return count
			? `${count} 项`
			: children?.length
				? `${children.length} 项`
				: '';
	}
	if (label === 'browser_act') {
		const batch = parseControlReceipt(row.detail?.join('\n') ?? '')?.report;
		if (batch?.total) return `${batch.total} 项`;
		return '';
	}
	if (label === 'ui_snapshot' || label === 'computer') {
		if (label === 'computer') {
			const batch = parseComputerBatch(row.detail?.join('\n') ?? '');
			if (batch) {
				return [`${batch.total} 项`, batch.app].filter(Boolean).join(' ');
			}
		}
		return desktopDetail(label, chip || '{}');
	}
	if (!chip) return '';
	let text = chip;
	if (label === 'apply_patch') {
		const files: string[] = [];
		const re =
			/(?:\*\*\*\s*(?:Add|Update|Delete)\s*File:\s*|^(?:added|updated|deleted)\s+)([^\s\n\r]+)/gim;
		let match: RegExpExecArray | null;
		while ((match = re.exec(chip)) !== null) {
			if (match[1] && !files.includes(match[1])) {
				files.push(match[1]);
			}
		}
		if (files.length > 0) {
			return files.join(', ');
		}
	} else if (label === 'todo') {
		// The task's own words, not the action word — same summary the row uses.
		const { action } = todoArgs(row);
		return action === 'list' || action === 'clear'
			? todoCounts(row)
			: todoTarget(row);
	} else {
		try {
			const parsed = JSON.parse(chip);
			if (typeof parsed === 'string') {
				text = parsed;
			} else if (typeof parsed === 'object' && parsed !== null) {
				if (
					label === 'wait_child' &&
					typeof parsed.child_id === 'number' &&
					Number.isSafeInteger(parsed.child_id) &&
					parsed.child_id > 0
				) {
					return `#${parsed.child_id}`;
				}
				const candidate =
					parsed.path ||
					parsed.file ||
					parsed.file_path ||
					parsed.command ||
					parsed.cmd ||
					parsed.pattern ||
					parsed.query ||
					parsed.action ||
					parsed.target ||
					parsed.url;
				if (typeof candidate === 'string') {
					text = candidate;
				} else if (typeof candidate === 'number') {
					text = String(candidate);
				} else {
					for (const val of Object.values(parsed)) {
						if (typeof val === 'string' && val.trim()) {
							text = val;
							break;
						}
					}
				}
			}
		} catch {
			// not JSON, keep as is
		}
	}
	return text.replace(/\s+/g, ' ').trim();
}
