import { fireEvent, render, screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import { TestResizeObserver } from '@/test/dom';
import { SidebarScroll } from '../sidebar-scroll';

function setup() {
	render(
		<SidebarScroll data-testid="viewport">
			<div data-testid="content">
				{['husk', 'korei'].map((name) => (
					<div key={name}>
						<div className="sidebar-heading">{name}</div>
						<div>sessions</div>
					</div>
				))}
			</div>
		</SidebarScroll>
	);
	const viewport = screen.getByTestId('viewport');
	const content = screen.getByTestId('content');
	Object.defineProperties(viewport, {
		clientHeight: { value: 100, configurable: true },
		scrollHeight: { value: 100, configurable: true },
	});
	return { viewport, content };
}

test('only clipped edges fade, including after loading a page or resizing', () => {
	const { viewport, content } = setup();
	TestResizeObserver.resize(content);
	expect(viewport).not.toHaveAttribute('data-fade-top');
	expect(viewport).not.toHaveAttribute('data-fade-bottom');
	Object.defineProperty(viewport, 'scrollHeight', { value: 250 });
	TestResizeObserver.resize(content);
	expect(viewport).not.toHaveAttribute('data-fade-top');
	expect(viewport).toHaveAttribute('data-fade-bottom');
	fireEvent.scroll(viewport, { target: { scrollTop: 80 } });
	expect(viewport).toHaveAttribute('data-fade-top');
	expect(viewport).toHaveAttribute('data-fade-bottom');
	fireEvent.scroll(viewport, { target: { scrollTop: 149.75 } });
	expect(viewport).toHaveAttribute('data-fade-top');
	expect(viewport).not.toHaveAttribute('data-fade-bottom');
	Object.defineProperty(viewport, 'clientHeight', { value: 260 });
	TestResizeObserver.resize(viewport);
	expect(viewport).not.toHaveAttribute('data-fade-top');
	expect(viewport).not.toHaveAttribute('data-fade-bottom');
});

test('the viewport keeps both fades as adjacent sticky groups change places', () => {
	const { viewport } = setup();
	Object.defineProperty(viewport, 'scrollHeight', { value: 400 });
	for (const top of [1, 99, 100, 101, 230, 101, 100, 99, 1]) {
		fireEvent.scroll(viewport, { target: { scrollTop: top } });
		expect(viewport).toHaveAttribute('data-fade-top');
		expect(viewport).toHaveAttribute('data-fade-bottom');
	}
	fireEvent.scroll(viewport, { target: { scrollTop: -5 } });
	expect(viewport).not.toHaveAttribute('data-fade-top');
});
