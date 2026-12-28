import { createRef } from 'react';
import { render } from '@testing-library/react';
import { expect, test } from 'vitest';
import { TokenMirror, isMentionQuery } from '../token-mirror';

test.each([
	[
		'/remember 先看 @src/foo.ts，结合 $review。',
		['/remember', '@src/foo.ts', '$review'],
	],
	[
		'/plugin:format 参数 @pkg/@scope/main.rs',
		['/plugin:format', '@pkg/@scope/main.rs'],
	],
	['/usr/local/bin a@b.com $5 /diff // @@ $$', ['/diff']],
	[
		'/compact /remember\n@README.md\n$check-list',
		['/compact', '/remember', '@README.md', '$check-list'],
	],
	[
		'@Applications/IntelliJ IDEA.app/Contents/CodeResources',
		['@Applications/IntelliJ IDEA.app/Contents/CodeResources'],
	],
	['看看 @README.md 支持 iOS/Android', ['@README.md']],
	['看看 @src/foo.ts 和 a/b', ['@src/foo.ts']],
] as const)(
	'mirrors the editable text without widening tokens: %s',
	(value, tokens) => {
		const ref = createRef<HTMLDivElement>();
		render(<TokenMirror value={value} mirrorRef={ref} />);
		expect(ref.current?.textContent).toBe(value + '\u200b');
		expect(
			Array.from(ref.current!.querySelectorAll('span'), (el) => el.textContent)
		).toEqual(tokens);
	}
);

test('highlights picked @file mentions containing spaces exactly', () => {
	const value = '检查 @My Folder/report final.pdf 然后总结';
	const ref = createRef<HTMLDivElement>();
	render(
		<TokenMirror
			value={value}
			mirrorRef={ref}
			knownMentions={['@My Folder/report final.pdf']}
		/>
	);
	expect(ref.current?.textContent).toBe(value + '\u200b');
	expect(
		Array.from(ref.current!.querySelectorAll('span'), (el) => el.textContent)
	).toEqual(['@My Folder/report final.pdf']);
});

test('paths and punctuation do not keep unrelated pickers open', () => {
	expect(isMentionQuery('/', 'usr/local')).toBe(false);
	expect(isMentionQuery('@', 'src/README.md，继续')).toBe(false);
	expect(isMentionQuery('@', 'src/@scope/file')).toBe(true);
	expect(isMentionQuery('/', 'plugin:')).toBe(true);
});
