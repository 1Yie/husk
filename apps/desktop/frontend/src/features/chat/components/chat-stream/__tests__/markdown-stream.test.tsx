import { render } from '@testing-library/react';
import { expect, test } from 'vitest';
import { MemoStreamdown } from '../markdown-stream';

test('a burst of Chinese text fades in without a per-character queue', () => {
	const answer = (text: string) => (
		<MemoStreamdown text={text} animating streamFx="animate" />
	);
	const { container, rerender } = render(answer('开始'));
	rerender(answer('开始' + '这是一个很长的文本。'.repeat(100)));

	const words = container.querySelectorAll<HTMLElement>('[data-sd-animate]');
	const last = words[words.length - 1];
	expect(last.style.getPropertyValue('--sd-animation')).toBe('sd-blurIn');
	expect(last.style.getPropertyValue('--sd-duration')).toBe('150ms');
	expect(
		Array.from(words).every(
			(word) =>
				parseFloat(word.style.getPropertyValue('--sd-delay') || '0') === 0
		)
	).toBe(true);
});

test('a growing answer sheds animation spans and keeps rendering full Markdown', () => {
	const answer = (text: string) => (
		<MemoStreamdown surface="answer" text={text} animating streamFx="animate" />
	);
	const prefix = '## 结论\n\n';
	const { container, rerender } = render(answer(prefix + '先检查'));
	expect(container.querySelector('[data-sd-animate]')).not.toBeNull();

	const body = '这是持续输出的正文。'.repeat(500);
	rerender(answer(prefix + body));
	expect(container.querySelector('[data-sd-animate]')).toBeNull();
	expect(container.querySelector('h2')).toHaveTextContent('结论');
	expect(container.textContent).toContain(body);

	rerender(answer(prefix + body + '\n\n## 新增内容'));
	expect(container.querySelector('[data-sd-animate]')).toBeNull();
	expect(container.querySelectorAll('h2')[1]).toHaveTextContent('新增内容');
});
