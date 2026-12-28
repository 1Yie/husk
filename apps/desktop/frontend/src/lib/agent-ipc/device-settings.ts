import { listen } from '@tauri-apps/api/event';

export type Snapshot<T> = { config: T; legacy?: boolean };

// Subscribe before the first read. A late read may not replace a newer
// revision delivered by a different window or a reconnected core.
export function watchDeviceSettings<T>(
	kind: 'computer' | 'browser',
	read: () => Promise<Snapshot<T>>,
	update: (snapshot: Snapshot<T>) => void,
	onError: (message: string) => void
) {
	let disposed = false;
	let changed = false;
	const stop = listen<{ kind: string; settings: Snapshot<T> | null }>(
		'core://devices',
		({ payload }) => {
			if (disposed || payload.kind !== kind) return;
			changed = true;
			if (payload.settings) update(payload.settings);
			else onError('暂时无法读取设备设置，控制已停用。');
		}
	).catch(() => undefined);
	void stop.then(async () => {
		if (disposed || changed) return;
		try {
			const value = await read();
			if (!disposed && !changed) update(value);
		} catch (error) {
			if (!disposed && !changed) onError(String(error));
		}
	});
	return () => {
		disposed = true;
		void stop.then((off) => off?.());
	};
}
