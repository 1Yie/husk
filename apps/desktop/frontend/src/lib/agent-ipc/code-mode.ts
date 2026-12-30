import { invoke } from './invoke';

export type ExecutionStrategy = 'react' | 'codemode' | 'code_mode';
function selectsScript(strategy?: ExecutionStrategy) {
	return strategy === 'codemode' || strategy === 'code_mode';
}
export type PublicationDecision = 'publish' | 'discard';

// Older Core versions only include the two strategy strings.
export interface ScriptToolStatus {
	script_tool_enabled?: boolean;
	script_tool_requested?: boolean;
	execution_strategy?: ExecutionStrategy;
	requested_strategy?: ExecutionStrategy;
}

export function scriptToolStatus(state: ScriptToolStatus) {
	const enabled =
		state.script_tool_enabled ?? selectsScript(state.execution_strategy);
	const requested =
		state.script_tool_requested ??
		(state.requested_strategy === undefined
			? enabled
			: selectsScript(state.requested_strategy));
	return { enabled, requested };
}

export interface CodeModeState extends ScriptToolStatus {
	root: string;
	session_id: number;
	runtime_available: boolean;
	handoff?: string;
	command_backend?: string | null;
	fallback_detail?: string | null;
	fallback_reason?:
		'office' | 'runtime_unavailable' | 'runtime_path_conflict' | null;
	remaining?: {
		executions: number;
		artifacts: number;
		events: number;
		audit_bytes: number;
		artifact_bytes: number;
		near_limit: boolean;
	};
	publication_report?: {
		applied?: { path: string }[];
	} | null;
	view_id: string | null;
	revision: number;
	view: {
		publication: 'none' | 'pending' | 'recovery_required';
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
		(state.script_tool_requested !== undefined &&
			typeof state.script_tool_requested !== 'boolean') ||
		(state.script_tool_enabled === undefined
			? state.execution_strategy !== 'react' &&
				!selectsScript(state.execution_strategy)
			: typeof state.script_tool_enabled !== 'boolean') ||
		typeof state.runtime_available !== 'boolean' ||
		(state.view_id !== null && typeof state.view_id !== 'string') ||
		!state.view ||
		!['none', 'pending', 'recovery_required'].includes(state.view.publication)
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

export function setScriptToolEnabled(
	root: string,
	sessionId: number,
	enabled: boolean
) {
	return invoke<CodeModeState>('script_tool_set', {
		root,
		sessionId,
		enabled,
	});
}

export function resolveCodeMode(
	identity: PublicationIdentity,
	decision: PublicationDecision
) {
	return invoke<CodeModeState>('code_mode_resolve', { ...identity, decision });
}

export function setDefaultScriptToolEnabled(enabled: boolean) {
	return invoke<void>('script_tool_default_set', { enabled });
}
