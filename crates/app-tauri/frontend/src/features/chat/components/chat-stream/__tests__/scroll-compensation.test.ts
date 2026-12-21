import { afterEach, expect, test, vi } from 'vitest';
import { createScrollCompensation } from '../scroll-compensation';

afterEach(() => vi.useRealTimers());

function setup() {
	vi.useFakeTimers();
	const root = document.createElement('div');
	const column = document.createElement('div');
	root.append(column);
	root.scrollTop = 5000;
	const write = vi.fn();
	const scroll = createScrollCompensation(root, write);
	scroll.gesture();
	return { root, column, write, scroll };
}

test('opposite corrections during momentum preserve native travel until idle', () => {
	const { root, column, write, scroll } = setup();
	scroll.adjust(300);
	expect(column.style.marginTop).toBe('-300px');
	vi.advanceTimersByTime(150);
	root.scrollTop -= 450;
	scroll.progress();
	scroll.adjust(-50);
	vi.advanceTimersByTime(100);
	expect(write).not.toHaveBeenCalled();
	expect(column.style.marginTop).toBe('-250px');
	// Reverse direction before the gesture ends.
	root.scrollTop += 80;
	scroll.progress();
	vi.advanceTimersByTime(200);
	expect(root.scrollTop).toBe(4880);
	expect(write).toHaveBeenCalledExactlyOnceWith(4880);
	expect(column.style.marginTop).toBe('');
});

test('shrinking rows cannot expose a temporary gap near the top', () => {
	const { root, column, scroll } = setup();
	scroll.adjust(-2000);
	expect(column.style.marginTop).toBe('2000px');
	root.scrollTop = 2400;
	scroll.progress();
	expect(column.style.marginTop).toBe('');
	expect(root.scrollTop).toBe(400);
	scroll.adjust(50);
	expect(root.scrollTop).toBe(450);
	scroll.finish();
});

test('a history prepend consumes outstanding height changes exactly once', () => {
	const { root, column, scroll, write } = setup();
	scroll.adjust(-100);
	scroll.restore(800);
	expect(root.scrollTop).toBe(5700);
	vi.advanceTimersByTime(500);
	expect(column.style.marginTop).toBe('');
	expect(write).toHaveBeenCalledTimes(1);
});

test('navigation takes over without a late scroll after the jump', () => {
	const { root, column, scroll, write } = setup();
	scroll.adjust(260);
	scroll.finish();
	expect(root.scrollTop).toBe(5260);
	expect(column.style.marginTop).toBe('');
	root.scrollTop = 10000;
	vi.advanceTimersByTime(500);
	expect(root.scrollTop).toBe(10000);
	expect(write).toHaveBeenCalledTimes(1);
});

test('disconnect cancels the old session correction', () => {
	const { column, scroll, write } = setup();
	scroll.adjust(120);
	scroll.disconnect();
	vi.advanceTimersByTime(500);
	expect(column.style.marginTop).toBe('');
	expect(write).not.toHaveBeenCalled();
});
