import { findRelease, type ReleaseHighlight } from './releases';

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

/**
 * Decide whether the current version's highlight card should be displayed.
 * Returns the release to show, or `null` when it was already seen or has no
 * highlights configured. When a version has no highlights, callers should
 * record it as seen so future upgrades remain cleanly tracked.
 */
export function resolveWhatsNewRelease(
	currentVersion: string,
	lastSeen: string | null = readLastSeenVersion()
): { release: ReleaseHighlight | null; shouldRecordSilently: boolean } {
	const current = currentVersion.trim();
	if (!current) return { release: null, shouldRecordSilently: false };
	if (lastSeen === current) {
		return { release: null, shouldRecordSilently: false };
	}
	const release = findRelease(current) ?? null;
	return { release, shouldRecordSilently: release === null };
}
