import { useEffect, useState, type ComponentType } from 'react';
import { FolderOpen, FolderPlus } from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { EmptyHeading } from '../empty-heading';
import {
	CONFIG_CHANGED_EVENT,
	getModelInfo,
	openPath,
	recentArtifacts,
	type RecentArtifact,
} from '@/lib/agent-ipc/sessions';
import { openOnboarding, openSettings } from '@/lib/settings-bus';
import { toast } from '@/lib/toast';
import { ExtIcon } from '@/features/chat/components/artifacts-panel';
import { previewOfficeFile } from '@/lib/workspace-navigation';
import { timeAgo } from '@/lib/time';

export interface RecentWorkspace {
	path: string;
	name: string;
	/** Seconds since epoch — the kernel's `last_opened` stamp. */
	last_opened: number;
}

interface Props {
	recents: RecentWorkspace[];
	onOpenWorkspace: () => void;
	onOpenRecent: (path: string) => void;
	office?: boolean;
	workspaceName?: string;
	loading?: boolean;
	onRetry?: () => void;
	cta?: {
		Icon: ComponentType<{ className?: string }>;
		label: string;
		onClick: () => void;
		hint: string;
	};
}

function openArtifact(path: string) {
	if (/\.(?:docx?|xlsx?|pptx?|pdf)$/i.test(path)) {
		void openPath(path).catch((err) => toast.error(`打开失败：${err}`));
	} else {
		previewOfficeFile(path);
	}
}

export function WorkspaceWelcome({
	recents,
	onOpenWorkspace,
	onOpenRecent,
	office = false,
	workspaceName,
	loading,
	onRetry,
	cta,
}: Props) {
	const [artifacts, setArtifacts] = useState<RecentArtifact[]>([]);
	useEffect(() => {
		if (!office) return;
		let alive = true;
		void recentArtifacts()
			.then((items) => {
				if (alive) setArtifacts(items ?? []);
			})
			.catch(() => {});
		return () => {
			alive = false;
		};
	}, [office]);

	const Icon = cta?.Icon ?? FolderPlus;
	const items = office ? artifacts : recents;
	return (
		<div
			className="flex min-h-0 flex-1 flex-col overflow-y-auto bg-white px-5 py-8
				select-none"
		>
			<div
				className="mx-auto my-auto flex w-full max-w-[520px] shrink-0 flex-col
					items-center gap-3"
			>
				<EmptyHeading>
					{loading ? (
						<span role="status" className="text-sm text-neutral-500">
							{onRetry ? '无法加载会话列表' : '正在加载工作区…'}
						</span>
					) : office ? (
						'今天想做点什么？'
					) : workspaceName ? (
						<>
							在{' '}
							<span className="font-medium text-neutral-900">
								{workspaceName}
							</span>{' '}
							开始新会话
						</>
					) : (
						'选择一个项目开始编程'
					)}
				</EmptyHeading>
				{loading ? (
					onRetry && (
						<Button variant="outline" onClick={onRetry}>
							重新加载
						</Button>
					)
				) : (
					<>
						<Button className="mt-2" onClick={cta?.onClick ?? onOpenWorkspace}>
							<Icon className="size-4" />
							{cta?.label ?? '创建项目…'}
						</Button>
						{cta && (
							<span className="text-xs text-neutral-500">{cta.hint}</span>
						)}
						<ModelSetup />
						{items.length > 0 && (
							<section className="mt-4 w-full">
								<h3 className="mb-1 px-2 text-xs font-medium text-neutral-500">
									{office ? '最近产物' : '最近打开'}
								</h3>
								{items.slice(0, 6).map((item) => (
									<button
										key={item.path}
										type="button"
										title={item.path}
										onClick={() =>
											office ? openArtifact(item.path) : onOpenRecent(item.path)
										}
										className="hover:bg-hover flex w-full cursor-pointer
											items-center gap-2.5 rounded-lg px-2 py-2 text-left
											text-[13px] text-neutral-800 transition-colors"
									>
										{office ? (
											<ExtIcon ext={item.name.split('.').pop() ?? ''} />
										) : (
											<FolderOpen className="size-4 shrink-0 text-neutral-500" />
										)}
										<span className="max-w-[45%] truncate font-medium">
											{item.name || item.path}
										</span>
										<span
											dir="rtl"
											className="min-w-0 flex-1 truncate text-left text-xs
												text-neutral-500"
										>
											<bdi dir="ltr">{item.path}</bdi>
										</span>
										<span className="shrink-0 text-[11px] text-neutral-500">
											{timeAgo('mtime' in item ? item.mtime : item.last_opened)}
										</span>
									</button>
								))}
							</section>
						)}
					</>
				)}
			</div>
		</div>
	);
}

function ModelSetup() {
	const [modelConfigured, setModelConfigured] = useState<boolean | null>(null);
	useEffect(() => {
		let alive = true;
		const load = () => {
			void getModelInfo()
				.then((info) => {
					if (alive && typeof info?.configured === 'boolean') {
						setModelConfigured(info.configured);
					}
				})
				.catch(() => {});
		};
		load();
		window.addEventListener(CONFIG_CHANGED_EVENT, load);
		return () => {
			alive = false;
			window.removeEventListener(CONFIG_CHANGED_EVENT, load);
		};
	}, []);

	if (modelConfigured !== false) return null;
	return (
		<div
			className="flex flex-wrap items-center justify-center gap-2 text-xs
				text-neutral-500"
		>
			尚未配置模型
			<Button size="sm" variant="outline" onClick={() => openOnboarding(2)}>
				配置模型
			</Button>
			<Button size="sm" variant="ghost" onClick={() => openSettings('model')}>
				完整设置
			</Button>
		</div>
	);
}
