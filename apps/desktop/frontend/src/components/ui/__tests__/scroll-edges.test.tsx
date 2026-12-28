import { useRef } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import { TestResizeObserver } from '@/test/dom';
import { ScrollBody, ScrollShadowsX } from '../scroll-edges';

test('ScrollBody scales top and bottom shadow opacity continuously across the 24px edge zone', () => {
	render(
		<ScrollBody data-testid="scroller">
			<div data-testid="content">rows</div>
		</ScrollBody>
	);
	const scroller = screen.getByTestId('scroller');
	const frame = scroller.parentElement!;
	Object.defineProperties(scroller, {
		clientHeight: { value: 100, configurable: true },
		scrollHeight: { value: 300, configurable: true },
	});
	TestResizeObserver.resize(scroller);

	expect(frame.style.getPropertyValue('--scroll-shadow-top')).toBe('0.000');
	expect(frame.style.getPropertyValue('--scroll-shadow-bottom')).toBe('1.000');

	// Scrolling 12px down ramps top shadow to 50% instead of snapping from 0 to 1.
	fireEvent.scroll(scroller, { target: { scrollTop: 12 } });
	expect(frame.style.getPropertyValue('--scroll-shadow-top')).toBe('0.500');
	expect(frame.style.getPropertyValue('--scroll-shadow-bottom')).toBe('1.000');

	// Approaching the bottom ramps bottom shadow smoothly back down.
	fireEvent.scroll(scroller, { target: { scrollTop: 194 } });
	expect(frame.style.getPropertyValue('--scroll-shadow-top')).toBe('1.000');
	expect(frame.style.getPropertyValue('--scroll-shadow-bottom')).toBe('0.250');

	// Rubber-band overscroll past top stays at 0.
	fireEvent.scroll(scroller, { target: { scrollTop: -12 } });
	expect(frame.style.getPropertyValue('--scroll-shadow-top')).toBe('0.000');
});

test('ScrollShadowsX scales horizontal shadow opacity proportionally with scrollLeft', () => {
	function HorizontalBox() {
		const ref = useRef<HTMLDivElement>(null);
		return (
			<div className="relative" data-testid="x-frame">
				<div ref={ref} data-testid="x-scroller">
					wide
				</div>
				<ScrollShadowsX scrollRef={ref} />
			</div>
		);
	}
	render(<HorizontalBox />);
	const scroller = screen.getByTestId('x-scroller');
	const frame = screen.getByTestId('x-frame');
	const left = frame.querySelector<HTMLElement>('[data-x-shadow="left"]')!;
	const right = frame.querySelector<HTMLElement>('[data-x-shadow="right"]')!;
	Object.defineProperties(scroller, {
		clientWidth: { value: 100, configurable: true },
		scrollWidth: { value: 300, configurable: true },
	});
	fireEvent.scroll(scroller, { target: { scrollLeft: 6 } });
	expect(left.style.getPropertyValue('--x-shadow-opacity')).toBe('0.250');
	expect(right.style.getPropertyValue('--x-shadow-opacity')).toBe('1.000');
});
