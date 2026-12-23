import { commandLabel } from './commands';

export interface LeadingToken {
	/** Exact prefix inside the composer `text`, including trailing whitespace. */
	raw: string;
	/** Bare token without trailing whitespace (e.g. `"/computer"`, `"$review"`). */
	token: string;
	/** Visual label shown inside the chip pill. */
	label: string;
	kind: 'computer' | 'browser' | 'command' | 'skill';
	/** Remaining editable text after the token and its separating space. */
	rest: string;
}

const LEADING_TOKEN_RE =
	/^(\/[\p{L}\w.-]+(?::[\p{L}\w.-]+)?|\$[A-Za-z_][\w.-]*)[ \t]+/u;

/** Split a completed leading `/command ` or `$skill ` token off the composer
 *  text so it can render as a real bubble-styled chip without drifting the
 *  native textarea caret. Incomplete tokens without trailing whitespace stay
 *  editable in place. */
export function splitLeadingToken(value: string): LeadingToken | null {
	const match = LEADING_TOKEN_RE.exec(value);
	if (!match) return null;
	const [raw, token] = match;
	const rest = value.slice(raw.length);
	if (token.startsWith('$')) {
		return {
			raw,
			token,
			label: token.slice(1),
			kind: 'skill',
			rest,
		};
	}
	const name = token.slice(1);
	if (name === 'computer') {
		return {
			raw,
			token,
			label: commandLabel(name) ?? '电脑控制',
			kind: 'computer',
			rest,
		};
	}
	if (name === 'browser') {
		return {
			raw,
			token,
			label: commandLabel(name) ?? '内置浏览器',
			kind: 'browser',
			rest,
		};
	}
	return {
		raw,
		token,
		label: commandLabel(name) ?? token,
		kind: 'command',
		rest,
	};
}
