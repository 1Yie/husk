import { catalog } from './catalog';

const defaults = catalog.map(({ id, name, capabilities, settings }) => {
	const command = capabilities.commands[0];
	const template = command.action.slice('prompt:'.length);
	return {
		token: '/' + id + ':' + command.name,
		name,
		prompt: template.replace('{{settings.language}}', settings.language),
	};
});

// Use stable identifiers even when the plugin has been disabled or removed.
export function pluginTokenLabel(token: string, displayName?: string) {
	if (/^@plugin:[\w-]{1,64}$/.test(token))
		return displayName?.trim() || token.slice(8);
	if (!/^\/[\w-]{1,64}:[\w-]{1,64}$/.test(token)) return;
	return (
		displayName?.trim() ||
		defaults.find((p) => p.token === token)?.name ||
		token
	);
}

// The fence is longer than any run of backticks in the plugin template.
// Read only the first closing fence so arguments may contain arbitrary Markdown.
const header =
	/^The user invoked the `(\/[\w-]{1,64}:[\w-]{1,64})` plugin command\. Follow these instructions:\n(`{3,})\n/;
export function pluginUserText(text: string): string {
	const match = header.exec(text);
	if (match) {
		const end = '\n' + match[2];
		const at = text.indexOf(end, match[0].length);
		if (at === -1) return text;
		const tail = text.slice(at + end.length);
		if (!tail) return match[1];
		if (!tail.startsWith('\n\n')) return text;
		return tail.length === 2 ? match[1] : match[1] + ' ' + tail.slice(2);
	}
	// Old built-in snapshots have no command identity. Recognize only the
	// complete default template, never partial matches in ordinary prose.
	for (const { prompt, token } of defaults) {
		if (text === prompt) return token;
		if (text.startsWith(prompt + '\n\n'))
			return token + ' ' + text.slice(prompt.length + 2);
	}
	return text;
}
