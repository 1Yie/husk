export interface ControlStep {
	index: number;
	status: 'ok' | 'failed' | 'skipped';
	action: string;
	summary: string;
	error?: string;
}

export function parseControlReceipt(detailText: string) {
	const trimmed = detailText.trim();
	if (!trimmed.startsWith('{')) return null;
	let parsed: Record<string, unknown>;
	try {
		parsed = JSON.parse(trimmed) as Record<string, unknown>;
	} catch {
		return null;
	}
	// A covered tab can interrupt the call before the first step is prepared.
	const interrupted = parsed.status === 'interrupted';
	const rawSteps = parsed.steps ?? (interrupted ? [] : null);
	if (!Array.isArray(rawSteps) || (!interrupted && !rawSteps.length))
		return null;

	const steps: ControlStep[] = [];
	for (const entry of rawSteps) {
		if (!entry || typeof entry !== 'object') return null;
		const rec = entry as Record<string, unknown>;
		const status = rec.status;
		if (status !== 'ok' && status !== 'failed' && status !== 'skipped') {
			return null;
		}
		if (typeof rec.action !== 'string' || typeof rec.summary !== 'string') {
			return null;
		}
		const index = typeof rec.index === 'number' ? rec.index : steps.length + 1;
		// Older hosts appended the same interrupted steps on every poll.
		if (steps.some((step) => step.index === index)) continue;
		steps.push({
			index,
			status,
			action: rec.action,
			summary: rec.summary,
			error: typeof rec.error === 'string' ? rec.error : undefined,
		});
	}
	const completed =
		typeof parsed.completedSteps === 'number'
			? parsed.completedSteps
			: steps.filter((s) => s.status === 'ok').length;
	const failed = steps.filter((s) => s.status === 'failed').length;
	const skipped = steps.filter((s) => s.status === 'skipped').length;
	const issue = parsed.screenshotError ?? parsed.observationError;
	return {
		parsed,
		report: {
			total: steps.length,
			completed,
			failed,
			skipped,
			steps,
			interrupted,
			dispatched:
				parsed.actionDispatched === true || parsed.clickDispatched === true,
			reason: typeof parsed.reason === 'string' ? parsed.reason : undefined,
			observationError: typeof issue === 'string' ? issue : undefined,
		},
	};
}

// Keep the model's verification instructions out of expanded desktop rows.
// Never edit the original tool result or the attached observation.
export function computerDetail(text: string) {
	const header =
		/^Computer action: effect=(?:verified|unverified|unchanged)\r?\n/.exec(
			text
		);
	if (header) {
		const body = text.slice(header[0].length);
		return body.replace(
			/^([^\r\n]*) \(delivery=\w+(?:, status=\w+)?\) [^\r\n]*/,
			'$1'
		);
	}
	const receipt = parseControlReceipt(text);
	if (!receipt || !('effect' in receipt.parsed)) return text;
	const { parsed } = receipt;
	delete parsed.effect;
	delete parsed.actionDispatched;
	delete parsed.next;
	if (Array.isArray(parsed.steps)) {
		for (const step of parsed.steps) {
			delete step.delivery;
			delete step.effect;
		}
	}
	return JSON.stringify(parsed);
}

export function controlStatus(label: string, text: string) {
	if (label !== 'computer' && label !== 'browser_act') return;
	const receipt = parseControlReceipt(text);
	if (!receipt) {
		if (
			label === 'computer' &&
			text.startsWith('Stopped before completing batch:')
		)
			return { summary: '操作失败', noActions: true };
		if (label === 'computer' && text.includes('\n\nObservation failed:'))
			return { summary: '观察失败', noActions: false };
		return;
	}
	const { interrupted, dispatched, failed, skipped, observationError, reason } =
		receipt.report;
	const parts = [];
	if (interrupted) {
		if (label === 'browser_act' && dispatched) parts.push('已派发，需核对');
		else if (reason === 'scroll_no_movement') parts.push('未滚动');
		else if (!failed) parts.push('已中断');
	}
	if (failed) parts.push(`${failed} 个失败`);
	if (skipped) parts.push(`${skipped} 项未执行`);
	if (observationError) parts.push('观察失败');
	return parts.length
		? { summary: parts.join(' '), noActions: receipt.report.completed === 0 }
		: undefined;
}
