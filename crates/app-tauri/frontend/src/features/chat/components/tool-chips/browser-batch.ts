import type { ToolChipRow } from './index';

import { parseControlReceipt, type ControlStep } from './control-receipt';

export type BrowserBatchStep = ControlStep;

export interface BrowserBatchReport {
	total: number;
	completed: number;
	failed: number;
	steps: BrowserBatchStep[];
	snapshot?: string;
	screenshot?: string;
	observationError?: string;
}

export const BROWSER_ACTION_VERBS: Record<string, string> = {
	click: '点击',
	fill: '填写',
	press: '按键',
	submit: '提交表单',
	select: '选择',
	scroll: '滚动',
	hover: '悬停',
	drag: '拖拽',
	wait_for: '等待',
	wait_for_load: '等待加载',
	assert_text: '校验文本',
};

function decodeQuoted(raw: string): string {
	try {
		return JSON.parse(raw) as string;
	} catch {
		return raw;
	}
}

function formatBrowserStepTarget(action: string, summary: string): string {
	const rest = summary.startsWith(action)
		? summary.slice(action.length).trim()
		: summary.trim();
	if (!rest) return '';
	if (action === 'scroll') {
		const parts: string[] = [];
		const ref = /^(@r\S+)/.exec(rest)?.[1];
		const dy = /deltaY=(-?\d+)/.exec(rest)?.[1];
		const dx = /deltaX=(-?\d+)/.exec(rest)?.[1];
		if (dy && Number(dy)) {
			const n = Number(dy);
			parts.push(`${n < 0 ? '向上' : '向下'} ${Math.abs(n)}px`);
		}
		if (dx && Number(dx)) {
			const n = Number(dx);
			parts.push(`${n < 0 ? '向左' : '向右'} ${Math.abs(n)}px`);
		}
		if (ref) parts.push(ref);
		return parts.join(' ') || '未移动';
	}
	if (action === 'fill' || action === 'select' || action === 'assert_text') {
		const ref = /^(@r\S+)\s+/.exec(rest)?.[1];
		const body = ref ? rest.slice(ref.length).trim() : rest;
		const quoted = /^("(?:[^"\\]|\\.)*")(?:\s+\((\d+) chars?\))?$/.exec(body);
		if (action === 'fill' && /^\(\d+ chars?\)$/.test(body)) {
			return [ref, body.slice(1).split(' ')[0] + ' 个字符']
				.filter(Boolean)
				.join(' ');
		}
		const value = quoted
			? quoted[2]
				? `${decodeQuoted(quoted[1])} (${quoted[2]} 个字符)`
				: decodeQuoted(quoted[1])
			: body;
		return [ref, value].filter(Boolean).join(' ');
	}
	if (action === 'press') {
		const ref = /^(@r\S+)\s+/.exec(rest)?.[1];
		const key = ref ? rest.slice(ref.length).trim() : rest;
		return [ref, key.startsWith('"') ? decodeQuoted(key) : key]
			.filter(Boolean)
			.join(' ');
	}
	if (action === 'wait_for_load') return '';
	return rest;
}

/** Parse a `browser_act` JSON payload carrying `steps` into structured child
 *  rows so it renders in the exact same rail style as `computer` batches. */
export function parseBrowserBatch(
	detailText: string
): BrowserBatchReport | null {
	const receipt = parseControlReceipt(detailText);
	if (!receipt) return null;
	const { parsed, report } = receipt;
	const snapshotObj =
		parsed.status === 'interrupted' ? parsed.snapshot : parsed.result;
	const snapshot =
		snapshotObj && typeof snapshotObj === 'object'
			? JSON.stringify(snapshotObj, null, 2)
			: undefined;
	const screenshot =
		parsed.screenshot && typeof parsed.screenshot === 'object'
			? JSON.stringify(parsed.screenshot, null, 2)
			: undefined;

	return {
		...report,
		snapshot,
		screenshot,
	};
}

export function browserBatchChildren(
	row: ToolChipRow,
	report: BrowserBatchReport
): ToolChipRow[] {
	const children: ToolChipRow[] = report.steps.map((step) => {
		const raw = `- [${step.index}] ${step.status}: ${step.summary}`;
		const verb = Object.hasOwn(BROWSER_ACTION_VERBS, step.action)
			? BROWSER_ACTION_VERBS[step.action]
			: step.action;
		const target = formatBrowserStepTarget(step.action, step.summary);
		return {
			id: `${row.id}:step:${step.index}`,
			label: 'browser_act',
			chip: target,
			status:
				step.status === 'failed'
					? 'aborted'
					: step.status === 'skipped'
						? 'queued'
						: 'done',
			detail: [step.error ? `${raw}\n${step.error}` : raw],
			batchStep: {
				action: step.action,
				verb,
				target,
				status: step.status,
			},
		};
	});
	if (report.snapshot) {
		children.push({
			id: `${row.id}:snapshot`,
			label: 'browser_snapshot',
			chip: '',
			status: 'done',
			detail: [report.snapshot],
		});
	}
	if (report.screenshot && row.imagePaths?.length) {
		children.push({
			id: `${row.id}:screenshot`,
			label: 'browser_screenshot',
			chip: '',
			status: 'done',
			uiType: 'screenshot',
			imagePaths: row.imagePaths,
			detail: [report.screenshot],
		});
	}
	if (report.observationError) {
		children.push({
			id: `${row.id}:observation-error`,
			label: 'browser_screenshot',
			chip: '观察失败',
			status: 'aborted',
			detail: [report.observationError],
		});
	}
	return children;
}
