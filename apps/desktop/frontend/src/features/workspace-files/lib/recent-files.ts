import { preferences } from '@/lib/desktop-preferences';

const KEY = 'husk.recent-files.v1';
interface Recent {
	root: string;
	path: string;
}
function parse(raw: string | null): Recent[] {
	try {
		const rows: unknown = JSON.parse(raw ?? '[]');
		if (Array.isArray(rows))
			return rows
				.filter(
					(row) =>
						typeof row?.root === 'string' &&
						typeof row?.path === 'string' &&
						!row.path
							.split(/[\\/]/)
							.some((part: string) => !part || part === '..' || part === '.')
				)
				.slice(0, 60);
	} catch {
		/* A malformed preference must not prevent file previews. */
	}
	return [];
}

export function rememberFile(root: string, path: string) {
	if (!root || !path) return;
	const edit = (raw: string | null) =>
		JSON.stringify(
			[
				{ root, path },
				...parse(raw).filter(
					(file) => file.root !== root || file.path !== path
				),
			].slice(0, 60)
		);
	try {
		preferences.setItem(
			KEY,
			edit(preferences.getItem(KEY)),
			new Map([[JSON.stringify([root, path]), edit]])
		);
	} catch {
		/* Storage may be disabled in browser previews. */
	}
}
export function recentFiles(root: string) {
	try {
		return parse(preferences.getItem(KEY))
			.filter((file) => file.root === root)
			.map((file) => file.path);
	} catch {
		return [];
	}
}
