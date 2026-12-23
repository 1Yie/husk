import { ArrowLeft } from '@keyline-icons/react';
import {
	DOCK_GLYPH_LANE,
	DOCK_ICON_BUTTON,
	DockToolbar,
} from '@/features/chat/components/dock/panel-ui';
import { TooltipSimple } from '@/components/ui/tooltip';

export function WorkspaceFilesHeader({
	name,
	path,
	onBack,
	backLabel,
	icon,
	parent,
	modes,
	children,
}: {
	name: string;
	path: string;
	onBack?: () => void;
	backLabel: string;
	icon?: React.ReactNode;
	parent?: string;
	modes?: React.ReactNode;
	children?: React.ReactNode;
}) {
	return (
		<header className="shrink-0">
			<DockToolbar className="workspace-files-header gap-1.5 px-2">
				{onBack && (
					<TooltipSimple content={backLabel}>
						<button
							type="button"
							className={DOCK_ICON_BUTTON}
							onClick={onBack}
							aria-label={backLabel}
						>
							<ArrowLeft size={14} aria-hidden="true" />
						</button>
					</TooltipSimple>
				)}
				<TooltipSimple content={path}>
					<span className="flex min-w-0 flex-1 items-center gap-2">
						<span className={DOCK_GLYPH_LANE}>{icon}</span>
						<span
							className="workspace-files-name text-text-primary truncate text-xs
								font-medium"
						>
							{name}
						</span>
						{parent && (
							<span className="text-text-muted min-w-0 flex-1 truncate">
								{parent}
							</span>
						)}
					</span>
				</TooltipSimple>
				{modes}
				{children}
			</DockToolbar>
		</header>
	);
}
