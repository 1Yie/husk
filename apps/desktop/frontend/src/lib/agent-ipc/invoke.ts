import { invoke as nativeInvoke } from '@tauri-apps/api/core';

// Transport errors carry a stable code. Provider text and operation-specific
// sentinels (e.g. sidebar_snapshot_expired) must pass through untouched.
export function desktopError(error: unknown): unknown {
	if (
		error &&
		typeof error === 'object' &&
		'code' in error &&
		typeof error.code === 'string' &&
		'message' in error &&
		typeof error.message === 'string'
	)
		return error.message;
	return error;
}

export const invoke: typeof nativeInvoke = <T>(
	...args: Parameters<typeof nativeInvoke>
) =>
	nativeInvoke<T>(...args).catch((error: unknown) => {
		throw desktopError(error);
	});
