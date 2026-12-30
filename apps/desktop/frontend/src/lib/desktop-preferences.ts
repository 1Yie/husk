import { invoke } from '@tauri-apps/api/core';
import type { CoreConnection } from '@/lib/agent-ipc/events';

const keys = [
	'husk.layout.v1',
	'husk.dock.v1',
	'husk.terminal.v1',
	'husk.shortcuts.v1',
	'husk.recent-files.v1',
	'husk.ssh-projects.v1',
	'husk.update.ignored',
	'husk.whats_new.last_seen_version',
];

// Zustand stores read synchronously during module evaluation. The main window
// hydrates this cache first. Diagnostics have no window capability and keep
// only in-memory state. Standalone browser previews still use Web Storage.
let cache =
	typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
		? new Map<string, string>()
		: undefined;
let connected = false;
let generation = 0;
let writes = Promise.resolve();
const delays = [250, 1000, 4000, 10000];
let attempts = 0;
let retry: number | undefined;

// Keep the latest edit to each field or SSH address. Replaying snapshots of
// the defaults after a failed first load would erase unrelated saved fields.
type Edit = (saved: string | null) => string | null;
type Changes = Map<string, Edit>;
const pending = new Map<string, Changes>();
const readers = new Map<string, () => void>();

function request<T>(payload: unknown) {
	return invoke<T>('agent_session', { op: 'desktop_preferences', payload });
}

function legacyValues() {
	try {
		const found: Record<string, string> = {};
		for (const key of keys) {
			const value = localStorage.getItem(key);
			if (value !== null) found[key] = value;
		}
		return found;
	} catch {
		// Web Storage may be disabled. Do not mark migration complete.
		return undefined;
	}
}

function suspend() {
	window.clearTimeout(retry);
	connected = false;
	// An invoke on the previous binding may never settle.
	writes = Promise.resolve();
	return ++generation;
}

function retryLater() {
	suspend();
	if (attempts < delays.length) {
		retry = window.setTimeout(refresh, delays[attempts++]);
	}
}

function remember(
	target: Map<string, string>,
	key: string,
	value: string | null
) {
	if (value === null) target.delete(key);
	else target.set(key, value);
}

function flush(
	key: string,
	value: string | null,
	edits: Changes,
	base?: string | null
) {
	const current = generation;
	writes = writes.then(async () => {
		if (current !== generation) return;
		try {
			// The Core checks the base under its settings lock. On contention,
			// replay just these edits (including SSH removals) on the latest row.
			for (let attempt = 0; ; attempt++) {
				const reply = await request<{ conflict: string | null } | null>({
					action: 'set',
					key,
					value,
					...(base === undefined ? {} : { base: { value: base } }),
				});
				if (current !== generation) return;
				if (!reply || !('conflict' in reply)) break;
				if (attempt >= 3) {
					retryLater();
					return;
				}
				base = reply.conflict;
				value = base;
				for (const edit of edits.values()) value = edit(value);
			}
		} catch {
			if (current === generation) {
				console.warn('Could not save desktop preference', key);
				retryLater();
			}
			return;
		}
		if (current !== generation) return;
		const remaining = pending.get(key);
		if (!remaining) return;
		for (const [field, edit] of edits) {
			if (remaining.get(field) === edit) remaining.delete(field);
		}
		if (!remaining.size) {
			pending.delete(key);
			if (cache && (cache.get(key) ?? null) !== value) {
				remember(cache, key, value);
				readers.get(key)?.();
			}
		}
	});
	return writes;
}

async function refresh() {
	const current = suspend();
	let saved: Record<string, string>;
	try {
		saved = await request<Record<string, string>>({
			action: 'load',
			legacy: legacyValues(),
		});
		if (
			!saved ||
			typeof saved !== 'object' ||
			Array.isArray(saved) ||
			Object.values(saved).some((value) => typeof value !== 'string')
		) {
			throw new Error('Invalid desktop preferences');
		}
	} catch {
		if (current === generation) {
			console.warn('Could not load desktop preferences');
			retryLater();
		}
		return;
	}
	if (current !== generation) return;
	const previous = cache;
	cache = new Map(Object.entries(saved));
	for (const [key, edits] of pending) {
		const base = cache.get(key) ?? null;
		let value = base;
		for (const apply of edits.values()) value = apply(value);
		remember(cache, key, value);
		flush(key, value, new Map(edits), edits.has('') ? undefined : base);
	}
	connected = true;
	for (const [key, read] of readers) {
		if (pending.has(key) || previous?.get(key) !== cache.get(key)) read();
	}
	await writes;
	if (current === generation) attempts = 0;
}

function connectionChanged(event: Event) {
	switch ((event as CustomEvent<CoreConnection>).detail) {
		case 'disconnected':
		case 'upgrading':
		case 'shutdown':
		case 'draining':
			suspend();
			break;
		case 'selection_removed':
		case 'reconnected':
		case 'resumed':
		case 'resync':
			attempts = 0;
			void refresh();
			break;
	}
}

export async function loadDesktopPreferences() {
	if (!('__TAURI_INTERNALS__' in window)) return;
	cache ??= new Map();
	window.addEventListener('husk:core-connection', connectionChanged);
	attempts = 0;
	await refresh();
}

function write(key: string, value: string | null, changes?: Changes) {
	if (!cache) {
		if (value === null) localStorage.removeItem(key);
		else localStorage.setItem(key, value);
		return;
	}
	const base = cache.get(key) ?? null;
	remember(cache, key, value);
	if (!generation) return;
	// Whole-value writes, including deletions, supersede all earlier edits.
	const edits: Changes = changes ?? new Map([['', () => value]]);
	const queue: Changes = (changes && pending.get(key)) || new Map();
	for (const [field, apply] of edits) {
		queue.delete(field);
		queue.set(field, apply);
	}
	pending.set(key, queue);
	if (connected) return flush(key, value, edits, changes ? base : undefined);
}

function parseFields(raw: string | null): Record<string, unknown> {
	try {
		const parsed = JSON.parse(raw ?? '{}');
		if (parsed && typeof parsed === 'object' && !Array.isArray(parsed))
			return parsed;
	} catch {
		// A corrupt row has no usable fields.
	}
	return {};
}

export const preferences = {
	getItem(key: string) {
		return cache ? (cache.get(key) ?? null) : localStorage.getItem(key);
	},
	setItem: write,
	removeItem(key: string) {
		return write(key, null);
	},
	setFields<T extends object>(
		key: string,
		snapshot: T,
		fields: readonly string[]
	) {
		if (!fields.length) return;
		const edits: Changes = new Map();
		const merged = cache ? parseFields(cache.get(key) ?? null) : undefined;
		for (const field of fields) {
			const value = snapshot[field as keyof T];
			if (merged) merged[field] = value;
			edits.set(field, (saved) =>
				JSON.stringify({ ...parseFields(saved), [field]: value })
			);
		}
		return write(key, JSON.stringify(merged ?? snapshot), edits);
	},
	onRefresh(key: string, read: () => void) {
		readers.set(key, read);
	},
};
