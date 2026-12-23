import { useEffect, useState } from 'react';
import { getVersion } from '@tauri-apps/api/app';
import { readLastSeenVersion, writeLastSeenVersion } from '../lib/storage';
import type { Release, ReleaseSlides } from '../types';

// Each version owns its slides and preview imports. An unseen upgrade loads
// only the matching module, leaving old animations out of the startup bundle.
const releases = import.meta.glob<ReleaseSlides>('../releases/*.ts', {
	import: 'default',
});

export function useWhatsNew(enabled: boolean) {
	// undefined means the check has not completed. A cancelled check may retry.
	const [release, setRelease] = useState<Release | null>();
	useEffect(() => {
		if (!enabled || release !== undefined) return;
		let cancelled = false;
		async function check() {
			const version = (await getVersion()).trim();
			if (cancelled) return;
			if (!version || readLastSeenVersion() === version) {
				setRelease(null);
				return;
			}
			const load = releases[`../releases/${version}.ts`];
			if (!load) {
				writeLastSeenVersion(version);
				setRelease(null);
				return;
			}
			const slides = await load();
			if (!cancelled) setRelease({ version, slides });
		}
		void check().catch(() => {
			// A missing version or failed chunk must not mark a release as seen.
			if (!cancelled) setRelease(null);
		});
		return () => {
			cancelled = true;
		};
	}, [enabled, release]);

	return release;
}
