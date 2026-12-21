import type { JSX, RefObject } from 'react';
import { TOKEN_MIRROR_HIGHLIGHT } from '@/lib/theme';

// Keep these spans inline and unpadded. A border, icon or heavier font would
// move the text away from the native textarea's caret and selection.
const TOKEN_STYLE = TOKEN_MIRROR_HIGHLIGHT;

const tokenEnd = /[\s`，。！？、；：,;）)]/;
const commandName = /^[\p{L}\w.-]+(?::[\p{L}\w.-]*)?$/u;
const skillName = /^[A-Za-z_][\w.-]*$/;

export function isMentionQuery(trigger: string, query: string) {
	if (!query) return true;
	if (trigger === '@') return !tokenEnd.test(query);
	return (trigger === '/' ? commandName : skillName).test(query);
}

function highlightComposerTokens(text: string) {
	const nodes: (string | JSX.Element)[] = [];
	let last = 0;
	// Preserve doubled @/$ escapes
	// and leave punctuation, command arguments and absolute paths as prose.
	for (const match of text.matchAll(/(^|\s)(@+|\$+|\/)(\S+)/g)) {
		const [, boundary, prefix, word] = match;
		const start = match.index + boundary.length + prefix.length - 1;
		const trigger = prefix[0];
		if (word.startsWith(trigger)) continue;
		const query = word.split(tokenEnd, 1)[0].replace(/[.!?]+$/, '');
		if (!query || !isMentionQuery(trigger, query)) continue;
		const end = start + 1 + query.length;
		nodes.push(text.slice(last, start));
		nodes.push(
			<span key={start} className={TOKEN_STYLE}>
				{text.slice(start, end)}
			</span>
		);
		last = end;
	}
	nodes.push(text.slice(last));
	return nodes;
}

export function TokenMirror({
	value,
	mirrorRef,
	plain,
}: {
	value: string;
	mirrorRef: RefObject<HTMLDivElement | null>;
	plain?: boolean;
}) {
	return (
		<div
			ref={mirrorRef}
			aria-hidden
			className="pointer-events-none absolute inset-0 overflow-hidden px-2 pt-1
				text-[14px] leading-relaxed break-words whitespace-pre-wrap
				text-neutral-900 select-none"
		>
			{plain ? value : highlightComposerTokens(value)}
			{'\u200B'}
		</div>
	);
}
