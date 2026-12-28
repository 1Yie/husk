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
import { displayToolLabel } from './display-label';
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
const read: Action = [FileText, '正在读取', '已读取'];
const search: Action = [Search, '正在搜索', '已搜索'];
const run: Action = [SquareTerminal, '正在运行', '已运行'];
const edit: Action = [FilePenLine, '正在编辑', '已编辑'];
const access: Action = [Globe, '正在访问', '已访问'];
const ask: Action = [CircleHelp, '正在询问', '已询问'];
/** Every installed tool has a row verb here, so no row falls back to the
 *  Title-Cased id with a wrench beside it. */
const actions: Record<string, Action> = {
	// Workspace.
	smart_read: read,
	read_file: read,
	fs_read: read,
	read,
	list_dir: [FolderOpen, '正在查看目录', '已查看目录'],
	smart_grep: search,
	grep: search,
	glob: search,
	search,
	web_search: search,
	image_search: [Image, '正在搜索图片', '已搜索图片'],
	// Shell.
	bash: run,
	shell: run,
	exec_command: run,
	run_command: run,
	pty: run,
	smart_test_runner: [FlaskConical, '正在运行测试', '已运行测试'],
	bg_run: [Play, '正在启动后台任务', '已启动后台任务'],
	service: [Server, '正在管理服务', '已管理服务'],
	// Writes.
	apply_patch: edit,
	edit_file: edit,
	write_file: edit,
	fs_write: edit,
	fuzzy_patch: [FilePenLine, '正在局部修改', '已局部修改'],
	// Web and desktop.
	web_fetch: access,
	web_download: [Download, '正在下载', '已下载'],
	view_image: [Eye, '正在查看图片', '已查看图片'],
	screenshot: [Camera, '正在截图', '已截图'],
	ui_snapshot: [Eye, '正在读取界面', '已读取界面'],
	computer: [CursorSparkles, '正在操作桌面', '已操作桌面'],
	browser_open: access,
	browser_tabs: access,
	browser_navigate: access,
	browser_snapshot: [Eye, '正在读取页面', '已读取页面'],
	browser_find: search,
	browser_act: [Globe, '正在操作网页', '已操作网页'],
	browser_wait: [Hourglass, '正在等待网页', '已等待网页'],
	browser_extract: read,
	browser_screenshot: [Camera, '正在截取网页', '已截取网页'],
	// Kernel session tools.
	ask_question: ask,
	ask_parent: [MessageCircleQuestion, '正在向父代理提问', '已向父代理提问'],
	answer_child: [MessageSquareReply, '正在回答子代理', '已回答子代理'],
	link_workspace: [FolderSymlink, '正在关联工作区', '已关联工作区'],
	batch_execute: [Blocks, '正在执行批量任务', '批量结果'],
	delegate: [Users, '正在委派子代理', '已委派子代理'],
	wait_child: [Hourglass, '正在等待子代理', '收到子代理结果'],
	// Coding tools.
	submit_plan: [ClipboardList, '正在提交计划', '已提交计划'],
	remember: [BookmarkPlus, '正在记住', '已记住'],
	memory_search: [Search, '正在检索记忆', '已检索记忆'],
	goal_complete: [Target, '正在结束目标', '目标完成'],
	goal_blocked: [OctagonAlert, '正在报告阻塞', '目标受阻'],
	serena: [Network, '正在调用 Serena', '已调用 Serena'],
	// Office documents.
	office_create: [FilePlus2, '正在新建文档', '已新建文档'],
	office_open: [FolderOpen, '正在打开文档', '已打开文档'],
	office_close: [FileX, '正在关闭文档', '已关闭文档'],
	office_save: [Save, '正在保存文档', '已保存文档'],
	office_get: read,
	office_query: search,
	office_set: edit,
	office_add: [FilePlus2, '正在添加内容', '已添加内容'],
	office_remove: [Minus, '正在删除内容', '已删除内容'],
	office_move: [Move, '正在移动内容', '已移动内容'],
	office_batch: [Blocks, '正在批量修改文档', '已批量修改文档'],
	office_merge: [Blocks, '正在合并文档', '已合并文档'],
	office_import: [Import, '正在导入文档', '已导入文档'],
	office_view: [Eye, '正在预览文档', '已预览文档'],
	office_validate: [CircleCheck, '正在校验文档', '已校验文档'],
	office_help: ask,
	office_skill: [Sparkles, '正在加载文档技能', '已加载文档技能'],
	office_raw: edit,
	office_exec: run,
};

/** What a `todo` call did, in the reader's words — `add`/`start`/`done` are
 *  the tool's own vocabulary, not the chat's. */
const TODO_WORDS: Record<string, [running: string, done: string]> = {
	add: ['正在添加任务', '已添加任务'],
	start: ['正在开始任务', '已开始任务'],
	done: ['正在结束任务', '已完成任务'],
	undone: ['正在重开任务', '已重开任务'],
	remove: ['正在移除任务', '已移除任务'],
	list: ['正在查看任务', '已查看任务'],
	clear: ['正在清空任务', '已清空任务'],
};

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

function computerStepIcon(action: string): ToolActivityIcon {
	if (
		action === 'type' ||
		action === 'fill' ||
		action === 'set_value' ||
		action === 'select_text'
	)
		return TextCursor;
	if (action === 'key' || action === 'hold_key' || action === 'press')
		return Keyboard;
	if (action === 'scroll') return ArrowUpDown;
	if (action === 'wait' || action === 'wait_for' || action === 'wait_for_load')
		return Clock;
	if (
		action === 'left_click_drag' ||
		action === 'drag' ||
		action === 'mouse_move'
	)
		return Move;
	if (action === 'launch' || action === 'invoke' || action === 'submit')
		return Play;
	if (action === 'select') return ListChecks;
	if (action === 'assert_text') return CircleCheck;
	if (
		action === 'click' ||
		action === 'left_click' ||
		action === 'right_click' ||
		action === 'middle_click' ||
		action === 'double_click' ||
		action === 'hover' ||
		action === 'cursor_position'
	)
		return Cursor;
	return Wrench;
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
		action = '查询技能';
		if (typeof args?.query === 'string') detail = args.query.trim();
	} else if (typeof args?.name === 'string' && args.name.trim()) {
		if (!done) action = displayToolLabel('skill');
		detail = args.name.trim();
	}
	const prefix = done ? '已' : running ? '正在' : '';
	return {
		Icon: Sparkles,
		name: action ?? '技能',
		label: action ? prefix + action : '技能',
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
		const [running, done] = TODO_WORDS[action] ?? [
			'正在更新任务',
			'已更新任务',
		];
		const name = displayToolLabel('todo');
		return {
			Icon: ListChecks,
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
	const action = Object.hasOwn(actions, row.label)
		? actions[row.label]
		: undefined;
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
		localized: !!action && (active || complete),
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
				active.label === 'codemode' && child ? 'Code Mode' : '',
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
