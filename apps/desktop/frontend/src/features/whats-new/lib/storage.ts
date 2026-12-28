export const WHATS_NEW_STORAGE_KEY = 'husk.whats_new.last_seen_version';

export function readLastSeenVersion(): string | null {
	try {
		return localStorage.getItem(WHATS_NEW_STORAGE_KEY);
	} catch {
		return null;
	}
}

export function writeLastSeenVersion(version: string): void {
	const normalized = version.trim();
	if (!normalized) return;
	try {
		localStorage.setItem(WHATS_NEW_STORAGE_KEY, normalized);
	} catch {
		// Private/restricted webviews may block localStorage.
	}
}
