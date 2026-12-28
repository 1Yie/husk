import { invoke } from './invoke';

export interface CodeModeIdentity {
	execution_id: string;
	call_id: string;
	control_request_id: number;
	parent_call_id: string | null;
	session_id: string;
	agent_id: string;
	trace_id: string | null;
}

export interface OutputRef {
	output_id: string;
	total_bytes: number;
	media_type: string;
}

export interface DisplayError {
	kind: string;
	message: string;
	source?: { line: number; column?: number };
}

export interface OperationDisplay {
	id: number;
	operation: string;
	name: string | null;
	state: 'accepted' | 'completed';
	duration_ms?: number;
	error_kind?: string | null;
	tool_call_id?: string;
	result?: OutputRef;
}

export interface ExecutionDisplay {
	version: 1;
	stage: string;
	summary: string;
	expected_effect: string;
	elapsed_ms: number;
	program: OutputRef | null;
	response: OutputRef | null;
	error: DisplayError | null;
	view_id: string | null;
	operation?: OperationDisplay;
}

export interface CodeModeEventPayload {
	identity: CodeModeIdentity;
	phase?: string;
	summary?: string;
	request_id?: number;
	ok?: boolean | null;
	display?: ExecutionDisplay;
}

export interface CodeModeProgram {
	code: string;
	params: unknown;
}

export interface CodeModeResponse {
	execution_id: string;
	output: unknown | null;
	error: DisplayError | null;
	console: { stream: 'stdout' | 'stderr'; text: string }[];
	calls: {
		id: number;
		operation: string;
		name: string | null;
		error: DisplayError | null;
		duration_ms: number;
	}[];
	duration_ms: number;
}

export interface ExecutionOwner {
	root: string;
	sessionId: number;
	agentId: string;
	executionId: string;
}

export function codeModeSessionId(value: unknown): number | undefined {
	if (typeof value !== 'string' || !/^[1-9]\d*$/.test(value)) return undefined;
	const id = Number(value);
	return Number.isSafeInteger(id) ? id : undefined;
}

export type ExecutionRead =
	| { kind: 'events'; from_sequence: number }
	| { kind: 'output'; output_id: string; offset: number };

export type ExecutionReadResult =
	| {
			kind: 'events';
			events: { sequence: number; record: unknown }[];
			next_sequence: number;
			complete: boolean;
			status: string;
	  }
	| {
			kind: 'output';
			output: OutputRef;
			offset: number;
			bytes: number[];
			next_offset: number;
			complete: boolean;
	  };

export function readCodeModeExecution(
	owner: ExecutionOwner,
	read: ExecutionRead
) {
	return invoke<ExecutionReadResult>('agent_session', {
		op: 'code_mode_execution_read',
		id: owner.sessionId,
		path: owner.root,
		payload: {
			agent_id: owner.agentId,
			execution_id: owner.executionId,
			read,
		},
	});
}

function checkActive(active: () => boolean) {
	if (!active()) throw new DOMException('执行视图已切换', 'AbortError');
}

const MAX_READ_PAGES = 10000;

export async function readCodeModeEvents(
	owner: ExecutionOwner,
	active: () => boolean
): Promise<CodeModeEventPayload[]> {
	let from = 0;
	const payloads: CodeModeEventPayload[] = [];
	for (let page = 0; page < MAX_READ_PAGES; page++) {
		checkActive(active);
		const result = await readCodeModeExecution(owner, {
			kind: 'events',
			from_sequence: from,
		});
		checkActive(active);
		if (
			result.kind !== 'events' ||
			typeof result.complete !== 'boolean' ||
			!Array.isArray(result.events) ||
			!Number.isSafeInteger(result.next_sequence) ||
			result.next_sequence < from ||
			(!result.complete && result.next_sequence === from)
		)
			throw new Error('执行记录分页没有有效推进');
		let expectedSequence = from;
		for (const event of result.events) {
			if (
				!Number.isSafeInteger(event.sequence) ||
				event.sequence !== expectedSequence ||
				event.sequence >= result.next_sequence
			)
				throw new Error('执行记录顺序损坏');
			expectedSequence++;
			const record = event.record as {
				kind?: unknown;
				payload?: unknown;
			} | null;
			if (record?.kind !== 'display') continue;
			const payload = record.payload as CodeModeEventPayload | null;
			if (
				!payload ||
				codeModeSessionId(payload?.identity?.session_id) !== owner.sessionId ||
				payload.identity.agent_id !== owner.agentId ||
				payload.identity.execution_id !== owner.executionId
			)
				throw new Error('执行记录身份不匹配');
			payloads.push(payload);
		}
		if (expectedSequence !== result.next_sequence)
			throw new Error('执行记录分页边界损坏');
		if (result.complete) return payloads;
		from = result.next_sequence;
	}
	throw new Error('执行记录超过分页读取上限');
}

export async function readCodeModeOutput(
	owner: ExecutionOwner,
	output: OutputRef,
	active: () => boolean
): Promise<unknown> {
	if (!Number.isSafeInteger(output.total_bytes) || output.total_bytes < 0)
		throw new Error('输出长度无效');
	const decoder = new TextDecoder('utf-8', { fatal: true });
	const chunks: string[] = [];
	let offset = 0;
	for (let page = 0; page < MAX_READ_PAGES; page++) {
		checkActive(active);
		const result = await readCodeModeExecution(owner, {
			kind: 'output',
			output_id: output.output_id,
			offset,
		});
		checkActive(active);
		if (
			result.kind !== 'output' ||
			typeof result.complete !== 'boolean' ||
			result.output?.output_id !== output.output_id ||
			result.output.total_bytes !== output.total_bytes ||
			result.output.media_type !== output.media_type ||
			result.offset !== offset ||
			!Array.isArray(result.bytes) ||
			result.bytes.some(
				(byte) => !Number.isInteger(byte) || byte < 0 || byte > 255
			) ||
			result.next_offset !== offset + result.bytes.length ||
			result.next_offset > output.total_bytes ||
			(!result.complete && result.next_offset === offset) ||
			result.complete !== (result.next_offset === output.total_bytes)
		)
			throw new Error('输出分页或字节范围损坏');
		try {
			chunks.push(
				decoder.decode(new Uint8Array(result.bytes), { stream: true })
			);
		} catch {
			throw new Error('输出 UTF-8 编码损坏');
		}
		offset = result.next_offset;
		if (result.complete) {
			try {
				chunks.push(decoder.decode());
			} catch {
				throw new Error('输出 UTF-8 编码损坏');
			}
			try {
				return JSON.parse(chunks.join(''));
			} catch {
				throw new Error('输出 JSON 格式损坏');
			}
		}
	}
	throw new Error('输出超过分页读取上限');
}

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
