import { activity } from './display-label';
import { parseControlReceipt } from './control-receipt';
import type { ToolChipRow } from './index';

export type ComputerBatchStepStatus = 'ok' | 'failed' | 'skipped';

export interface ComputerBatchStep {
	index: number;
	status: ComputerBatchStepStatus;
	action: string;
	verb: string;
	target: string;
	raw: string;
	error?: string;
}

export interface ComputerBatchReport {
	app?: string;
	total: number;
	completed: number;
	failed: number;
	error?: string;
	steps: ComputerBatchStep[];
	observation?: string;
	observationError?: string;
}

export const DESKTOP_ACTION_VERBS = activity.verbs;

const SCROLL_DIRS = activity.directions;

const BATCH_DONE_RE =
	/^Completed (\d+) action\(s\)(?: in "((?:[^"\\]|\\.)*)")?\./;
const BATCH_STOP_RE =
	/^Stopped at step \d+\/(\d+)(?: in "((?:[^"\\]|\\.)*)")? \(completed (\d+)\): (.+)$/;
const BATCH_STEP_RE = /^- \[(\d+)\] (ok|failed|skipped): (.+)$/;

function unescapeQuoted(raw: string | undefined): string | undefined {
	if (!raw) return undefined;
	try {
		return JSON.parse(`"${raw}"`) as string;
	} catch {
		return raw;
	}
}

function decodeQuoted(raw: string): string {
	try {
		return JSON.parse(raw) as string;
	} catch {
		return raw;
	}
}

function formatStepTarget(action: string, rest: string): string {
	const text = rest.trim();
	if (!text) return '';
	if (action === 'type') {
		const quoted = /^("(?:[^"\\]|\\.)*")(?:\s+\((\d+) chars?\))?$/.exec(text);
		if (quoted) {
			const body = decodeQuoted(quoted[1]);
			return quoted[2] ? `${body} (${quoted[2]} 个字符)` : body;
		}
		const chars = /^\((\d+) chars?\)$/.exec(text)?.[1];
		return chars ? `${chars} 个字符` : text;
	}
	if (action === 'scroll') {
		const scopedDir = /scroll_direction=("[^"]+"|\S+)/.exec(text)?.[1];
		const scopedPages = /pages=([^\s]+)/.exec(text)?.[1];
		const scopedAmount = /scroll_amount=([^\s]+)/.exec(text)?.[1];
		const elem = /element=(\d+)/.exec(text)?.[1];
		const coord = /coordinate=(\[[^\]]+\])/.exec(text)?.[1];
		const parts: string[] = [];
		const dirKey = scopedDir
			? scopedDir.replace(/^"|"$/g, '').toLowerCase()
			: /^(up|down|left|right)\b/i.exec(text)?.[1]?.toLowerCase();
		if (dirKey && SCROLL_DIRS[dirKey]) parts.push(SCROLL_DIRS[dirKey]);
		const steps = scopedAmount ?? /×(\d+)/.exec(text)?.[1];
		if (steps) parts.push(`${steps} 格`);
		else if (scopedPages) parts.push(`${scopedPages} 页`);
		if (elem) parts.push(`控件 #${elem}`);
		else if (coord) parts.push(coord);
		else {
			const at = /at (\([^)]+\))/.exec(text)?.[1];
			if (at) parts.push(at);
		}
		return parts.join(' ') || text;
	}
	if (action === 'hover') {
		const elem = /element=(\d+)/.exec(text)?.[1];
		const ms = /duration_ms=(\d+)/.exec(text)?.[1] ?? /(\d+ms)/.exec(text)?.[1];
		const coord =
			/coordinate=(\[[^\]]+\])/.exec(text)?.[1] ??
			/(\(\d+,\s*\d+\))/.exec(text)?.[1];
		const parts = [
			elem ? `控件 #${elem}` : coord,
			ms ? (ms.endsWith('ms') ? ms : `${ms}ms`) : undefined,
		].filter(Boolean);
		return parts.join(' ') || text;
	}
	if (action === 'key' || action === 'hold_key') {
		const quoted = /text=("(?:[^"\\]|\\.)*")/.exec(text)?.[1];
		const raw = quoted ?? /^("(?:[^"\\]|\\.)*")/.exec(text)?.[1];
		const ms = /duration_ms=(\d+)/.exec(text)?.[1] ?? /(\d+ms)/.exec(text)?.[1];
		let label = raw ?? text;
		if (raw) {
			try {
				label = JSON.parse(raw) as string;
			} catch {
				// Keep raw quoted label.
			}
		}
		return ms ? `${label} ${ms.endsWith('ms') ? ms : `${ms}ms`}` : label;
	}
	if (action === 'wait') {
		const ms = /duration_ms=(\d+)/.exec(text)?.[1];
		return ms ? `${ms}ms` : text;
	}
	if (action === 'left_click_drag') {
		const fromElem = /start_element=(\d+)/.exec(text)?.[1];
		const fromCoord = /start_coordinate=(\[[^\]]+\])/.exec(text)?.[1];
		const toElem = /(?:^|\s)element=(\d+)/.exec(text)?.[1];
		const toCoord = /(?:^|\s)coordinate=(\[[^\]]+\])/.exec(text)?.[1];
		const ms = /duration_ms=(\d+)/.exec(text)?.[1] ?? /(\d+ms)/.exec(text)?.[1];
		const from = fromElem ? `控件 #${fromElem}` : fromCoord;
		const to = toElem ? `控件 #${toElem}` : toCoord;
		const timing = ms ? (ms.endsWith('ms') ? ms : `${ms}ms`) : undefined;
		if (from && to) {
			return [`${from} → ${to}`, timing].filter(Boolean).join(' ');
		}
		return text;
	}
	if (action === 'set_value' || action === 'select_text') {
		const elem = /element=(\d+)/.exec(text)?.[1];
		const quoted = /(?:text=)?("(?:[^"\\]|\\.)*")/.exec(text)?.[1];
		const chars = /\((\d+) chars?\)/.exec(text)?.[1];
		return [
			elem ? `控件 #${elem}` : undefined,
			quoted ? decodeQuoted(quoted) : undefined,
			chars ? `${chars} 个字符` : undefined,
		]
			.filter(Boolean)
			.join(' ');
	}
	if (action === 'invoke') {
		const elem = /element=(\d+)/.exec(text)?.[1];
		const sec = /secondary_action=("(?:[^"\\]|\\.)*"|\S+)/.exec(text)?.[1];
		let secLabel = sec;
		if (sec?.startsWith('"')) {
			try {
				secLabel = JSON.parse(sec) as string;
			} catch {
				// Keep raw label.
			}
		}
		return [elem ? `控件 #${elem}` : undefined, secLabel]
			.filter(Boolean)
			.join(' ');
	}
	const elem = /element=(\d+)/.exec(text)?.[1];
	const coord = /coordinate=(\[[^\]]+\])/.exec(text)?.[1];
	if (elem) return `控件 #${elem}`;
	if (coord) return coord;
	return text;
}

/** Parse a `computer` batch result into structured step rows so the chat
 *  stream can display it in the same rail layout as `批量结果`. Returns
 *  `null` for single actions or legacy outputs without per-step lines. */
export function parseComputerBatch(
	detailText: string
): ComputerBatchReport | null {
	const trimmed = detailText.trim();
	if (!trimmed) return null;
	const receipt = parseControlReceipt(trimmed);
	if (receipt) {
		const { parsed, report } = receipt;
		return {
			...report,
			app: typeof parsed.app === 'string' ? parsed.app : undefined,
			error: typeof parsed.error === 'string' ? parsed.error : undefined,
			observation:
				typeof parsed.observation === 'string' ? parsed.observation : undefined,
			steps: report.steps.map((step) => ({
				...step,
				verb: Object.hasOwn(DESKTOP_ACTION_VERBS, step.action)
					? DESKTOP_ACTION_VERBS[step.action]
					: step.action,
				target: formatStepTarget(
					step.action,
					step.summary.slice(step.action.length)
				),
				raw: `- [${step.index}] ${step.status}: ${step.summary}`,
			})),
		};
	}
	// Keep previously persisted English receipts readable.
	const lines = trimmed.split('\n');
	const doneMatch = BATCH_DONE_RE.exec(lines[0]);
	const stopMatch = BATCH_STOP_RE.exec(lines[0]);
	if (!doneMatch && !stopMatch) return null;

	const steps: ComputerBatchStep[] = [];
	let i = 1;
	for (; i < lines.length; i++) {
		const match = BATCH_STEP_RE.exec(lines[i]);
		if (!match) break;
		const index = Number(match[1]);
		const status = match[2] as ComputerBatchStepStatus;
		const raw = match[0];
		let body = match[3];
		let error: string | undefined;
		if (status === 'failed') {
			const sep = body.indexOf(' — ');
			if (sep >= 0) {
				error = body.slice(sep + 3).trim();
				body = body.slice(0, sep).trim();
			}
		}
		const firstSpace = body.indexOf(' ');
		const action = (firstSpace >= 0 ? body.slice(0, firstSpace) : body)
			.trim()
			.toLowerCase();
		const rest = firstSpace >= 0 ? body.slice(firstSpace + 1) : '';
		const verb = Object.hasOwn(DESKTOP_ACTION_VERBS, action)
			? DESKTOP_ACTION_VERBS[action]
			: action;
		steps.push({
			index,
			status,
			action,
			verb,
			target: formatStepTarget(action, rest),
			raw,
			error,
		});
	}
	if (steps.length === 0) {
		const observation = lines.slice(1).join('\n').trim() || undefined;
		if (doneMatch) {
			return {
				app: unescapeQuoted(doneMatch[2]),
				total: Number(doneMatch[1]),
				completed: Number(doneMatch[1]),
				failed: 0,
				steps,
				observation,
			};
		}
		return {
			app: unescapeQuoted(stopMatch![2]),
			total: Number(stopMatch![1]),
			completed: Number(stopMatch![3]),
			failed: 1,
			error: stopMatch![4],
			steps,
			observation,
		};
	}

	const observation = lines.slice(i).join('\n').trim() || undefined;
	if (doneMatch) {
		return {
			app: unescapeQuoted(doneMatch[2]),
			total: Number(doneMatch[1]),
			completed: Number(doneMatch[1]),
			failed: 0,
			steps,
			observation,
		};
	}
	return {
		app: unescapeQuoted(stopMatch![2]),
		total: Number(stopMatch![1]),
		completed: Number(stopMatch![3]),
		failed: steps.filter((s) => s.status === 'failed').length || 1,
		error: stopMatch![4],
		steps,
		observation,
	};
}

/** Concise target for an attached `ui_snapshot` observation so the raw AX JSON
 *  tree stays inside its expandable child row instead of flooding the stream. */
export function summarizeObservation(observation?: string): string | null {
	if (!observation) return null;
	const id = /^snapshot_id:\s*(\d+)/m.exec(observation)?.[1];
	if (!id) return null;
	const nodes = /^nodes:\s*(\d+)/m.exec(observation)?.[1];
	return nodes ? `#${id} ${nodes} 个控件` : `#${id}`;
}

// Automatic feedback can carry focus or loading state without an image.
// Only translate recognized observation data, leaving input errors intact.
function observationStatus(text: string): string | undefined {
	if (!text.startsWith('{')) return;
	try {
		const state = JSON.parse(text);
		if (state?.error || state?.observationError) return;
		if (state?.content_pending === true) return '内容仍在加载，操作结果待确认';
		if (state?.scroll_progress === 'no_visible_change')
			return '滚动后画面无变化';
		if (state?.target_changed === true) return '操作目标已变化';
		if (state?.event === 'editable_field_focused') return '输入框已获得焦点';
		if (state?.focus_changed === true) return '焦点已变化';
		if (state?.value_changed === true) return '控件内容已变化';
		if (state?.transient_change === true) return '画面变化后已恢复';
		if (state?.status === 'unchanged') return '画面无变化';
		if (state?.screen_changed === true) return '画面已变化';
	} catch {
		// Preserve unrecognized or incomplete receipts as received.
	}
}

// Captures carry instructions for the model. Keep the original receipt for
// execution and history, and show only the actual output and preview in chat.
export function captureDetails(
	row: ToolChipRow,
	text: string,
	batch: ComputerBatchReport | null
) {
	if (row.batchStep) return;
	if (row.label === 'browser_screenshot') {
		if (row.status !== 'done' || !text.startsWith('{')) return;
		try {
			const shot = JSON.parse(text);
			if (shot.viewport && shot.path && !shot.error) return { output: '' };
		} catch {
			// Leave unrecognized receipts intact.
		}
		return;
	}
	if (row.label !== 'screenshot' && row.label !== 'computer') return;
	const observed = batch ? batch.observation : text;
	if (!observed) return;
	const marker =
		/(?:^|\r?\n\r?\n)(\[device screenshot( expired)?\]|screenshot saved: [^\r\n]+)(?:\r?\n|$)/.exec(
			observed
		);
	if (!marker) {
		if (row.label !== 'computer') return;
		const message = batch
			? observed
			: /^Computer action: effect=\w+\r?\nRequested [^\r\n]+\r?\n\r?\n([\s\S]+)$/.exec(
					observed
				)?.[1];
		const status = message && observationStatus(message);
		if (status)
			return { output: [batch?.error, status].filter(Boolean).join('\n') };
		return;
	}
	const dimensions = /\bimage: (\d+)x(\d+)\b/.exec(
		observed.slice(marker.index)
	);
	// The existing step rows already contain each action and its error.
	const prefix = batch ? (batch.error ?? '') : text.slice(0, marker.index);
	const request =
		/^(?:Computer action: effect=\w+\r?\n)?Requested \w+(?: in "(?:[^"\\]|\\.)*")?\.(?: \(delivery=[^\r\n]+)?$/.test(
			prefix
		);
	return {
		output: !batch && request ? '' : prefix,
		expired: Boolean(marker[2]),
		dimensions:
			dimensions && !/"view"\s*:\s*"delta"/.test(observed)
				? `${dimensions[1]} × ${dimensions[2]}`
				: undefined,
	};
}

/** Attached images belong to the computer call. They are never extra steps. */
export function computerBatchChildren(
	row: ToolChipRow,
	report: ComputerBatchReport
): ToolChipRow[] {
	const children: ToolChipRow[] = report.steps.map((step) => ({
		id: `${row.id}:step:${step.index}`,
		label: 'computer',
		chip: step.target,
		status:
			step.status === 'failed'
				? 'aborted'
				: step.status === 'skipped'
					? 'queued'
					: 'done',
		detail: [step.error ? `${step.raw}\n${step.error}` : step.raw],
		batchStep: {
			action: step.action,
			verb: step.verb,
			target: step.target,
			status: step.status,
		},
	}));
	if (report.steps.length === 0 && report.error) {
		children.push({
			id: `${row.id}:error`,
			label: 'computer',
			chip: report.error,
			status: 'aborted',
			detail: [report.error],
			batchStep: {
				action: 'error',
				verb: '操作失败',
				target: report.error,
				status: 'failed',
			},
		});
	}
	const snapshotSummary = summarizeObservation(report.observation);
	if (snapshotSummary && report.observation) {
		children.push({
			id: `${row.id}:snapshot`,
			label: 'ui_snapshot',
			chip: snapshotSummary,
			status: 'done',
			detail: [report.observation],
		});
	}
	if (report.observationError) {
		children.push({
			id: `${row.id}:observation-error`,
			label: 'computer',
			chip: '',
			status: 'aborted',
			detail: [report.observationError],
			batchStep: {
				action: 'error',
				verb: '观察失败',
				target: report.observationError,
				status: 'failed',
			},
		});
	}
	return children;
}
