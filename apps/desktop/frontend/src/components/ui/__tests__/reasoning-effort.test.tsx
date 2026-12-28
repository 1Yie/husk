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

	test('each higher tier has a longer resting tail and Off has none', () => {
		const stops = ['Off', 'Minimal', 'Low', 'Medium', 'High', 'Xhigh', 'Max'];
		const widths = stops.map((_, value) => {
			const { container, unmount } = render(
				<ReasoningEffort value={value} stops={stops} />
			);
			const width = Math.max(
				...Array.from(
					container.querySelectorAll<HTMLElement>('[data-effort-wave] > span'),
					(el) => (el.textContent ?? '').split('\n')[1].trim().length
				)
			);
			unmount();
			return width;
		});
		expect(widths[0]).toBe(0);
		for (let i = 1; i < widths.length; i++)
			expect(widths[i]).toBeGreaterThan(widths[i - 1]);
	});

	test('a speed change leaves the wave and selected tier mounted', () => {
		const onChange = vi.fn();
		const { container, rerender } = render(
			<ReasoningEffort value={2} onChange={onChange} />
		);
		const wave = container.querySelector('[data-effort-wave]');
		expect(wave).toHaveAttribute('aria-hidden', 'true');
		for (const accent of ['purple', 'ultra', 'blue'] as const) {
			rerender(
				<ReasoningEffort value={2} accent={accent} onChange={onChange} />
			);
			expect(container.firstChild).toHaveAttribute('data-accent', accent);
			expect(container.querySelector('[data-effort-wave]')).toBe(wave);
			expect(screen.getByRole('slider')).toHaveAttribute('aria-valuenow', '2');
		}
		expect(onChange).not.toHaveBeenCalled();
	});

	test('restoring Fast skips the sweep, changing speed plays it once', () => {
		const { container, rerender } = render(<ReasoningEffort accent="purple" />);
		const sweep = () => container.querySelector('[data-speed-sweep]');
		expect(sweep()).toBeNull();
		rerender(<ReasoningEffort accent="ultra" />);
		expect(sweep()!.children).toHaveLength(2);
		fireEvent.animationEnd(sweep()!.firstChild!);
		expect(sweep()).toBeInTheDocument();
		fireEvent.animationEnd(sweep()!);
		rerender(<ReasoningEffort accent="ultra" value={2} />);
		expect(sweep()).toBeNull();
	});

	test.each(['purple', 'ultra'] as const)(
		'repeats %s meteors at random intervals only while visible',
		(accent) => {
			vi.useFakeTimers();
			const random = vi.spyOn(Math, 'random').mockReturnValue(0);
			try {
				const { container, rerender, unmount } = render(
					<ReasoningEffort accent={accent} effectsEnabled={false} />
				);
				const sweep = () => container.querySelector('[data-speed-sweep]');
				act(() => vi.advanceTimersByTime(7000));
				expect(sweep()).toBeNull();
				rerender(<ReasoningEffort accent={accent} />);
				act(() => vi.advanceTimersByTime(1299));
				expect(sweep()).toBeNull();
				act(() => vi.advanceTimersByTime(1));
				const first = sweep()!;
				expect(first.children).toHaveLength(1);
				random.mockReturnValue(0.75);
				act(() => vi.advanceTimersByTime(299));
				expect(container.querySelectorAll('[data-speed-sweep]')).toHaveLength(
					1
				);
				act(() => vi.advanceTimersByTime(1));
				const shots = container.querySelectorAll<HTMLElement>(
					'[data-speed-sweep="ambient"]'
				);
				expect(shots).toHaveLength(2);
				expect(shots[0]).toBe(first);
				expect(shots[1].style.getPropertyValue('--flight')).not.toBe(
					shots[0].style.getPropertyValue('--flight')
				);
				expect(shots[1].textContent).not.toBe(first.textContent);
				fireEvent.animationEnd(first);
				expect(sweep()).toBe(shots[1]);
				act(() => vi.advanceTimersByTime(1299));
				expect(container.querySelectorAll('[data-speed-sweep]')).toHaveLength(
					1
				);
				rerender(<ReasoningEffort accent="blue" />);
				expect(sweep()).toHaveAttribute('data-speed-sweep', 'switch');
				expect(sweep()!.children).toHaveLength(2);
				expect(container.querySelectorAll('[data-speed-sweep]')).toHaveLength(
					1
				);
				fireEvent.animationEnd(sweep()!);
				act(() => vi.advanceTimersByTime(7000));
				expect(sweep()).toBeNull();
				rerender(<ReasoningEffort accent={accent} />);
				fireEvent.animationEnd(sweep()!);
				unmount();
				expect(vi.getTimerCount()).toBe(0);
			} finally {
				random.mockRestore();
				vi.useRealTimers();
			}
		}
	);

	test('waits for the popup before moving and stops the clock on unmount', () => {
		vi.useFakeTimers();
		try {
			const { container, rerender, unmount } = render(
				<ReasoningEffort effectsEnabled={false} />
			);
			const wave = () =>
				container.querySelector('[data-effort-wave]')?.textContent;
			const initial = wave();
			act(() => vi.advanceTimersByTime(320));
			expect(wave()).toBe(initial);
			rerender(<ReasoningEffort effectsEnabled />);
			act(() => vi.advanceTimersByTime(320));
			expect(wave()).not.toBe(initial);
			unmount();
			expect(vi.getTimerCount()).toBe(0);
		} finally {
			vi.useRealTimers();
		}
	});

	test('drag previews are local, cancellation restores the tier and release commits once', () => {
		const onChange = vi.fn();
		const notify = vi.fn();
		render(
			<ReasoningEffort
				value={1}
				onChange={onChange}
				onDraggingChange={notify}
			/>
		);
		const slider = screen.getByRole('slider');
		vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(
			new DOMRect(0, 0, 264, 72)
		);
		const down = () =>
			fireEvent.pointerDown(slider, { button: 0, clientX: 12, pointerId: 1 });
		down();
		fireEvent.pointerMove(slider, { clientX: 280, pointerId: 1, buttons: 1 });
		expect(slider).toHaveAttribute('aria-valuenow', '3');
		fireEvent.pointerCancel(slider, { pointerId: 1 });
		expect(slider).toHaveAttribute('aria-valuenow', '1');
		expect(onChange).not.toHaveBeenCalled();
		down();
		fireEvent.pointerUp(slider, { clientX: 280, pointerId: 1 });
		fireEvent.lostPointerCapture(slider, { pointerId: 1 });
		expect(onChange.mock.calls).toEqual([[3]]);
		expect(notify.mock.calls).toEqual([[true], [false], [true], [false]]);
	});

	test.each(['blur', 'Escape', 'missed release', 'unmount'])(
		'%s ends the effort preview without selecting a tier',
		(reason) => {
			const change = vi.fn();
			const notify = vi.fn();
			const { unmount } = render(
				<ReasoningEffort onChange={change} onDraggingChange={notify} />
			);
			const slider = screen.getByRole('slider');
			vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(
				new DOMRect(0, 0, 264, 72)
			);
			const release = vi.fn();
			Object.defineProperties(slider, {
				hasPointerCapture: { value: (id: number) => id === 5 },
				releasePointerCapture: { value: release },
			});
			const point = { pointerId: 5, button: 0, clientX: 250 };
			fireEvent.pointerDown(slider, { ...point, buttons: 1, isPrimary: true });
			expect(slider).toHaveAttribute('aria-valuenow', '3');
			fireEvent.pointerMove(window, { pointerId: 9, buttons: 0 });
			expect(notify.mock.calls).toEqual([[true]]);
			if (reason === 'blur') fireEvent.blur(window);
			if (reason === 'Escape') fireEvent.keyDown(slider, { key: 'Escape' });
			if (reason === 'missed release')
				fireEvent.pointerMove(window, { ...point, buttons: 0 });
			if (reason === 'unmount') unmount();
			else {
				fireEvent.pointerUp(slider, point);
				expect(slider).toHaveAttribute('aria-valuenow', '1');
			}
			expect(release).toHaveBeenCalledExactlyOnceWith(5);
			expect(notify.mock.calls).toEqual([[true], [false]]);
			expect(change).not.toHaveBeenCalled();
		}
	);

	test('a failed capture leaves no active gesture or preview', () => {
		const notify = vi.fn();
		const change = vi.fn();
		render(<ReasoningEffort onChange={change} onDraggingChange={notify} />);
		const slider = screen.getByRole('slider');
		Object.defineProperty(slider, 'setPointerCapture', {
			value: () => {
				throw new DOMException('expired pointer', 'NotFoundError');
			},
		});
		fireEvent.pointerDown(slider, { button: 0, pointerId: 4, isPrimary: true });
		expect(notify).not.toHaveBeenCalled();
		fireEvent.keyDown(slider, { key: 'ArrowRight' });
		expect(change).toHaveBeenCalledExactlyOnceWith(2);
	});

	test('keyboard uses only the supplied stops, including a single fixed tier', () => {
		const onChange = vi.fn();
		const { rerender } = render(
			<ReasoningEffort
				stops={['Off', 'Low', 'Max']}
				value={1}
				onChange={onChange}
			/>
		);
		const slider = screen.getByRole('slider');
		for (const key of ['Home', 'ArrowLeft', 'ArrowRight', 'End', 'ArrowUp']) {
			fireEvent.keyDown(slider, { key });
		}
		expect(onChange.mock.calls).toEqual([[0], [1], [2]]);
		rerender(
			<ReasoningEffort stops={['High']} value={0} onChange={onChange} />
		);
		expect(slider).toHaveAttribute('aria-valuetext', 'High');
		expect(slider).toHaveAttribute('aria-disabled', 'true');
	});
});
