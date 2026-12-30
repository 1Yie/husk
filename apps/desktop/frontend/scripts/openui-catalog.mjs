// The Rust host has no JS runtime. Ship the small positional contract, not the
// whole SDK prompt (which would also override the agent's response format).
import {
	openuiLibrary,
	openuiChatLibrary,
} from '@openuidev/react-ui/genui-lib';
import { readFileSync, writeFileSync } from 'node:fs';

const output = new URL(
	'../../../../crates/host/assets/openui-signatures.txt',
	import.meta.url
);
const components = {
	...openuiChatLibrary.components,
	...openuiLibrary.components,
};
const signatures =
	Object.keys(components)
		.sort()
		.map((name) => {
			const fields = Object.entries(components[name].props.shape).map(
				([key, schema]) => key + (schema.isOptional() ? '?' : '')
			);
			return name + '(' + fields.join(',') + ')';
		})
		.join(' ') + '\n';

if (process.argv.includes('--check')) {
	if (readFileSync(output, 'utf8') !== signatures)
		throw Error(
			'Run node scripts/openui-catalog.mjs to sync OpenUI signatures'
		);
} else writeFileSync(output, signatures);
