import { test, expect } from 'vitest';
import { SessionStreams } from '../session-stream';
test('a late frame or stale recovery cannot replace a newer actor or snapshot', () => {
	const s = new SessionStreams();
	const event = (instance: number, session_seq: number) => ({
		session: 1,
		instance,
		session_seq,
		event: { TextDelta: { text: 'a' } },
	});
	const status = (instance: number, sequence: number) => ({
		instance,
		sequence,
		running: false,
		conflict: false,
	});
	expect(s.accept('a', event(1, 1))).toBe(true);
	expect(s.accept('a', event(1, 3))).toBe(true);
	expect(s.accept('a', event(1, 2))).toBe(false);
	expect(s.accept('a', event(1, 3))).toBe(false);
	expect(s.missing('a', status(1, 3))).toBe(true);
	expect(s.snapshot('a', status(1, 2))).toBe(false);
	expect(s.snapshot('a', status(1, 3))).toBe(true);
	expect(s.pending('a', event(1, 3))).toBe(false);
	expect(s.missing('a', status(1, 3))).toBe(false);
	expect(s.missing('a', status(1, 4))).toBe(true);
	expect(s.snapshot('a', status(2, 0))).toBe(true);
	expect(s.accept('a', event(1, 5))).toBe(false);
	expect(s.pending('a', event(1, 5))).toBe(false);
	expect(s.accept('a', event(2, 1))).toBe(true);
	expect(s.accept('b', event(1, 1))).toBe(true);
});

test('a cold history fold keeps only flushed events newer than its own page', () => {
	const s = new SessionStreams();
	const status = { instance: 4, sequence: 8, running: false, conflict: false };
	const event = (instance: number, session_seq: number) => ({
		session: 1,
		instance,
		session_seq,
		event: { UserPrompt: String(session_seq) },
	});
	const fold = s.beginFold('a', status);
	s.recordApplied('b', event(4, 9));
	s.recordApplied('a', event(3, 9));
	s.recordApplied('a', event(4, 8));
	s.recordApplied('a', event(4, 9));
	fold.dispose();
	s.recordApplied('a', event(4, 10));
	expect(fold.events).toEqual([{ UserPrompt: '9' }]);
	s.accept('a', event(4, 10));
	s.coverPrefix('a', status);
	expect(s.pending('a', event(4, 8))).toBe(false);
	expect(s.pending('a', event(4, 10))).toBe(true);
	expect(s.newer('a', status)).toBe(true);
	expect(s.missing('a', { ...status, sequence: 10 })).toBe(true);
	s.accept('a', event(5, 1));
	expect(s.newerInstance('a', status)).toBe(true);
	s.coverPrefix('a', status);
	expect(s.pending('a', event(5, 1))).toBe(true);
});
