import { useMemo, useState } from 'react';
import { useWorkspaceNavigation } from '@/lib/workspace-navigation';
import { Select } from '@/components/ui/select';
import { FolderOpen } from '@keyline-icons/react';
import { Button } from '@/components/ui/button';

import type { WorkspaceFilesProps } from './types';
import { WorkspaceBrowser } from './workspace-browser';
import './workspace-files.css';

export function WorkspaceFiles({
	root,
	onOpenWorkspace,
	onBack,
	openRequest,
}: WorkspaceFilesProps) {
	const navigation = useWorkspaceNavigation();
	const linked = navigation?.root === root ? navigation.linked : [];
	const [choice, choose] = useState<{ root: string; activation?: number }>();
	const requested =
		choice && choice.activation === openRequest?.activation
			? choice.root
			: openRequest?.linkedRoot;
	const selected = requested && linked.includes(requested) ? requested : root;
	const scopedRequest = useMemo(() => {
		if (
			!openRequest ||
			openRequest.workspaceRoot !== root ||
			(openRequest.linkedRoot ?? root) !== selected
		)
			return;
		return { ...openRequest, workspaceRoot: selected };
	}, [root, selected, openRequest]);
	if (!root.trim())
		return (
			<section
				className="workspace-files workspace-files-empty"
				aria-label="预览工作区文件"
			>
				<span
					className="text-text-muted flex h-10 w-10 items-center justify-center
						rounded-full bg-[var(--husk-n100)]"
				>
					<FolderOpen size={16} aria-hidden="true" />
				</span>
				<p>尚未打开工作区</p>
				<span className="max-w-[210px] text-center text-[11px] leading-relaxed">
					选择一个项目后，可在这里浏览代码、Markdown 与图片
				</span>
				{onOpenWorkspace && (
					<Button size="sm" variant="outline" onClick={onOpenWorkspace}>
						打开工作区
					</Button>
				)}
				{onBack && (
					<Button size="sm" variant="ghost" onClick={onBack}>
						返回侧栏
					</Button>
				)}
			</section>
		);
	// A workspace switch must not retain paths, cached listings, dialogs or pending requests.
	return (
		<div className="flex h-full min-h-0 flex-col">
			{linked.length > 0 && (
				<div className="shrink-0 px-2 pt-2">
					<Select
						ariaLabel="文件所在工作区"
						triggerClassName="w-full min-w-0"
						restoreKeyboardFocus
						value={selected}
						onChange={(path) =>
							choose({ root: path, activation: openRequest?.activation })
						}
						options={[root, ...linked].map((path) => ({
							value: path,
							label: (
								<span
									className="block truncate text-left"
									dir="rtl"
									title={path}
								>
									<bdi dir="ltr">{path}</bdi>
								</span>
							),
						}))}
					/>
				</div>
			)}
			<WorkspaceBrowser
				key={selected}
				root={selected}
				onBack={onBack}
				openRequest={scopedRequest}
			/>
		</div>
	);
}
