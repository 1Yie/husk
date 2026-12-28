import { act, render } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { ModeSignal } from '../mode-art';
import { AGENT_MODES, PERMISSION_MODES } from '../mode-picker';

test('each selection has its own animated ASCII header within 18 columns', () => {
	vi.useFakeTimers();
	const frames = new Set<string>();
	try {
		for (const { value, tone } of [...AGENT_MODES, ...PERMISSION_MODES]) {
			const { container, unmount } = render(
				<ModeSignal mode={value} tone={tone} />
			);
			const first = container.textContent!;
			expect(frames.has(first)).toBe(false);
			frames.add(first);
			const seen = new Set<string>();
			for (let i = 0; i < 48; i++) {
				act(() => vi.advanceTimersByTime(105));
				const frame = container.textContent!;
				seen.add(frame);
				expect(frame).toMatch(/^[ -~\n]+$/);
				expect(frame.split('\n').every((line) => line.length <= 18)).toBe(true);
			}
			expect(seen.size).toBeGreaterThan(1);
			unmount();
		}
	} finally {
		vi.useRealTimers();
	}
});

test('the header advances on the same 105 ms beat as the orchestrator', () => {
	vi.useFakeTimers();
	try {
		const { container, unmount } = render(<ModeSignal mode="plan" tone="" />);
		const first = container.textContent;
		act(() => vi.advanceTimersByTime(104));
		expect(container.textContent).toBe(first);
		act(() => vi.advanceTimersByTime(1));
		expect(container.textContent).not.toBe(first);
		unmount();
	} finally {
		vi.useRealTimers();
	}
});

test('goal marker reaches the flag and pauses before restarting', () => {
	vi.useFakeTimers();
	try {
		const { container, unmount } = render(<ModeSignal mode="goal" tone="" />);
		const rows = () => container.textContent!.split('\n');
		const flag = rows()[0].indexOf('|');
		const positions: number[] = [];
		for (let i = 0; i <= 18; i++) {
			positions.push(rows()[1].indexOf('+'));
			act(() => vi.advanceTimersByTime(105));
		}
		expect(positions.filter((x, i) => x !== positions[i - 1])).toEqual([
			1, 2, 3, 4, 5, 6, 7, 8, flag, -1, 1,
		]);
		expect(positions.filter((x) => x === flag).length).toBeGreaterThan(1);
		unmount();
	} finally {
		vi.useRealTimers();
	}
});
