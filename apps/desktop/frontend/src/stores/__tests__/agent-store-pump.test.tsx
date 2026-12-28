import { act } from '@testing-library/react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { toast } from '@/lib/toast';

// Throw exactly once from the notification half of the event pump. Before the
// `finally` guard this left `timer` null forever: the queue only grew and the
// stream appeared frozen.
const notify = vi.hoisted(() => ({ throws: 1 }));

vi.mock('@/lib/notifications', async (importOriginal) => {
	const actual = await importOriginal<typeof import('@/lib/notifications')>();
	return {
		...actual,
		notifyForEvent: (...args: Parameters<typeof actual.notifyForEvent>) => {
			if (notify.throws > 0) {
				notify.throws -= 1;
				throw new Error('notification boom');
			}
			return actual.notifyForEvent(...args);
		},
	};
});

import { activeViewNow, initAgentStore, useAgentStore } from '../agent-store';
import { clearAll } from '@/lib/notifications';
import { emitAgentEvent, emitTauriEvent } from '@/test/tauri';
import { emptyView } from '@/features/chat/hooks/stream-view';
import type { UiEvent } from '@/types';
import type { CodeModeState } from '@/lib/agent-ipc/code-mode';

let dispose: (() => void) | undefined;

beforeEach(() => {
	notify.throws = 1;
	useAgentStore.setState(useAgentStore.getInitialState(), true);
	useAgentStore.setState({ workspaceRoot: '/project', activeId: 1 });
	clearAll();
	vi.useFakeTimers();
});

afterEach(() => {
	dispose?.();
	dispose = undefined;
});

function emit(event: UiEvent) {
	emitAgentEvent({ root: '/project', session: 1, event });
}

async function flush() {
	await act(async () => {
		await vi.advanceTimersByTimeAsync(16);
	});
}

test.each(['shutdown', 'disconnected', 'upgrading'])(
	'%s drops old approvals and pending events without blanking queue or history',
	async (state) => {
		dispose = initAgentStore();
		const view = emptyView();
		view.queuedPrompts = ['later'];
		view.queueRevision = 3;
		view.items.push(
			{ kind: 'user', text: 'retained' },
			{
				kind: 'approval',
				requestId: 8,
				toolName: 'write_file',
				fuzzy: false,
				diff: 'pending',
			},
			{
				kind: 'tool',
				name: 'write_file',
				args: '{}',
				approval: { requestId: 7 },
			},
			{
				kind: 'approval',
				requestId: 6,
				toolName: 'write_file',
				fuzzy: false,
				diff: 'done',
				resolved: true,
			}
		);
		view.pendingQuestion = { requestId: 9, question: 'proceed?', options: [] };
		useAgentStore.getState().loadView('/project', 1, view);
		emit({ UserPrompt: 'discard pending' });
		emitTauriEvent('core://connection', state);
		await flush();
		expect(activeViewNow()).toMatchObject({
			items: [
				{ kind: 'user', text: 'retained' },
				{ kind: 'tool', approval: undefined },
				{ kind: 'approval', resolved: true },
			],
			pendingQuestion: undefined,
			queuedPrompts: ['later'],
			queueRevision: 3,
		});
	}
);

test('a throwing notification leaves the event pump alive', async () => {
	const consoleError = vi.spyOn(console, 'error').mockImplementation(() => {});
	dispose = initAgentStore();

	emit({ UserPrompt: '第一' });
	await flush();
	expect(activeViewNow().items[0]).toMatchObject({
		kind: 'user',
		text: '第一',
	});
	expect(consoleError).toHaveBeenCalled();

	emit({ UserPrompt: '第二' });
	await flush();
	expect(activeViewNow().items.at(-1)).toMatchObject({
		kind: 'user',
		text: '第二',
	});
});

test('system feedback shows a toast without creating or scheduling a turn view', async () => {
	notify.throws = 0;
	const info = vi.spyOn(toast, 'info').mockReturnValue('test');
	dispose = initAgentStore();
	const views = useAgentStore.getState().views;

	emit({ SystemMessage: '当前上下文已足够小，无需压缩' });
	await flush();

	expect(info).toHaveBeenCalledWith('当前上下文已足够小，无需压缩');
	expect(useAgentStore.getState().views).toBe(views);
	expect(activeViewNow().items).toHaveLength(0);
});

test('publication snapshots stay bound to the envelope, view and revision', async () => {
	notify.throws = 0;
	dispose = initAgentStore();
	const state: CodeModeState = {
		root: '/project',
		session_id: 1,
		execution_strategy: 'code_mode',
		runtime_available: true,
		view_id: 'private-a',
		revision: 4,
		view: { publication: 'pending' },
		requires_user_decision: true,
		drain_pending: false,
	};
	const publication = (payload: CodeModeState) =>
		({ Custom: { kind: 'code_mode.publication', payload } }) as UiEvent;
	emit(publication(state));
	await flush();
	expect(activeViewNow().codeMode).toEqual(state);

	emit(publication({ ...state, root: '/other', revision: 20 }));
	emit(publication({ ...state, session_id: 2, revision: 20 }));
	emit(publication({ ...state, revision: 3 }));
	emit(publication({ ...state, view_id: 'stale-view' }));
	emit({
		Custom: {
			kind: 'code_mode.finished',
			payload: { publication: 'published' },
		},
	});
	emit({ StateChanged: 'Finished' });
	await flush();
	expect(activeViewNow().codeMode).toEqual(state);

	emitAgentEvent({
		root: '/project',
		session: 2,
		event: publication({ ...state, session_id: 2, revision: 30 }),
	});
	await flush();
	expect(activeViewNow().codeMode).toEqual(state);
	expect(
		useAgentStore.getState().views.get('/project:2')?.codeMode?.revision
	).toBe(30);

	emit(
		publication({
			...state,
			revision: 5,
			view_id: null,
			view: { publication: 'none' },
		})
	);
	await flush();
	expect(activeViewNow().codeMode?.view.publication).toBe('none');
});
