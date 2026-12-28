import type { JSX, RefObject } from 'react';
import { TOKEN_MIRROR_HIGHLIGHT } from '@/lib/theme';

// Keep these spans inline and unpadded. A border, icon or heavier font would
// move the text away from the native textarea's caret and selection.
const TOKEN_STYLE = TOKEN_MIRROR_HIGHLIGHT;

const tokenEnd = /[\s`，。！？、；：,;）)]/;
const pathContinuation =
	/^[ \t]+(?:[A-Za-z0-9._-]+(?:[ \t]+[A-Za-z0-9._-]+)*\/[A-Za-z0-9._/-]*)+/;
const commandName = /^[\p{L}\w.-]+(?::[\p{L}\w.-]*)?$/u;
const skillName = /^[A-Za-z_][\w.-]*$/;

export function isMentionQuery(trigger: string, query: string) {
	if (!query) return true;
	if (trigger === '@') return !tokenEnd.test(query);
	return (trigger === '/' ? commandName : skillName).test(query);
}

function matchKnownMention(
	text: string,
	start: number,
	knownMentions?: readonly string[]
): number {
	if (!knownMentions?.length) return 0;
	let best = 0;
	for (const candidate of knownMentions) {
		if (!candidate.startsWith('@') || candidate.length <= best) continue;
		if (!text.startsWith(candidate, start)) continue;
		const after = text[start + candidate.length];
		if (after === undefined || tokenEnd.test(after)) {
			best = candidate.length;
		}
	}
	return best;
}

function highlightComposerTokens(
	text: string,
	knownMentions?: readonly string[]
) {
	const nodes: (string | JSX.Element)[] = [];
	let last = 0;
	// Preserve doubled @/$ escapes
	// and leave punctuation, command arguments and absolute paths as prose.
	for (const match of text.matchAll(/(^|\s)(@+|\$+|\/)(\S+)/g)) {
		const [, boundary, prefix, word] = match;
		const start = match.index + boundary.length + prefix.length - 1;
		if (start < last) continue;
		const trigger = prefix[0];
		if (word.startsWith(trigger)) continue;

		if (trigger === '@') {
			const knownLen = matchKnownMention(text, start, knownMentions);
			if (knownLen > 0) {
				const end = start + knownLen;
				nodes.push(text.slice(last, start));
				nodes.push(
					<span key={start} className={TOKEN_STYLE}>
						{text.slice(start, end)}
					</span>
				);
				last = end;
				continue;
			}
		}

		const query = word.split(tokenEnd, 1)[0].replace(/[.!?]+$/, '');
		if (!query || !isMentionQuery(trigger, query)) continue;
		let end = start + 1 + query.length;
		// Keep pasted/typed `@dir/App Name.app/Contents/...` highlighted as one
		// path when the space is followed by a slash-delimited continuation.
		if (trigger === '@' && query.includes('/')) {
			const ext = pathContinuation.exec(text.slice(end));
			if (ext) {
				end += ext[0].replace(/[.!?]+$/, '').length;
			}
		}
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
	knownMentions,
}: {
	value: string;
	mirrorRef: RefObject<HTMLDivElement | null>;
	plain?: boolean;
	knownMentions?: readonly string[];
}) {
	return (
		<div
			ref={mirrorRef}
			aria-hidden
			className="pointer-events-none absolute inset-0 overflow-hidden px-2 pt-1
				text-[14px] leading-relaxed break-words whitespace-pre-wrap
				text-neutral-900 select-none"
		>
			{plain ? value : highlightComposerTokens(value, knownMentions)}
			{'\u200B'}
		</div>
	);
}
