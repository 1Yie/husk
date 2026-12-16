import { FileDiff, FolderOpen, SquareTerminal } from 'lucide-react';
import { useLayoutStore } from '@/app/layout/layout-store';
import { bindingLabel } from '@/lib/shortcuts';
import { useShortcutStore } from '@/lib/shortcuts-store';
import { cn } from '@/lib/utils';

/** The dock's launcher: the three things a workspace can open before the
 *  session has produced any list of its own. */
export function WorkspaceTools({
	root,
	hasChanges,
	changesDescription,
	onReview,
	onFiles,
	onOpenWorkspace,
	officeMode = false,
}: {
	root: string;
	hasChanges: boolean;
	/** Do not call an unreadable or not-yet-read workspace clean. */
	changesDescription?: string;
	onReview: () => void;
	onFiles: () => void;
	onOpenWorkspace?: () => void;
	officeMode?: boolean;
}) {
	const openTerminal = useLayoutStore((state) => state.setTerminalOpen);
	const terminalShortcut = bindingLabel(
		useShortcutStore((state) => state.bindings.terminal)
	);
	const filesShortcut = bindingLabel(
		useShortcutStore((state) => state.bindings['workspace-file'])
	);
	const row =
		'flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-2.5 text-left transition-colors enabled:hover:bg-hover focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-focus disabled:cursor-default disabled:opacity-50 motion-reduce:transition-none';
	const tile =
		'flex h-8 w-8 flex-none items-center justify-center rounded-md bg-[var(--husk-n100)] text-text-secondary';
	const title = 'block text-[12.5px] font-medium leading-5 text-text-primary';
	const detail = 'mt-0.5 block text-[11px] leading-relaxed text-text-muted';
	const key =
		'mt-1 flex-none rounded-sm border border-hairline bg-[var(--husk-n50)] px-1.5 py-0.5 text-[10px] leading-none text-text-muted';
	return (
		<div className="flex min-h-full flex-col px-3 pb-4 pt-3">
			<div className="mb-3 min-w-0 px-1">
				<h2 className="text-[13px] font-medium text-text-primary">
					工作区工具
				</h2>
				<p
					className="mt-1 truncate text-[11px] leading-4 text-text-muted"
					title={root}
				>
					{root || '选择项目，或直接打开本机终端'}
				</p>
			</div>
			<div
				className="flex flex-col gap-0.5 rounded-lg border border-hairline
					bg-card p-1"
			>
				<button
					type="button"
					className={row}
					aria-label="预览工作区文件"
					disabled={!root && !onOpenWorkspace}
					onClick={() => {
						if (!root) {
							onOpenWorkspace?.();
							return;
						}
						onFiles();
					}}
				>
					<span className={tile}>
						<FolderOpen size={15} aria-hidden="true" />
					</span>
					<span className="min-w-0 flex-1">
						<span className={title}>预览工作区文件</span>
						<span className={detail}>
							{root ? '浏览代码、Markdown 与图片' : '先选择一个工作区'}
						</span>
					</span>
					<kbd className={cn(key, '[font-family:inherit]')}>
						{filesShortcut}
					</kbd>
				</button>
				{!officeMode && (
					<button
						type="button"
						className={row}
						aria-label="查看工作区改动"
						onClick={onReview}
						disabled={!hasChanges}
					>
						<span className={tile}>
							<FileDiff size={15} aria-hidden="true" />
						</span>
						<span className="min-w-0 flex-1">
							<span className={title}>查看工作区改动</span>
							<span className={detail}>
								{changesDescription ??
									(hasChanges
										? '审阅文件差异和未提交内容'
										: '当前没有未提交改动')}
							</span>
						</span>
					</button>
				)}
				<button
					type="button"
					className={row}
					aria-label="打开终端"
					onClick={() => openTerminal(true)}
				>
					<span className={tile}>
						<SquareTerminal size={15} aria-hidden="true" />
					</span>
					<span className="min-w-0 flex-1">
						<span className={title}>打开终端</span>
						<span className={detail}>本机 shell</span>
					</span>
					<kbd className={cn(key, '[font-family:inherit]')}>
						{terminalShortcut}
					</kbd>
				</button>
			</div>
		</div>
	);
}
