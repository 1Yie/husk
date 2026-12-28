import { afterEach, expect, test, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import {
	readCodeModeEvents,
	readCodeModeOutput,
	type ExecutionOwner,
	type OutputRef,
} from '../code-mode';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
afterEach(() => vi.resetAllMocks());
const owner: ExecutionOwner = {
	root: '/project',
	sessionId: 7,
	agentId: 'agent-1',
	executionId: 'exec-1',
};

test('output pages decode split UTF-8 only after all bytes arrive', async () => {
	const bytes = [
		...new TextEncoder().encode(
			JSON.stringify({ code: '你好🌱', params: null })
		),
	];
	const output: OutputRef = {
		output_id: 'program',
		total_bytes: bytes.length,
		media_type: 'application/json',
	};
	vi.mocked(invoke).mockImplementation(async (_command, args) => {
		const offset = (args as { payload: { read: { offset: number } } }).payload
			.read.offset;
		const next = Math.min(offset + 1, bytes.length);
		return {
			kind: 'output',
			output,
			offset,
			bytes: bytes.slice(offset, next),
			next_offset: next,
			complete: next === bytes.length,
		};
	});
	await expect(readCodeModeOutput(owner, output, () => true)).resolves.toEqual({
		code: '你好🌱',
		params: null,
	});
});

test.each([
	'stuck',
	'wrong-owner-output',
	'byte-range',
	'invalid-utf8',
	'truncated',
	'broken-json',
])('rejects %s without retrying', async (failure) => {
	const output = {
		output_id: 'o',
		total_bytes: 2,
		media_type: 'application/json',
	};
	vi.mocked(invoke).mockResolvedValue({
		kind: 'output',
		output:
			failure === 'wrong-owner-output'
				? { ...output, output_id: 'foreign' }
				: output,
		offset: 0,
		bytes:
			failure === 'stuck'
				? []
				: failure === 'byte-range'
					? [256, 125]
					: failure === 'invalid-utf8'
						? [195, 40]
						: failure === 'broken-json'
							? [123, 123]
							: [123],
		next_offset: failure === 'stuck' ? 0 : failure === 'truncated' ? 1 : 2,
		complete: failure !== 'stuck',
	});
	const read = readCodeModeOutput(owner, output, () => true);
	if (failure === 'broken-json') {
		await expect(read).rejects.toThrow('输出 JSON 格式损坏');
	} else if (failure === 'invalid-utf8') {
		await expect(read).rejects.toThrow('输出 UTF-8 编码损坏');
	} else {
		await expect(read).rejects.toThrow();
	}
	expect(invoke).toHaveBeenCalledTimes(1);
});

test('events skip audit records and reject foreign execution identity and stalled pages', async () => {
	const payload = {
		identity: { session_id: '7', agent_id: 'agent-1', execution_id: 'exec-1' },
	};
	vi.mocked(invoke).mockResolvedValueOnce({
		kind: 'events',
		events: [
			{ sequence: 0, record: { kind: 'audit', payload: { secret: true } } },
			{ sequence: 1, record: { kind: 'display', payload } },
		],
		next_sequence: 2,
		complete: true,
		status: 'completed',
	});
	await expect(readCodeModeEvents(owner, () => true)).resolves.toEqual([
		payload,
	]);
	vi.mocked(invoke).mockResolvedValueOnce({
		kind: 'events',
		events: [],
		next_sequence: 0,
		complete: false,
		status: 'running',
	});
	await expect(readCodeModeEvents(owner, () => true)).rejects.toThrow('推进');
	vi.mocked(invoke).mockResolvedValueOnce({
		kind: 'events',
		events: [
			{
				sequence: 0,
				record: {
					kind: 'display',
					payload: { identity: { ...payload.identity, session_id: '8' } },
				},
			},
		],
		next_sequence: 1,
		complete: true,
		status: 'completed',
	});
	await expect(readCodeModeEvents(owner, () => true)).rejects.toThrow('身份');
});

test('events reject pages with skipped sequence numbers', async () => {
	vi.mocked(invoke).mockResolvedValue({
		kind: 'events',
		events: [
			{ sequence: 0, record: { kind: 'audit' } },
			{ sequence: 2, record: { kind: 'audit' } },
		],
		next_sequence: 3,
		complete: true,
		status: 'completed',
	});
	await expect(readCodeModeEvents(owner, () => true)).rejects.toThrow(
		'顺序损坏'
	);
});

test('session switches and unmounts discard pending responses before another page is read', async () => {
	let active = true;
	vi.mocked(invoke).mockImplementation(async () => {
		active = false;
		return {
			kind: 'events',
			events: [],
			next_sequence: 1,
			complete: false,
			status: 'running',
		};
	});
	await expect(readCodeModeEvents(owner, () => active)).rejects.toMatchObject({
		name: 'AbortError',
	});
	expect(invoke).toHaveBeenCalledTimes(1);
});
