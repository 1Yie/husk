import { invoke } from '@tauri-apps/api/core';

export type ExecutionStrategy = 'react' | 'code_mode';
export type PublicationDecision = 'publish' | 'discard';

export const EXECUTION_STRATEGIES = [
	{ value: 'react', label: 'ReAct', description: '逐步思考并调用工具。' },
	{
		value: 'code_mode',
		label: 'Code Mode',
		description: '通过 JavaScript 编排工具，成功后自动发布改动。',
	},
] satisfies {
	value: ExecutionStrategy;
	label: string;
	description: string;
}[];

export interface CodeModeState {
	root: string;
	session_id: number;
	execution_strategy: ExecutionStrategy;
	runtime_available: boolean;
	view_id: string | null;
	revision: number;
	view: {
		publication: 'none' | 'pending';
		reason?: string;
		stop_operations?: { tool: string; args: unknown; summary: string }[];
	};
	requires_user_decision?: boolean;
	drain_pending: boolean;
	audit_error?: string | null;
	worker_reaped?: boolean | null;
}

export interface PublicationIdentity {
	root: string;
	sessionId: number;
	viewId: string;
	revision: number;
}

/** Check the envelope as well as the actor payload before accepting a snapshot. */
export function acceptCodeModeState(
	current: CodeModeState | undefined,
	incoming: unknown,
	root: string,
	sessionId: number
): CodeModeState | undefined {
	if (!incoming || typeof incoming !== 'object') return current;
	const state = incoming as CodeModeState;
	if (
		state.root !== root ||
		state.session_id !== sessionId ||
		!Number.isSafeInteger(state.revision) ||
		state.revision < 0 ||
		(state.execution_strategy !== 'react' &&
			state.execution_strategy !== 'code_mode') ||
		typeof state.runtime_available !== 'boolean' ||
		(state.view_id !== null && typeof state.view_id !== 'string') ||
		!state.view ||
		!['none', 'pending'].includes(state.view.publication)
	)
		return current;
	if (
		current &&
		(state.revision < current.revision ||
			(state.revision === current.revision &&
				state.view_id !== current.view_id))
	)
		return current;
	return state;
}

export function codeModeState(root: string, sessionId: number) {
	return invoke<CodeModeState>('code_mode_state', { root, sessionId });
}

export function setExecutionStrategy(
	root: string,
	sessionId: number,
	executionStrategy: ExecutionStrategy
) {
	return invoke<CodeModeState>('execution_strategy_set', {
		root,
		sessionId,
		executionStrategy,
	});
}

export function resolveCodeMode(
	identity: PublicationIdentity,
	decision: PublicationDecision
) {
	return invoke<CodeModeState>('code_mode_resolve', { ...identity, decision });
}

export function setDefaultExecutionStrategy(
	executionStrategy: ExecutionStrategy
) {
	return invoke<void>('execution_strategy_default_set', { executionStrategy });
}
