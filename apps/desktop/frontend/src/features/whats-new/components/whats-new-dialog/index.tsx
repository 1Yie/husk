import { useWhatsNew } from '../../hooks/use-whats-new';
import { ReleaseDialog } from './release-dialog';

interface WhatsNewDialogProps {
	enabled: boolean;
	onNewSession?: () => void;
}

export function WhatsNewDialog({ enabled, onNewSession }: WhatsNewDialogProps) {
	const release = useWhatsNew(enabled);
	return release ? (
		<ReleaseDialog release={release} onNewSession={onNewSession} />
	) : null;
}
