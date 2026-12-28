// Mid-run steer for one delegated child — the 子代理 view is the only place a
// running child can be reached while its card streams in the page.

import { useState } from 'react';
import { toast } from '@/lib/toast';
import { Input } from '@/components/ui/input';
import {
	stopChild,
	steerChild,
	type SessionTarget,
} from '@/lib/agent-ipc/commands';

export function ChildSteerInput({
	childId,
	target,
}: {
	childId: number;
	target: SessionTarget;
}) {
	const [draft, setDraft] = useState('');
	const [sending, setSending] = useState(false);

	/** Nothing is appended locally: the kernel echoes an accepted steer back as
	 *  `subagent:steer`, and the child's card draws it from there. */
	const send = async () => {
		const text = draft.trim();
		if (!text || sending) return;
		setSending(true);
		try {
			await steerChild(childId, text, target);
			setDraft('');
		} catch (e) {
			toast.error(`插话失败：${e}`);
		} finally {
			setSending(false);
		}
	};

	return (
		<div className="flex items-center gap-1">
			<Input
				value={draft}
				placeholder="插话…"
				aria-label="插话"
				disabled={sending}
				onChange={(e) => setDraft(e.target.value)}
				onKeyDown={(e) => {
					if (e.key === 'Enter') {
						e.preventDefault();
						void send();
					}
				}}
				className="h-7 min-w-0 flex-1 rounded-md px-2.5 text-[12px]"
			/>
			<button
				type="button"
				aria-label={`停止子代理 #${childId}`}
				onClick={() =>
					void stopChild(target, childId).catch((e) =>
						toast.error(`停止失败：${e}`)
					)
				}
				className="flex h-7 shrink-0 cursor-pointer items-center rounded-md px-2
					text-[11px] text-text-secondary transition-colors hover:bg-red-500/10
					hover:text-red-600 focus-visible:outline-none focus-visible:ring-1
					focus-visible:ring-focus"
			>
				停止
			</button>
		</div>
	);
}
