import { act, render, screen, waitFor } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { TestIntersectionObserver } from '@/test/dom';
import { ReasoningBody } from '../reasoning-body';
import { MemoStreamdown } from '../markdown-stream';

const fence = (n: number) =>
	[
		'```js',
		...Array.from({ length: n }, (_, i) => 'const x' + i + ' = ' + i + ';'),
		'```',
	].join('\n');

test('answer fences render in full without folding while preserving code controls', () => {
	const answer = (n: number) => (
		<MemoStreamdown surface="answer" text={fence(n)} />
	);
	const { container, rerender } = render(answer(20));
	expect(screen.queryByText('展开全部代码')).toBeNull();
	rerender(answer(21));
	expect(screen.queryByRole('button', { name: '展开全部代码' })).toBeNull();
	const block = container.querySelector('[data-streamdown="code-block"]');
	expect(block).toHaveTextContent('x20');
	expect(screen.getByRole('button', { name: '复制代码' })).toBeTruthy();
});

test('chat shares code controls while table copy remains answer-only', () => {
	const text = '|a|b|\n|---|---|\n|1|2|\n\n' + fence(25);
	const { rerender, container } = render(
		<MemoStreamdown text={text} surface="answer" />
	);
	expect(screen.getByRole('button', { name: '复制表格' })).toBeTruthy();
	for (const surface of ['default', 'chat', 'tool', 'thinking'] as const) {
		rerender(<MemoStreamdown key={surface} text={text} surface={surface} />);
		expect(container.querySelector('table')).toBeTruthy();
		expect(screen.queryByRole('button', { name: '复制表格' })).toBeNull();
		expect(screen.queryByText('展开全部代码')).toBeNull();
		if (surface === 'default') {
			expect(container.querySelector('.husk-chat-code')).toBeNull();
		} else {
			expect(
				container
					.querySelector('.husk-chat-code [data-streamdown="code-block-body"]')
					?.getAttribute('style') ?? ''
			).not.toContain('400px');
		}
	}
});

test('both streaming and completed code keep distinct theme colours', async () => {
	for (const animating of [true, false]) {
		const { container, unmount } = render(
			<MemoStreamdown surface="answer" text={fence(2)} animating={animating} />
		);
		await waitFor(() =>
			expect(container.querySelector('.token.keyword')).toBeTruthy()
		);
		const token = container.querySelector<HTMLElement>('.token.keyword');
		const light = token?.style.getPropertyValue('--sdm-c');
		const dark = token?.style.getPropertyValue('--shiki-dark');
		expect(light).toBeTruthy();
		expect(dark).toBeTruthy();
		expect(light).not.toBe(dark);
		unmount();
	}
});

test('long reasoning continues on scroll without a load button', () => {
	const observe = vi
		.spyOn(TestIntersectionObserver.prototype, 'observe')
		.mockImplementation(function (this: TestIntersectionObserver, el) {
			this.targets.add(el);
		});
	const text = ['first', 'second', 'last']
		.map((label) => label + ' paragraph'.repeat(900))
		.join('\n\n');
	const { container } = render(<ReasoningBody text={text} />);
	expect(container).toHaveTextContent('second');
	expect(container).not.toHaveTextContent('last');
	expect(screen.queryByRole('button')).toBeNull();
	const end = observe.mock.calls.at(-1)![0];
	act(() => TestIntersectionObserver.intersect(end));
	expect(container).toHaveTextContent('last');
	expect(screen.queryByRole('button')).toBeNull();
});

test('the reasoning renderer retains compact prose and themed fences during streaming and replay', () => {
	const view = (animating: boolean) => (
		<ReasoningBody text={'Script:\n\n' + fence(25)} animating={animating} />
	);
	const { container, rerender } = render(view(true));
	for (const streaming of [true, false]) {
		rerender(view(streaming));
		expect(
			container.querySelector('.husk-thinking.husk-chat-code p')
		).toHaveTextContent('Script:');
		expect(screen.getByRole('button', { name: '复制代码' })).toBeTruthy();
		expect(screen.queryByRole('button', { name: '展开全部代码' })).toBeNull();
		expect(
			container.querySelector('[data-streamdown="code-block"]')
		).toHaveTextContent('x24');
	}
});
