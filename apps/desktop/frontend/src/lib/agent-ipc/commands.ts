// Agent commands — `UiCommand` invokes (UI → kernel).
//
// Every function maps one semantic operation to one `UiCommand` variant.
// Callers pass plain arguments; the enum wiring stays inside.

import { invoke as nativeInvoke } from '@tauri-apps/api/core';
import { desktopError, invoke } from './invoke';
import type { UiCommand } from '@/types';

export type SessionTarget = { root: string; id: number };

function send(cmd: UiCommand, target: SessionTarget) {
	return invoke('agent_cmd', { cmd, target });
}

export class UnconfirmedRequest extends Error {
	constructor(readonly requestId: string) {
		super('未确认本次请求的结果，请核对会话记录，避免重复发送。');
	}
}

function sendWork(cmd: UiCommand, target: SessionTarget, retryText?: string) {
	const requestId = crypto.randomUUID();
	// An intent has one identity. A dropped reply is never grounds for
	// resubmitting the prompt or replaying an external tool.
	return nativeInvoke<{
		device?: { key: number; root: string; id: number; browser: boolean };
	} | null>('agent_cmd', {
		cmd,
		target,
		requestId,
		...(retryText ? { retryText } : {}),
	})
		.then((receipt) => {
			if (receipt?.device)
				window.dispatchEvent(
					new CustomEvent('husk:native-device', { detail: receipt.device })
				);
			return receipt;
		})
		.catch(async (error: unknown) => {
			if (
				!error ||
				typeof error !== 'object' ||
				!('code' in error) ||
				error.code !== 'outcome_unknown'
			)
				throw desktopError(error);
			const receipt = await invoke<{ state: string }>('agent_session', {
				op: 'receipt',
				path: target.root,
				id: target.id,
				payload: { request_id: requestId },
			}).catch(() => null);
			if (
				receipt &&
				['accepted', 'queued', 'dispatched', 'completed'].includes(
					receipt.state
				)
			)
				return receipt;
			throw new UnconfirmedRequest(requestId);
		});
}

export const promoteQueued = (
	expected: string[],
	index: number,
	target: SessionTarget,
	revision?: number
) =>
	sendWork(
		{
			PromoteQueued: {
				expected,
				index,
				...(revision == null ? {} : { revision }),
			},
		},
		target
	);

/** A fresh user prompt — starts a turn. */
export const sendPrompt = (text: string, target: SessionTarget) =>
	sendWork({ Prompt: { text } }, target);

/** Mid-turn steering text — injected into the running turn. */
export const steer = (text: string, target: SessionTarget) =>
	sendWork({ Steer: { text } }, target);

/** Mid-run steering for one child of the addressed session. */
export const steerChild = (
	childId: number,
	text: string,
	target: SessionTarget
) => sendWork({ SteerChild: { child_id: childId, text } }, target);

/** Replace only the ordered snapshot on which the action was based. */
export const setQueued = (
	expected: string[],
	items: string[],
	target: SessionTarget,
	revision?: number
) =>
	send(
		revision == null
			? { SetQueued: { expected, items } }
			: { SetQueuedAt: { expected, items, revision } },
		target
	);

/** Park one follow-up prompt — the kernel appends and, if the session is
 * already idle, drains it immediately (closes the "turn ended between the
 * user's keystroke and this command" race). */
export const enqueue = (text: string, target: SessionTarget) =>
	sendWork({ Enqueue: { text } }, target);

/** Resolve a pending approval card. `action` names one of the grants the card
 *  offered (`actions` on `ApprovalRequested`): the kernel hands it to the host,
 *  which applies the grant and then reruns the same call. */
export const decideTool = (
	target: SessionTarget,
	requestId: number,
	approved: boolean,
	action?: string
) =>
	send({ ToolDecision: { request_id: requestId, approved, action } }, target);

export const stopChild = (target: SessionTarget, childId: number) =>
	send({ StopChild: { child_id: childId } }, target);
export const stopChildren = (target: SessionTarget) =>
	send('StopChildren', target);

export const decideChildTool = (
	target: SessionTarget,
	childId: number,
	requestId: number,
	approved: boolean,
	action?: string
) =>
	send(
		{
			ChildDecision: {
				child_id: childId,
				request_id: requestId,
				approved,
				action,
			},
		},
		target
	);

/** Grant and accept one matching computer approval in a single IPC call. */
export const approveSessionTool = (
	target: SessionTarget,
	requestId: number,
	toolName: string
) =>
	send(
		{ ApproveSessionTool: { request_id: requestId, tool_name: toolName } },
		target
	);

/** Drop a tool from the session whitelist — the overlay's "停止" button.
 *  Session-scoped like the grant; the NEXT `computer` call falls back
 *  to Ask (which re-opens the approval modal). */
export const revokeSessionTool = (target: SessionTarget, toolName: string) =>
	send({ RevokeSessionTool: { tool_name: toolName } }, target);

/** Answer a pending `ask_question` card — option label or free text. */
export const answerQuestion = (
	target: SessionTarget,
	requestId: number,
	answer: string
) => send({ AnswerQuestion: { request_id: requestId, answer } }, target);

/** Abort the in-flight turn. */
export const cancelTurn = (target: SessionTarget) => send('Cancel', target);

/** Reverse the last turn's file writes via the HunkTracker (the /undo
 *  slash command's programmatic form). Files modified externally after
 *  the agent's write are skipped, not clobbered. */
export const undoLastTurn = (target: SessionTarget) =>
	sendWork('UndoLastTurn', target);

/** Hot-swap provider/model for the next turn. */
export const setModel = (
	target: SessionTarget,
	provider: string,
	model: string
) => send({ SetModel: { provider, model } }, target);

/** Switch the kernel permission mode (default / acceptEdits / auto /
 * dontAsk / bypassPermissions) — applies to the next tool dispatch. */
export const setPermissionMode = (target: SessionTarget, mode: string) =>
	send({ SetPermissionMode: { mode } }, target);

/** Switch the agent mode (`build` | `plan` | `goal` | `office`) — swaps the
 * session's tool registry immediately (plan drops write tools; goal adds the
 * goal_complete contract; office adds the `office_*` document tools). */
export const setAgentMode = (target: SessionTarget, mode: string) =>
	send({ SetAgentMode: { mode } }, target);

/** Set thinking / reasoning effort level (e.g. "off", "low", "medium", "high", "max"). */
export const setThinkingLevel = (target: SessionTarget, level: string) =>
	send({ SetThinkingLevel: { level } }, target);

/** Regenerate the last turn — the kernel rewinds history to the last
 * user prompt and re-runs it (slash intercept + hooks included). */
export const retryTurn = (target: SessionTarget, text?: string) =>
	sendWork('Retry', target, text);

/** Kernel UI-event queue counters — one `get_ui_stats` read for the status
 * chip. Cheap: atomics on the Rust side, no locking of session actors. */
export function getUiStats() {
	return invoke<import('@/types').UiStats>('get_ui_stats');
}

/** Stage the *system* clipboard's image as an attachment — the same chip shape
 * as a picked file. `null` when the clipboard holds no image, which is not an
 * error: the caller then leaves the browser's own text paste alone.
 *
 * The webview's `paste` event is not a dependable image carrier on WebKitGTK
 * (a `<textarea>` paste can deliver no `clipboardData`), so this reads the
 * clipboard from Rust instead. */
export function pasteClipboardImage() {
	return invoke<import('@/lib/agent-ipc/sessions').Attachment | null>(
		'paste_clipboard',
		{ kind: 'image' }
	);
}

/** The clipboard's text, for the composer menu's 粘贴 item. `null` when empty. */
export function pasteClipboardText() {
	return invoke<{ kind: 'text'; text: string } | null>('paste_clipboard', {
		kind: 'text',
	});
}
