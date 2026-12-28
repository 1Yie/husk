// A submitted prompt travels as one text payload: the typed text, then one
// marker block per attachment. The chat stream strips the same markers out of
// user bubbles. This module is the one place that knows the layout — submit
// builds it, and a queued row's 编辑 takes it apart again.

import type { Attachment } from '@/lib/agent-ipc/index';

/** An attachment recovered from a payload. `kind` is the marker it came from;
 *  the content is never read back from the payload — it is re-read by `path`. */
export interface QueuedAttachmentRef {
	path: string;
	kind: 'text' | 'image' | 'binary';
}

export interface SplitQueuedPayload {
	text: string;
	paths: QueuedAttachmentRef[];
}

/** Compute a backtick fence strictly longer than any backtick run in `body`
 *  (minimum 3) so Markdown files containing ``` code blocks never prematurely
 *  close `<attached-file>` blocks. */
function backtickFence(body: string): string {
	let longest = 0;
	let run = 0;
	for (let i = 0; i < body.length; i++) {
		if (body.charCodeAt(i) === 96) {
			run++;
			if (run > longest) longest = run;
		} else {
			run = 0;
		}
	}
	return '`'.repeat(Math.max(3, longest + 1));
}

/** One whole block per match, each opening on a paragraph break. A text block
 *  uses a dynamic backtick fence (3+ backticks) matched via backreference `\2`
 *  so embedded ``` code blocks inside attached Markdown files stay intact. */
const BLOCK =
	/\n\n(?:<attached-file path="([^"]+)">\n(`{3,})\n(?:[\s\S]*?\n)?\2(?=\n\n|$)|<attached-image path="([^"]+)"(?: name="[^"]*")?\/>|\[attached binary: (.+?) — binary file, not inlined\])/g;

/** The prompt a composer submission sends: trimmed text, then one block per attachment. */
export function buildPayload(text: string, attachments: Attachment[]): string {
	const blocks = attachments
		.map((a) => {
			const safePath = a.path.replace(/"/g, '');
			if (a.kind === 'text' && a.content != null) {
				const body = `${a.content}${a.truncated ? '\n… (truncated)' : ''}`;
				const fence = backtickFence(body);
				return `\n\n<attached-file path="${safePath}">\n${fence}\n${body}\n${fence}`;
			}
			if (a.kind === 'image') {
				return `\n\n<attached-image path="${safePath}" name="${a.name.replace(/"/g, '')}"/>`;
			}
			return `\n\n[attached binary: ${safePath} — binary file, not inlined]`;
		})
		.join('');
	return `${text.trim()}${blocks}`;
}

/** Inverse of `buildPayload`: the typed text plus the files its blocks name.
 *  A payload without markers is all text. */
export function splitQueuedPayload(payload: string): SplitQueuedPayload {
	const matches = Array.from(payload.matchAll(BLOCK));
	const text = payload.slice(0, matches[0]?.index ?? payload.length);
	const paths: QueuedAttachmentRef[] = matches.map((m) => {
		const [, file, , image, binary] = m;
		if (file !== undefined) return { path: file, kind: 'text' };
		if (image !== undefined) return { path: image, kind: 'image' };
		return { path: binary ?? '', kind: 'binary' };
	});
	return { text, paths };
}

/** `list` with `item` spliced in at `index`; an index past the end appends. */
export function insertAt(
	list: string[],
	index: number,
	item: string
): string[] {
	return [...list.slice(0, index), item, ...list.slice(index)];
}

/** What a queued row previews: the first line of the typed text, how many
 *  lines follow it, and the files its blocks name (by base name). */
export function queuedPreview(payload: string) {
	const { text, paths } = splitQueuedPayload(payload);
	const lines = text.trim().split('\n');
	return {
		head: lines[0],
		moreLines: lines.length - 1,
		paths: paths.map((p) => ({
			...p,
			name: p.path.split('/').pop() ?? p.path,
		})),
	};
}
