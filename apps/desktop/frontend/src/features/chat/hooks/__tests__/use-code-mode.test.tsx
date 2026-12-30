import { act, renderHook, waitFor, screen } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { LegacyChangeRecovery } from '@/features/chat/pages/chat/legacy-change-recovery';
import { renderWithProviders } from '@/test/render';
import { useCodeMode } from '../use-code-mode';
import { emptyView } from '../stream-view';
import {
	setDefaultScriptToolEnabled,
	type CodeModeState,
	type PublicationIdentity,
} from '@/lib/agent-ipc/code-mode';
import { useAgentStore } from '@/stores/agent-store';
import { deferred, mockCommand, tauri } from '@/test/tauri';

const state = (patch: Partial<CodeModeState> = {}): CodeModeState => ({
	root: '/project',
	session_id: 1,
	execution_strategy: 'react',
	runtime_available: true,
	view_id: null,
	revision: 0,
	view: { publication: 'none' },
	drain_pending: false,
	...patch,
});

beforeEach(() => {
	useAgentStore.setState(useAgentStore.getInitialState(), true);
	mockCommand('code_mode_state', () => state());
});

test('boolean preferences distinguish temporary unavailability from an explicit opt-out', async () => {
	const { scriptToolStatus, acceptCodeModeState } =
		await import('@/lib/agent-ipc/code-mode');
	const current = state({
		execution_strategy: undefined,
		script_tool_enabled: false,
		script_tool_requested: true,
	});
	expect(acceptCodeModeState(undefined, current, '/project', 1)).toBe(current);
	expect(scriptToolStatus(current)).toEqual({
		enabled: false,
		requested: true,
	});
	expect(scriptToolStatus(state({ execution_strategy: 'codemode' }))).toEqual({
		enabled: true,
		requested: true,
	});
	expect(scriptToolStatus(state({ requested_strategy: 'code_mode' }))).toEqual({
		enabled: false,
		requested: true,
	});
	expect(
		scriptToolStatus(
			state({ requested_strategy: 'code_mode', script_tool_requested: false })
		).requested
	).toBe(false);
});

test('toggle rejection keeps the actor preference and shows its reason', async () => {
	mockCommand('script_tool_set', () => Promise.reject('session is running'));
	const { result } = renderHook(() => useCodeMode('/project', 1));
	await waitFor(() =>
		expect(result.current.state?.execution_strategy).toBe('react')
	);
	await act(() => result.current.toggleScriptTool(true));
	expect(result.current.state?.execution_strategy).toBe('react');
	expect(result.current.error).toBe('session is running');
	expect(tauri.invoke).toHaveBeenCalledWith('script_tool_set', {
		root: '/project',
		sessionId: 1,
		enabled: true,
	});
});

test('live publication wins over an earlier state read', async () => {
	const read = deferred<CodeModeState>();
	mockCommand('code_mode_state', () => read.promise);
	const { result } = renderHook(() => useCodeMode('/project', 1));
	const live = state({
		revision: 3,
		view_id: 'v',
		view: { publication: 'pending' },
	});
	act(() => useAgentStore.getState().setCodeMode('/project', 1, live));
	await act(async () => read.resolve(state()));
	expect(result.current.state).toEqual(live);
});

test('resolve carries full identity, rejects stale confirmation and prevents duplicate writes', async () => {
	const pending = state({
		view_id: 'v',
		revision: 2,
		view: { publication: 'pending', reason: 'failed' },
		requires_user_decision: true,
	});
	mockCommand('code_mode_state', () => pending);
	const write = deferred<CodeModeState>();
	const resolve = vi.fn(() => write.promise);
	mockCommand('code_mode_resolve', resolve);
	const { result } = renderHook(() => useCodeMode('/project', 1));
	await waitFor(() => expect(result.current.state?.view_id).toBe('v'));
	const identity: PublicationIdentity = {
		root: '/project',
		sessionId: 1,
		viewId: 'v',
		revision: 2,
	};
	await act(() =>
		result.current.resolve({ ...identity, revision: 1 }, 'discard')
	);
	expect(resolve).not.toHaveBeenCalled();
	expect(result.current.error).toContain('私有改动已变化');

	let first!: Promise<void>;
	act(() => {
		first = result.current.resolve(identity, 'publish');
	});
	await act(() => result.current.resolve(identity, 'publish'));
	expect(resolve).toHaveBeenCalledTimes(1);
	expect(tauri.invoke).toHaveBeenLastCalledWith('code_mode_resolve', {
		...identity,
		decision: 'publish',
	});
	await act(async () => {
		write.reject('audit failed');
		await first;
	});
	expect(result.current.state).toEqual(pending);
	expect(result.current.error).toBe('audit failed');
	expect(result.current.busy).toBe(false);

	mockCommand('code_mode_resolve', () => state({ revision: 3 }));
	await act(() => result.current.resolve(identity, 'discard'));
	expect(result.current.state?.view.publication).toBe('none');
});

test('a response from the previous session cannot update the new session', async () => {
	const read = deferred<CodeModeState>();
	mockCommand('code_mode_state', (args) =>
		args?.sessionId === 1 ? read.promise : state({ session_id: 2 })
	);
	const { result, rerender } = renderHook(
		({ id }) => useCodeMode('/project', id),
		{ initialProps: { id: 1 } }
	);
	rerender({ id: 2 });
	await waitFor(() => expect(result.current.state?.session_id).toBe(2));
	await act(async () => read.resolve(state({ revision: 50 })));
	expect(result.current.state?.session_id).toBe(2);
});

test.each([1, 2])(
	'reconnecting to instance %s refreshes the script switch and ignores old writes',
	async (instance) => {
		const replaceActor = (instance: number) =>
			useAgentStore
				.getState()
				.loadView('/project', 1, { ...emptyView(), instance }, undefined, true);
		const write = deferred<CodeModeState>();
		mockCommand('script_tool_set', () => write.promise);
		replaceActor(1);
		const { result } = renderHook(() => useCodeMode('/project', 1));
		await waitFor(() => expect(result.current.state?.revision).toBe(0));
		let pending!: Promise<void>;
		act(() => {
			pending = result.current.toggleScriptTool(true);
		});
		const read = vi.fn(() => state({ revision: 2 }));
		mockCommand('code_mode_state', read);
		act(() =>
			useAgentStore.setState({
				views: new Map([['/project:1', { ...emptyView(), provisional: true }]]),
			})
		);
		expect(read).not.toHaveBeenCalled();
		act(() => replaceActor(instance));
		await waitFor(() => expect(result.current.state?.revision).toBe(2));
		await act(async () => {
			write.resolve(state({ revision: 3, script_tool_enabled: true }));
			await pending;
		});
		expect(result.current.state?.revision).toBe(2);
		expect(result.current.busy).toBe(false);
	}
);

test('default strategy uses the dedicated command', async () => {
	mockCommand('script_tool_default_set', () => undefined);
	await setDefaultScriptToolEnabled(true);
	expect(tauri.invoke).toHaveBeenLastCalledWith('script_tool_default_set', {
		enabled: true,
	});
});

test('recovery shows applied files without offering another publication', async () => {
	mockCommand('code_mode_state', () =>
		state({
			view: { publication: 'recovery_required' },
			view_id: 'v',
			revision: 3,
			publication_report: { applied: [{ path: 'src/lib.rs' }] },
			command_backend: 'none',
			fallback_reason: 'runtime_unavailable',
			runtime_available: false,
		})
	);
	renderWithProviders(
		<LegacyChangeRecovery root="/project" sessionId={1} running={false} />
	);
	expect(await screen.findByRole('alert')).toHaveTextContent('src/lib.rs');
	expect(screen.queryByText(/运行时不可用/)).toBeNull();
	expect(screen.queryByRole('button', { name: '发布改动' })).toBeNull();
});

test('ordinary sessions have no execution header, including when the worker is unavailable', async () => {
	mockCommand('code_mode_state', () =>
		state({ fallback_reason: 'runtime_unavailable', runtime_available: false })
	);
	renderWithProviders(
		<LegacyChangeRecovery root="/project" sessionId={1} running={false} />
	);
	await waitFor(() =>
		expect(
			useAgentStore.getState().views.get('/project:1')?.codeMode
				?.runtime_available
		).toBe(false)
	);
	expect(screen.queryByText(/ReAct|运行时|普通命令|审计容量/)).toBeNull();
	expect(screen.queryByRole('alert')).toBeNull();
});

test('reads effective strategy when an already running session becomes idle', async () => {
	const read = vi.fn(() => state({ execution_strategy: 'code_mode' }));
	mockCommand('code_mode_state', read);
	const { result, rerender } = renderHook(
		(running: boolean) => useCodeMode('/project', 1, running),
		{ initialProps: true }
	);
	expect(read).not.toHaveBeenCalled();
	rerender(false);
	await waitFor(() =>
		expect(result.current.state?.execution_strategy).toBe('code_mode')
	);
});
