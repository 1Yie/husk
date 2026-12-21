import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, test, vi } from 'vitest';
import { ReasoningEffort } from '../reasoning-effort';
import { THINKING_LEVELS, thinkingTone } from '@/lib/thinking';

function luminance(channels: readonly number[]) {
	const linear = channels.map((channel) => {
		const value = channel / 255;
		return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
	});
	return linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722;
}

describe('thinking tier overlay contrast', () => {
	const css = readFileSync(
		resolve(dirname(fileURLToPath(import.meta.url)), '../../../index.css'),
		'utf8'
	);
	const colors = [...css.matchAll(/--husk-think-([\w-]+):\s*(#[\da-f]{6});/gi)];
	const levels = THINKING_LEVELS.map((level) => level.value);

	// Frosted surfaces retain the opposite-color wallpaper behind the theme.
	test.each([
		{ mode: 'light', offset: 0, background: [209, 209, 209] },
		{ mode: 'dark', offset: levels.length, background: [94, 94, 100] },
	])('$mode tiers retain AA contrast', ({ mode, offset, background }) => {
		const palette = colors.slice(offset, offset + levels.length);
		expect(palette.map((color) => color[1])).toEqual(levels);
		for (const color of palette) {
			const foreground = [1, 3, 5].map((start) =>
				Number.parseInt(color[2].slice(start, start + 2), 16)
			);
			const light = Math.max(luminance(foreground), luminance(background));
			const dark = Math.min(luminance(foreground), luminance(background));
			expect(
				(light + 0.05) / (dark + 0.05),
				`${mode} ${color[1]}`
			).toBeGreaterThanOrEqual(4.5);
		}
	});
});

describe('reasoning effort tier colour', () => {
	test.each([0, 1, 2])(
		'the tier word keeps its full tone at stop %i',
		(value) => {
			const values = ['low', 'medium', 'max'];
			const stops = ['Low', 'Medium', 'Max'];
			render(
				<ReasoningEffort
					stops={stops}
					levelTones={values.map(thinkingTone)}
					value={value}
					label="Claude Opus 5.5"
				/>
			);
			expect(screen.getByText(stops[value]).style.color).toBe(
				thinkingTone(values[value])
			);
			// The model name stays the caption colour — only the tier is toned.
			expect(
				screen.getByText('Claude Opus 5.5').getAttribute('style')
			).toBeNull();
		}
	);

	test('without tones the tier keeps the dim caption colour', () => {
		render(<ReasoningEffort stops={['Low', 'High']} value={1} label="m" />);
		expect(screen.getByText('High').getAttribute('style')).toBeNull();
	});

	test('an unknown tier falls back to the muted ink', () => {
		expect(thinkingTone('turbo')).toBe(
			'var(--husk-think-turbo, var(--husk-fg-muted))'
		);
	});

	test('Fast keeps front sparkles during the reveal, then starts background points only after transitionend', () => {
		const onChange = vi.fn();
		const { container, rerender } = render(
			<ReasoningEffort
				stops={['Low', 'High']}
				value={1}
				accent="blue"
				onChange={onChange}
			/>
		);
		const path = container.querySelector('svg path')!.getAttribute('d');
		expect(container.querySelector('[data-fast-fill]')).toBeInTheDocument();
		expect(
			container.querySelector('[data-fast-points]')
		).not.toBeInTheDocument();
		rerender(
			<ReasoningEffort
				stops={['Low', 'High']}
				value={1}
				accent="purple"
				onChange={onChange}
			/>
		);
		expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '1');
		expect(container.querySelector('svg path')).toHaveAttribute('d', path);
		expect(container.querySelector('[data-fast-front]')).toBeInTheDocument();
		expect(
			container.querySelector('[data-fast-points]')
		).not.toBeInTheDocument();
		expect(
			container.querySelector('[data-fast-ambient]')
		).not.toBeInTheDocument();
		const event = new Event('transitionend', { bubbles: true });
		Object.defineProperty(event, 'propertyName', { value: 'transform' });
		fireEvent(container.querySelector('[data-fast-fill]')!, event);
		expect(
			container.querySelector('[data-fast-front]')
		).not.toBeInTheDocument();
		expect(container.querySelector('[data-fast-points]')).toBeInTheDocument();
		expect(
			container.querySelector('[data-fast-background]')!.parentElement
		).toBe(screen.getByRole('slider'));
		expect(onChange).not.toHaveBeenCalled();
	});

	test('upgrading from Fast to Ultra Fast runs a second front reveal on the deeper layer, and stepping back keeps points active', () => {
		const { container, rerender } = render(
			<ReasoningEffort stops={['Low', 'High']} value={1} accent="purple" />
		);
		expect(container.querySelector('[data-fast-points]')).toBeInTheDocument();
		expect(
			container.querySelector('[data-fast-front]')
		).not.toBeInTheDocument();

		rerender(
			<ReasoningEffort stops={['Low', 'High']} value={1} accent="ultra" />
		);
		expect(container.firstChild).toHaveAttribute('data-accent', 'ultra');
		expect(
			container.querySelector('[data-ultra-fill] [data-fast-front]')
		).toBeInTheDocument();
		expect(
			container.querySelector('[data-fast-points]')
		).not.toBeInTheDocument();

		const event = new Event('transitionend', { bubbles: true });
		Object.defineProperty(event, 'propertyName', { value: 'transform' });
		fireEvent(container.querySelector('[data-ultra-fill]')!, event);
		expect(
			container.querySelector('[data-fast-front]')
		).not.toBeInTheDocument();
		expect(container.querySelector('[data-fast-points]')).toBeInTheDocument();

		rerender(
			<ReasoningEffort stops={['Low', 'High']} value={1} accent="purple" />
		);
		expect(
			container.querySelector('[data-fast-front]')
		).not.toBeInTheDocument();
		expect(container.querySelector('[data-fast-points]')).toBeInTheDocument();
	});

	test("a restored Fast state skips the reveal's front sparkles", () => {
		const { container } = render(<ReasoningEffort accent="purple" />);
		expect(container.firstChild).toHaveAttribute('data-accent', 'purple');
		expect(
			container.querySelector('[data-fast-front]')
		).not.toBeInTheDocument();

		const { container: ultraContainer } = render(
			<ReasoningEffort accent="ultra" />
		);
		expect(ultraContainer.firstChild).toHaveAttribute('data-accent', 'ultra');
		expect(
			ultraContainer.querySelector('[data-fast-front]')
		).not.toBeInTheDocument();
	});

	test('opening completes before points appear, meteors follow later, and disabling or unmounting stops them', () => {
		vi.useFakeTimers();
		try {
			const { container, rerender, unmount } = render(
				<ReasoningEffort accent="purple" effectsEnabled={false} />
			);
			act(() => vi.advanceTimersByTime(5000));
			expect(
				container.querySelector('[data-fast-points]')
			).not.toBeInTheDocument();
			expect(
				container.querySelector('[data-fast-ambient]')
			).not.toBeInTheDocument();
			rerender(<ReasoningEffort accent="purple" effectsEnabled />);
			expect(
				container.querySelector('[data-fast-points]')!.childElementCount
			).toBe(10);
			expect(
				container.querySelector('[data-fast-ambient]')
			).not.toBeInTheDocument();
			act(() => vi.advanceTimersByTime(2201));
			expect(container.querySelectorAll('[data-fast-ambient]')).toHaveLength(1);
			fireEvent.animationEnd(container.querySelector('[data-fast-ambient]')!);
			expect(
				container.querySelector('[data-fast-ambient]')
			).not.toBeInTheDocument();
			rerender(<ReasoningEffort accent="blue" />);
			act(() => vi.advanceTimersByTime(10000));
			expect(
				container.querySelector('[data-fast-points]')
			).not.toBeInTheDocument();
			expect(
				container.querySelector('[data-fast-ambient]')
			).not.toBeInTheDocument();
			unmount();
			expect(vi.getTimerCount()).toBe(0);
		} finally {
			vi.useRealTimers();
		}
	});

	test('direct click glides smoothly to the clicked stop instead of teleporting, and respects reduced motion', () => {
		const origMatchMedia = window.matchMedia;
		const origRaf = window.requestAnimationFrame;
		const origCancelRaf = window.cancelAnimationFrame;
		const origNow = performance.now.bind(performance);
		let reduced = false;
		let now = 1000;
		const frames = new Map<number, FrameRequestCallback>();
		let nextFrameId = 1;
		window.matchMedia = vi.fn().mockImplementation((query: string) => ({
			matches: query === '(prefers-reduced-motion: reduce)' ? reduced : false,
			media: query,
			onchange: null,
			addEventListener: vi.fn(),
			removeEventListener: vi.fn(),
			addListener: vi.fn(),
			removeListener: vi.fn(),
			dispatchEvent: vi.fn(),
		}));
		window.requestAnimationFrame = vi.fn((cb: FrameRequestCallback) => {
			const id = nextFrameId++;
			frames.set(id, cb);
			return id;
		});
		window.cancelAnimationFrame = vi.fn((id: number) => {
			frames.delete(id);
		});
		vi.spyOn(performance, 'now').mockImplementation(() => now);
		const flushFrame = (time: number) => {
			now = time;
			const pending = [...frames.entries()];
			frames.clear();
			act(() => {
				for (const [, cb] of pending) cb(now);
			});
		};
		try {
			const onChange = vi.fn();
			const { container } = render(
				<ReasoningEffort
					stops={['Low', 'Medium', 'High', 'Max']}
					value={3}
					onChange={onChange}
				/>
			);
			const slider = screen.getByRole('slider');
			vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue({
				left: 0,
				top: 0,
				right: 224,
				bottom: 32,
				width: 224,
				height: 32,
				x: 0,
				y: 0,
				toJSON: () => ({}),
			});
			const thumbLeft = () =>
				Number.parseFloat(
					container.querySelector<HTMLElement>('[data-effort-thumb]')!.style
						.left
				);
			const initialLeft = thumbLeft();
			// Click the leftmost stop (Low = index 0).
			fireEvent.pointerDown(slider, { button: 0, clientX: 16, pointerId: 1 });
			// Target stop updates immediately, while the thumb has not teleported yet.
			expect(slider).toHaveAttribute('aria-valuenow', '0');
			expect(thumbLeft()).toBe(initialLeft);

			// Release mid-flight: glide continues smoothly without snapping or restarting.
			flushFrame(1060);
			const midLeft = thumbLeft();
			expect(midLeft).toBeLessThan(initialLeft);
			expect(midLeft).toBeGreaterThan(2.5);

			fireEvent.pointerUp(slider, { button: 0, clientX: 16, pointerId: 1 });
			expect(onChange).toHaveBeenCalledTimes(1);
			expect(onChange).toHaveBeenCalledWith(0);
			expect(thumbLeft()).toBe(midLeft);

			flushFrame(1220);
			const finalLeft = thumbLeft();
			expect(finalLeft).toBeLessThan(midLeft);
			expect(finalLeft).toBeCloseTo(2.4, 1);

			// Reduced motion jumps straight to the clicked stop without intermediate frames.
			reduced = true;
			fireEvent.pointerDown(slider, { button: 0, clientX: 208, pointerId: 2 });
			fireEvent.pointerUp(slider, { button: 0, clientX: 208, pointerId: 2 });
			expect(thumbLeft()).toBeCloseTo(initialLeft, 1);
		} finally {
			window.matchMedia = origMatchMedia;
			window.requestAnimationFrame = origRaf;
			window.cancelAnimationFrame = origCancelRaf;
			vi.spyOn(performance, 'now').mockImplementation(origNow);
		}
	});

	test('follows the app .dark class instead of falling back to OS dark mode', async () => {
		const origMatchMedia = window.matchMedia;
		window.matchMedia = vi.fn().mockImplementation((query: string) => ({
			matches: query === '(prefers-color-scheme: dark)',
			media: query,
			onchange: null,
			addEventListener: vi.fn(),
			removeEventListener: vi.fn(),
			addListener: vi.fn(),
			removeListener: vi.fn(),
			dispatchEvent: vi.fn(),
		}));
		document.documentElement.classList.remove('dark');
		try {
			const { container } = render(
				<ReasoningEffort stops={['Low', 'High']} value={0} />
			);
			expect(container.firstChild).toHaveAttribute('data-theme', 'light');
			await act(async () => {
				document.documentElement.classList.add('dark');
				await Promise.resolve();
			});
			expect(container.firstChild).toHaveAttribute('data-theme', 'dark');
		} finally {
			document.documentElement.classList.remove('dark');
			window.matchMedia = origMatchMedia;
		}
	});
});
