import { useDockStore } from '@/features/chat/components/dock/state';
import { openUrl } from '@/lib/agent-ipc/sessions';
import { requestComposerPrefill } from '@/lib/selection-bus';
import { openSettings } from '@/lib/settings-bus';
import type { ReleaseAction } from '../types';

export function runReleaseAction(
	action: ReleaseAction,
	onNewSession?: () => void
) {
	switch (action.kind) {
		case 'settings':
			openSettings(action.page);
			return;
		case 'url':
			void openUrl(action.url).catch(() => {});
			return;
		case 'draft':
			if (!onNewSession) return;
			onNewSession();
			if (action.dock) {
				const dock = useDockStore.getState();
				dock.setTab(action.dock);
				dock.setOpen(true);
			}
			requestComposerPrefill(action.prefill);
	}
}
