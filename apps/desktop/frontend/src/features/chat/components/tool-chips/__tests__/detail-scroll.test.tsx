import { act, fireEvent, screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import { ToolChips } from '../index';
import { renderWithProviders } from '@/test/render';
import { TestResizeObserver } from '@/test/dom';

/** jsdom computes no geometry, so the widths a real box would report are
 *  defined here and the observers are asked to deliver their callback. */
function measure(
	el: HTMLElement,
	size: { scrollWidth?: number; clientWidth?: number; scrollLeft?: number }
) {
	for (const [key, value] of Object.entries(size))
		Object.defineProperty(el, key, {
			configurable: true,
			writable: true,
			value,
		});
}

test('a detail that overflows sideways turns its edge shadows on', () => {
	renderWithProviders(
		<ToolChips
			rows={[
				{
					id: 'bash-1',
					label: 'bash',
					chip: '{"command":"ls"}',
					status: 'done',
					detail: ['── exit 0 `ls` ──\n' + 'x'.repeat(400)],
				},
			]}
		/>
	);
	fireEvent.click(screen.getByRole('button', { name: /已运行/ }));
	const right = document.querySelector('[data-x-shadow="right"]');
	const left = document.querySelector('[data-x-shadow="left"]');
	expect(right).not.toBeNull();
	expect(left).toHaveAttribute('data-on', 'false');
	expect(right).toHaveAttribute('data-on', 'false');

	const scroller = right!.parentElement!.querySelector(
		'[class*="overflow-x-auto"]'
	) as HTMLElement;
	measure(scroller, { scrollWidth: 900, clientWidth: 300, scrollLeft: 0 });
	// A wider line arriving is reported by the observer — no scroll event needed.
	act(() => TestResizeObserver.resize(scroller));
	expect(right).toHaveAttribute('data-on', 'true');
	expect(left).toHaveAttribute('data-on', 'false');

	// At the far end the right edge has nothing left to reveal.
	measure(scroller, { scrollLeft: 600 });
	fireEvent.scroll(scroller);
	expect(right).toHaveAttribute('data-on', 'false');
	expect(left).toHaveAttribute('data-on', 'true');
});

test('an inline diff body carries the same side shadows', () => {
	const diff = ['--- a/x.ts', '+++ b/x.ts', '@@ -1 +1 @@', '-a', '+b'].join(
		'\n'
	);
	renderWithProviders(
		<ToolChips
			rows={[
				{
					id: 'patch-1',
					label: 'fuzzy_patch',
					chip: '{"path":"x.ts"}',
					status: 'done',
					detail: [diff],
					uiType: 'diff',
				},
			]}
		/>
	);
	fireEvent.click(screen.getByRole('button', { name: /已局部修改/ }));
	expect(
		document.querySelectorAll('[data-x-shadow]').length
	).toBeGreaterThanOrEqual(2);
});
