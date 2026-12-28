import { displayToolLabel } from '@/features/chat/components/tool-chips/display-label';
import { useEffect, useState } from 'react';
import { Button } from '@/components/ui/button';
import { ConfirmDialog } from '@/components/ui/confirm-dialog';
import type {
	CodeModeState,
	PublicationDecision,
	PublicationIdentity,
} from '@/lib/agent-ipc/code-mode';

function publicationReason(reason: string) {
	switch (reason) {
		case 'active_leases':
			return '仍有操作或进程占用私有改动。';
		case 'execution_failed':
			return '执行失败，私有改动已保留。';
		case 'user_decision_required':
			return '需要你选择发布或丢弃这些改动。';
		case 'permission_or_conflict':
			return '权限已变化或工作区内容存在冲突。';
		case 'recovery_required':
			return '发布曾中断，需要先检查恢复状态。';
		default:
			return /^[a-z][a-z0-9]*(?:_[a-z0-9]+)+$/.test(reason)
				? '私有改动需要进一步处理。'
				: reason;
	}
}

export function CodeModePublication({
	state,
	busy,
	running,
	error,
	resolve,
}: {
	state?: CodeModeState;
	busy: boolean;
	running: boolean;
	error?: string;
	resolve: (
		identity: PublicationIdentity,
		decision: PublicationDecision
	) => Promise<void>;
}) {
	const [discard, setDiscard] = useState<PublicationIdentity>();
	useEffect(() => {
		setDiscard(undefined);
	}, [state?.root, state?.session_id, state?.view_id, state?.revision]);

	const pending = state?.view.publication === 'pending';
	if (!pending && !error) return null;
	const blockers = state?.view.stop_operations ?? [];
	const blocked = !!state?.audit_error || state?.worker_reaped === false;
	const disabled = busy || running || state?.drain_pending || blocked;
	const identity =
		state?.view_id == null
			? undefined
			: {
					root: state.root,
					sessionId: state.session_id,
					viewId: state.view_id,
					revision: state.revision,
				};
	const title = blocked
		? '发布受阻'
		: state?.drain_pending || blockers.length > 0
			? '等待服务结束'
			: state?.requires_user_decision
				? '需要你的决定'
				: '待发布';
	return (
		<section
			aria-label={`${displayToolLabel('codemode')} 私有改动`}
			className="flex min-w-0 flex-col gap-2 px-3 py-1 text-xs text-neutral-700"
		>
			{pending && (
				<>
					<div className="flex flex-wrap items-center gap-2">
						<span role="status" className="font-medium text-neutral-800">
							{title}
						</span>
						<span className="min-w-0 flex-1">
							当前私有改动尚未发布到工作区。
						</span>
						<Button
							size="sm"
							variant="outline"
							disabled={disabled || !identity}
							onClick={() => identity && void resolve(identity, 'publish')}
						>
							发布改动
						</Button>
						<Button
							size="sm"
							variant="ghost"
							disabled={disabled || !identity}
							onClick={() => setDiscard(identity)}
						>
							丢弃改动
						</Button>
					</div>
					{state?.view.reason && (
						<p className="break-words">
							原因：{publicationReason(state.view.reason)}
						</p>
					)}
					{state?.drain_pending && <p>执行清理或持久审计仍在处理中。</p>}
					{state?.audit_error && (
						<p className="text-error break-words">
							审计错误：{state.audit_error}
						</p>
					)}
					{state?.worker_reaped === false && (
						<p>Worker 尚未回收，正在等待清理完成。</p>
					)}
					{blockers.length > 0 && (
						<div className="flex min-w-0 flex-col gap-1">
							<p>请先在对应服务中结束下列操作，再发布或丢弃当前私有改动。</p>
							{blockers.map((operation, index) => (
								<div key={index} className="min-w-0 select-text">
									<p className="break-words">{operation.summary}</p>
									<pre className="font-mono break-all whitespace-pre-wrap">
										{operation.tool} {JSON.stringify(operation.args)}
									</pre>
								</div>
							))}
						</div>
					)}
				</>
			)}
			{error && (
				<p role="alert" className="text-error break-words select-text">
					{error}
				</p>
			)}
			<ConfirmDialog
				open={!!discard}
				onOpenChange={(open) => !open && setDiscard(undefined)}
				title="丢弃当前私有改动？"
				description={`这会删除当前 ${displayToolLabel('codemode')} 私有视图中的改动，工作区中已发布的文件保持不变。`}
				confirmLabel="丢弃改动"
				onConfirm={() => discard && void resolve(discard, 'discard')}
			/>
		</section>
	);
}
