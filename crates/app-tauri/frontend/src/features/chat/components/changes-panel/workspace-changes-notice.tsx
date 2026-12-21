import { TriangleAlert as AlertTriangle } from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { DOCK_TEXT_ACTION } from '@/features/chat/components/dock/panel-ui';
import {
	refreshWorkspaceChanges,
	type WorkspaceChanges,
} from './workspace-changes';

/** Stays visible even when there are no file rows (and hence no 改动 tab). */
export function WorkspaceChangesNotice({
	root,
	state,
}: {
	root: string;
	state?: WorkspaceChanges;
}) {
	if (!root || !state?.error) return null;
	return (
		<div
			role="alert"
			className="border-hairline text-text-secondary flex flex-none items-start
				gap-2 border-b bg-amber-500/10 px-3 py-2 text-[11px] leading-relaxed"
		>
			<AlertTriangle
				className="mt-0.5 h-3.5 w-3.5 flex-none text-amber-600
					dark:text-amber-400"
				aria-hidden="true"
			/>
			<div className="max-h-32 min-w-0 flex-1 overflow-y-auto break-words">
				<p className="text-text-primary font-medium">工作区改动读取失败</p>
				<p className="mt-0.5">
					{state.at > 0
						? '显示上次成功结果，可能已过期。'
						: '尚未成功读取，无法确认是否有未提交改动。'}
				</p>
				<p className="text-text-muted mt-0.5 whitespace-pre-wrap select-text">
					{state.error}
				</p>
			</div>
			<Button
				type="button"
				variant="ghost"
				size="sm"
				className={cn(DOCK_TEXT_ACTION, 'px-2')}
				aria-label="重新读取工作区改动"
				disabled={state.loading}
				onClick={() => void refreshWorkspaceChanges(root)}
			>
				{state.loading ? '重试中…' : '重试'}
			</Button>
		</div>
	);
}
