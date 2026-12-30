import type { Plugin } from 'vite';
import type { Plugin as RolldownPlugin } from 'rolldown';
import * as keyline from '@keyline-icons/react';
import toolCatalog from './tool-catalog.ts';

// The upstream library imports both its static controls and a lazy icon
// dictionary from Lucide. Keep the wire names, including category fallbacks.
// Limit the substitution to OpenUI components and the generated UI entry point.
const dynamicId = '\0husk:openui-icons';
const staticId = '\0husk:openui-controls';
export function openuiIcons(): Plugin {
	return {
		...iconImports(true),
		enforce: 'pre',
		config: () => ({
			optimizeDeps: { rolldownOptions: { plugins: [iconImports(false)] } },
		}),
	};
}
function iconImports(build: boolean) {
	return {
		name: 'husk-openui-keyline-memo',
		resolveId(source, importer) {
			if (
				!importer
					?.replaceAll('\\', '/')
					.match(
						/\/@openuidev\/react-ui\/dist\/(genui-lib\/index\.mjs$|components\/EditableTable\/)/
					)
			)
				return;
			if (source === 'lucide-react') return staticId;
			if (source === 'lucide-react/dynamicIconImports.mjs') return dynamicId;
		},
		async load(id) {
			if (id === staticId)
				return `export * from '@keyline-icons/react';
 export {CircleAlert as AlertCircle,DoubleCheck as CheckCheck} from '@keyline-icons/react';`;
			if (id !== dynamicId) return;
			const names: Record<string, string> = {
				'alert-circle': 'CircleAlert',
				'check-check': 'DoubleCheck',
				'check-circle': 'CircleCheck',
				'check-circle-2': 'CircleCheck',
			};
			for (const key of Object.keys(keyline)) {
				if (key.endsWith('Icon')) continue;
				const name = key
					.replace(/([a-z0-9])([A-Z])/g, '$1-$2')
					.replace(/([A-Z])([A-Z][a-z])/g, '$1-$2')
					.replace(/([a-zA-Z])(\d+)/g, '$1-$2')
					.toLowerCase();
				names[name] = key;
			}
			// Keep the whole dynamic set out of the desktop's startup chunk.
			const target = build
				? (await this.resolve('@keyline-icons/react'))!.id + '?openui'
				: '@keyline-icons/react';
			// IconWrapper passes cache hits directly to a React state setter.
			// A bare Keyline function would run as an updater and leave a JSX
			// element in state. Memo components are non-callable component types.
			return `import { memo } from 'react';
const names = ${JSON.stringify(names)};
const icons = new Map();
export default Object.fromEntries(Object.entries(names).map(([name, key]) => [
  name, async () => {
    const component = (await import(${JSON.stringify(target)}))[key];
    if (!component) return {};
    if (!icons.has(key)) icons.set(key, memo(component));
    return { default: icons.get(key) };
  }
]));`;
		},
	} satisfies RolldownPlugin;
}
export default { ...toolCatalog, plugins: [openuiIcons()] };
