// Keep the initial spacer close to markdown.css until the real measurement
// takes over. Streamdown trims trailing newlines before building its line rows.
export const VISIBLE_CODE_LINES = 20;

// Stop after the first hidden line, even for a very large pasted file.
export function previewLineCount(code: string) {
	let end = code.length;
	while (end && code[end - 1] === '\n') end--;
	let lines = 1;
	for (let i = 0; i < end && lines <= VISIBLE_CODE_LINES; i++)
		if (code[i] === '\n') lines++;
	return lines;
}

// Approximate only the first spacer, before we have the measured height.
// Count rendered rows and gaps instead of charging for the raw length of
// table separators, image URLs and fenced sources. Avoid a Markdown parse
// for each offscreen item on history prepend.
const FENCE = /^ {0,3}(`{3,}|~{3,})\s*(\S*)/;
const TABLE_RULE = /^\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)*\|?$/;
const LIST_ITEM = /^\s*(?:[-+*]|\d+[.)])\s/;

export function estimateAnswerHeight(text: string, width?: number) {
	// Preserve the cheap path for ordinary single-paragraph answers.
	if (!text.includes('\n') && !/^\s*!\[/.test(text)) {
		return Math.min(520, 28 + Math.ceil(text.length / 72) * 22);
	}
	const lines = text.split(/\r?\n/);
	const columns = Math.max(16, Math.floor((width || 576) / 8));
	let height = 0;
	let prose = 0;
	const add = (size: number, gap = 12) => {
		height += size + (height ? gap : 0);
	};
	const flush = () => {
		if (prose) add(Math.ceil(prose / columns) * 25);
		prose = 0;
	};

	for (let i = 0; i < lines.length; i++) {
		const line = lines[i];
		const marker = FENCE.exec(line);
		if (!line.trim()) {
			flush();
		} else if (marker) {
			flush();
			const start = ++i;
			while (i < lines.length) {
				const end = FENCE.exec(lines[i]);
				if (
					end?.[1].startsWith(marker[1]) &&
					!lines[i].trim().slice(end[1].length)
				)
					break;
				i++;
			}
			let count = i - start;
			while (count > 1 && !lines[start + count - 1]) count--;
			count = Math.max(count, 1);
			const language = marker[2].toLowerCase();
			if (language === 'mermaid' || language === 'openui') add(240);
			else if (language === 'diff' || language === 'patch')
				add(36 + Math.min(420, count * 20));
			else
				add(
					54 +
						Math.min(count, VISIBLE_CODE_LINES) * 21 +
						(count > VISIBLE_CODE_LINES ? 27 : 0),
					14
				);
		} else if (
			line.includes('|') &&
			lines[i + 1]?.includes('|') &&
			TABLE_RULE.test(lines[i + 1].trim())
		) {
			flush();
			const start = ++i;
			while (lines[i + 1]?.includes('|')) i++;
			add(Math.min(400, (1 + i - start) * 37));
		} else if (/^\s*\$\$/.test(line)) {
			flush();
			if (
				!line
					.trimEnd()
					.slice(line.indexOf('$$') + 2)
					.endsWith('$$')
			) {
				while (i + 1 < lines.length) {
					if (lines[++i].trimEnd().endsWith('$$')) break;
				}
			}
			add(56);
		} else if (/^\s*!\[.*?\]\(/.test(line)) {
			flush();
			add(240);
		} else if (/^#{1,6}\s/.test(line)) {
			flush();
			add(25, 20);
		} else if (LIST_ITEM.test(line) || /^\s*>/.test(line)) {
			flush();
			add(Math.ceil(line.length / columns) * 25, 4);
		} else {
			prose += line.length;
		}
	}
	flush();
	return height || 25;
}
