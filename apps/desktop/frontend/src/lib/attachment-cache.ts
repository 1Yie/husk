// Bounded in-memory LRU cache of attachment image `data:` URLs.
// Avoids repeated Tauri IPC disk reads + base64 transfers when virtualized
// chat messages scroll out and back in, or immediately after sending a
// composer-staged image.

const MAX_ENTRIES = 64;
const cache = new Map<string, string>();

export function getCachedAttachmentImage(path: string): string | undefined {
	const hit = cache.get(path);
	if (hit === undefined) return undefined;
	// Refresh LRU recency.
	cache.delete(path);
	cache.set(path, hit);
	return hit;
}

export function setCachedAttachmentImage(
	path: string,
	dataUrl: string | undefined
) {
	if (!path || !dataUrl) return;
	if (cache.has(path)) cache.delete(path);
	else if (cache.size >= MAX_ENTRIES) {
		const oldest = cache.keys().next().value;
		if (oldest !== undefined) cache.delete(oldest);
	}
	cache.set(path, dataUrl);
}

export function deleteCachedAttachmentImage(path: string) {
	cache.delete(path);
}

export function clearAttachmentImageCache() {
	cache.clear();
}
