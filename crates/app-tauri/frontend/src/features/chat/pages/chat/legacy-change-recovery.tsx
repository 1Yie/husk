import { useCodeMode } from '@/features/chat/hooks/use-code-mode';
import { CodeModePublication } from '@/features/chat/components/composer-bar/code-mode-publication';

export function LegacyChangeRecovery({
	root,
	sessionId,
	running,
}: {
	root: string;
	sessionId: number;
	running: boolean;
}) {
	const { state, busy, error, resolve } = useCodeMode(
		root,
		sessionId || undefined,
		running
	);
	if (!state) return null;
	if (state.view.publication === 'recovery_required') {
		const applied = state.publication_report?.applied ?? [];
		return (
			<div
				role="alert"
				className="bg-background text-error pointer-events-auto mx-auto max-h-32
					max-w-3xl overflow-auto px-4 py-2 text-xs"
			>
				上次发布中断，请先核对工作区。
				{applied.length > 0 &&
					'已生效文件包括 ' + applied.map((item) => item.path).join('、')}
			</div>
		);
	}
	if (state.view.publication !== 'pending') return null;
	return (
		<div
			className="bg-background pointer-events-auto mx-auto max-h-40 max-w-3xl
				overflow-auto"
		>
			<CodeModePublication
				state={state}
				busy={busy}
				running={running}
				error={error}
				resolve={resolve}
			/>
		</div>
	);
}
