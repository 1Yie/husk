import { pluginTokenLabel } from '@/features/plugins/message';
import { commandLabel, findCommand } from './commands';

export interface LeadingToken {
	/** Exact prefix inside the composer `text`, including trailing whitespace. */
	raw: string;
	/** Bare token without trailing whitespace (e.g. `"/computer"`, `"$review"`). */
	token: string;
	/** Visual label shown inside the chip pill. */
	label: string;
	kind: 'plugin' | 'computer' | 'browser' | 'command' | 'skill';
	/** Remaining editable text after the token and its separating space. */
	rest: string;
}

export interface KnownLeadingTokens {
	pluginCommands?: readonly string[];
	pluginLabels?: ReadonlyMap<string, string>;
	skills?: readonly string[];
}

const LEADING_TOKEN_RE =
	/^(@plugin:[\w-]{1,64}|\/[\p{L}\w.-]+(?::[\p{L}\w.-]+)?|\$[A-Za-z_][\w.-]*)[ \t]+/u;

/** Split a completed leading `/command ` or `$skill ` token off the composer
 *  text so it can render as a real bubble-styled chip without drifting the
 *  native textarea caret. Only known builtins, plugin commands and skills are
 *  promoted so inserting `/` in front of prose never turns words into chips. */
export function splitLeadingToken(
	value: string,
	known?: KnownLeadingTokens
): LeadingToken | null {
	const match = LEADING_TOKEN_RE.exec(value);
	if (!match) return null;
	const [raw, token] = match;
	const rest = value.slice(raw.length);
	const plugin = pluginTokenLabel(token, known?.pluginLabels?.get(token));
	if (plugin) return { raw, token, label: plugin, kind: 'plugin', rest };
	if (token.startsWith('$')) {
		const name = token.slice(1);
		if (!known?.skills?.includes(name)) return null;
		return {
			raw,
			token,
			label: name,
			kind: 'skill',
			rest,
		};
	}
	const name = token.slice(1);
	if (name === 'computer' || name === '电脑控制') {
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
	const isKnownCommand =
		Boolean(findCommand(name)) ||
		name === 'forget' ||
		Boolean(known?.pluginCommands?.includes(name));
	const isKnownSkill = Boolean(known?.skills?.includes(name));
	if (!isKnownCommand && !isKnownSkill) return null;
	return {
		raw,
		token,
		label: commandLabel(name) ?? token,
		kind: isKnownCommand ? 'command' : 'skill',
		rest,
	};
}
