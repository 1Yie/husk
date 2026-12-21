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
