export {
	Channel,
	convertFileSrc,
	listen,
	emit,
	getCurrentWindow,
} from './tauri';
export const isTauri = () => false;
import type {
	CodeModeEventPayload,
	OutputRef,
} from '../../src/lib/agent-ipc/code-mode';

export const scenario =
	new URLSearchParams(location.search).get('scenario') ?? 'success';
export const requests: unknown[] = [];
export const artifacts = new Map<string, Uint8Array>();
export const records = new Map<
	string,
	{ sequence: number; record: unknown }[]
>();
export const root = '/code-mode-fixture';

function artifact(id: string, value: unknown): OutputRef {
	const bytes = new TextEncoder().encode(JSON.stringify(value));
	artifacts.set(id, bytes);
	return {
		output_id: id,
		total_bytes: bytes.length,
		media_type: 'application/json',
	};
}

export function programEvent(id: string, sessionId = 7): CodeModeEventPayload {
	const error =
		scenario === 'repeated-failures'
			? { kind: 'timeout', message: 'parent execution deadline exceeded' }
			: ['syntax', 'runtime', 'prepare'].includes(scenario)
				? {
						kind:
							scenario === 'syntax'
								? 'syntax_error'
								: scenario === 'prepare'
									? 'snapshot_failed'
									: 'javascript_error',
						message: `程序错误 ${id}`,
						...(scenario === 'prepare'
							? {}
							: { source: { line: 2, column: 1 } }),
					}
				: null;
	const code =
		scenario === 'large'
			? Array.from(
					{ length: 640 },
					(_, index) => `// 第 ${index + 1} 行，中文🌱`
				).join('\n') + '\nreturn "尾部🌱";'
			: 'const files = await fs.readDir(".");\nconsole.log("你好🌱", files);\nreturn { files, ok: true };';
	const program = artifact(`program-${id}`, {
		code,
		params: { path: '.', literal: '\\n' },
	});
	const operationResult = artifact(
		`operation-${id}`,
		scenario === 'process'
			? { stdout: 'child stdout', stderr: 'child stderr', exitCode: 7 }
			: scenario === 'denied'
				? { error: { kind: 'permission_denied', message: '路径访问被拒绝' } }
				: scenario === 'repeated-failures'
					? {
							error: {
								kind: 'native',
								message: 'Not a directory (os error 20)',
							},
						}
					: ['README.md', '中文🌱']
	);
	const output =
		scenario === 'process' || scenario === 'denied'
			? { handled: true }
			: scenario === 'null'
				? null
				: { files: ['README.md', '中文🌱'], ok: true };
	const response = artifact(`response-${id}`, {
		execution_id: `exec-${id}`,
		output,
		error,
		console:
			scenario === 'process' || scenario === 'denied'
				? []
				: [{ stream: 'stdout', text: `你好🌱 ${id}` }],
		calls: [
			{
				id: 1,
				operation: scenario === 'process' ? 'process.run' : 'fs.readDir',
				name: null,
				error: null,
				duration_ms: 15,
			},
		],
		duration_ms: 25,
	});
	if (scenario === 'corrupt')
		artifacts.set(
			program.output_id,
			new TextEncoder().encode('{'.repeat(program.total_bytes))
		);
	if (scenario === 'missing') artifacts.delete(program.output_id);
	const stage = error
		? 'execution.failed'
		: scenario === 'cancel'
			? 'execution.cancelled'
			: scenario === 'timeout'
				? 'execution.timed_out'
				: scenario === 'drain'
					? 'execution.drain_pending'
					: scenario.startsWith('approval') || scenario === 'concurrent'
						? 'execution.running'
						: 'execution.completed';
	const payload: CodeModeEventPayload = {
		identity: {
			execution_id: `exec-${id}`,
			call_id: `call-${id}`,
			control_request_id: 17,
			parent_call_id: null,
			session_id: String(sessionId),
			agent_id: 'agent-fixture',
			trace_id: scenario === 'success' ? null : `trace-${id}`,
		},
		phase: 'finished',
		summary: stage,
		ok: !error,
		display: {
			version: 1,
			stage,
			summary: `程序 ${id}`,
			expected_effect: '读取工作区并返回 JSON',
			elapsed_ms: 25,
			program,
			response,
			error,
			view_id: 'view-fixture',
			operation: {
				id: 1,
				operation:
					scenario === 'process'
						? 'process.run'
						: scenario === 'concurrent'
							? 'tools.call'
							: 'fs.readDir',
				name: scenario === 'concurrent' ? 'list_dir' : null,
				state: 'completed',
				duration_ms: 15,
				error_kind:
					scenario === 'repeated-failures'
						? 'native'
						: scenario === 'denied'
							? 'permission_denied'
							: null,
				...(scenario === 'concurrent' ? { tool_call_id: `inner-${id}` } : {}),
				result: operationResult,
			},
		},
	};
	records.set(`exec-${id}`, [
		{ sequence: 0, record: { kind: 'audit', payload: { ignored: true } } },
		{
			sequence: 1,
			record: {
				kind: 'display',
				payload: {
					...payload,
					ok: undefined,
					display: {
						...payload.display!,
						stage: 'execution.started',
						operation: undefined,
					},
				},
			},
		},
		{ sequence: 2, record: { kind: 'display', payload } },
	]);
	return payload;
}

declare global {
	interface Window {
		__codeModeRequests: unknown[];
		__codeModeDecision?: (decision: {
			request_id: number;
			approved: boolean;
			action?: string;
		}) => void;
		__codeModeFixture?: {
			switchSession: () => void;
			lateProgress: () => void;
			unmount: () => void;
			remount: () => void;
		};
	}
}
window.__codeModeRequests = requests;

export async function invoke(
	command: string,
	args?: Record<string, unknown>
): Promise<unknown> {
	requests.push({ command, args });
	if (command === 'agent_session' && args?.op === 'linked_roots')
		return [];
	if (command === 'agent_cmd') {
		const decision = (
			args?.cmd as {
				ToolDecision?: {
					request_id: number;
					approved: boolean;
					action?: string;
				};
			}
		)?.ToolDecision;
		if (decision) window.__codeModeDecision?.(decision);
		return {};
	}
	if (command !== 'agent_session' || args?.op !== 'code_mode_execution_read')
		return {};
	const payload = args.payload as {
		agent_id: string;
		execution_id: string;
		read: {
			kind: string;
			from_sequence: number;
			output_id: string;
			offset: number;
		};
	};
	if (
		args.path !== root ||
		payload.agent_id !== 'agent-fixture' ||
		![7, 8].includes(args.id as number)
	)
		throw new Error('owner denied');
	if (scenario === 'switch')
		await new Promise((resolve) => setTimeout(resolve, 100));
	if (payload.read.kind === 'events') {
		const all = records.get(payload.execution_id) ?? [];
		const page = all
			.filter((event) => event.sequence >= payload.read.from_sequence)
			.slice(0, 2);
		const next = page.at(-1)
			? page.at(-1)!.sequence + 1
			: payload.read.from_sequence;
		return {
			kind: 'events',
			events: page,
			next_sequence: next,
			complete: next >= all.length,
			status: 'completed',
		};
	}
	const bytes = artifacts.get(payload.read.output_id);
	if (!bytes) throw new Error('artifact not found');
	if (
		!payload.read.output_id.endsWith(payload.execution_id.replace('exec-', ''))
	)
		throw new Error('output owner denied');
	const offset = payload.read.offset;
	const next = Math.min(
		bytes.length,
		offset + (scenario === 'large' ? 127 : 31)
	);
	return {
		kind: 'output',
		output: {
			output_id: payload.read.output_id,
			total_bytes: bytes.length,
			media_type: 'application/json',
		},
		offset,
		bytes: [...bytes.slice(offset, next)],
		next_offset: next,
		complete: next === bytes.length,
	};
}
