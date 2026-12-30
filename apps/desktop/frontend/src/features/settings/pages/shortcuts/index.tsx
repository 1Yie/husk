// 快捷键设置 — one shared `ItemRow` per application action. A row captures the
// next combination in place, so rebinding never needs a dialog.
import { useEffect, useState } from 'react';
import { toast } from '@/lib/toast';
import {
	CalendarClock,
	Code,
	Eraser,
	FileText,
	FolderOpen,
	PanelLeft,
	PanelRight,
	Plug,
	Plus,
	RotateCcw,
	Settings,
	Search,
	SquarePen,
	SquareTerminal,
	X,
} from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { TooltipSimple } from '@/components/ui/tooltip';
import { ItemIcon, ItemRow } from '@/features/settings/components/item-list';
import { SettingsSection } from '@/features/settings/components';
import { cn } from '@/lib/utils';
import {
	bindingFromEvent,
	bindingLabel,
	bindingOwner,
	SHORTCUTS,
	shortcutDefinition,
	type ShortcutAction,
} from '@/lib/shortcuts';
import { useShortcutStore } from '@/lib/shortcuts-store';

const ACTION_ICONS: Record<ShortcutAction, React.ReactNode> = {
	terminal: <SquareTerminal className="h-4 w-4" />,
	'session-sidebar': <PanelLeft className="h-4 w-4" />,
	'tools-sidebar': <PanelRight className="h-4 w-4" />,
	settings: <Settings className="h-4 w-4" />,
	automations: <CalendarClock className="h-4 w-4" />,
	plugins: <Plug className="h-4 w-4" />,
	'global-search': <Search className="size-4" />,
	'open-folder': <FolderOpen className="size-4" />,
	'new-session': <Plus className="h-4 w-4" />,
	'workspace-file': <FolderOpen className="h-4 w-4" />,
	'mode-build': <Code className="h-4 w-4" />,
	'mode-office': <FileText className="h-4 w-4" />,
};

export function ShortcutsSettings() {
	const bindings = useShortcutStore((state) => state.bindings);
	const setBinding = useShortcutStore((state) => state.setBinding);
	const clearBinding = useShortcutStore((state) => state.clearBinding);
	const resetAll = useShortcutStore((state) => state.resetAll);
	const [capturing, setCapturing] = useState<ShortcutAction | null>(null);

	useEffect(() => {
		if (!capturing) return;
		const onKeyDown = (event: KeyboardEvent) => {
			event.preventDefault();
			event.stopPropagation();
			if (event.key === 'Escape') {
				setCapturing(null);
				return;
			}
			const binding = bindingFromEvent(event);
			if (!binding) return;
			const owner = bindingOwner(binding, bindings, capturing);
			if (owner) {
				toast.error(
					`${bindingLabel(binding)} 已被「${shortcutDefinition(owner).label}」使用`
				);
				return;
			}
			if (!setBinding(capturing, binding))
				toast.error('保存失败，已保留原快捷键');
			setCapturing(null);
		};
		window.addEventListener('keydown', onKeyDown, true);
		return () => window.removeEventListener('keydown', onKeyDown, true);
	}, [capturing, bindings, setBinding]);

	return (
		<div className="flex w-full min-w-0 flex-col gap-8">
			<SettingsSection
				title="应用操作"
				actions={
					<Button
						type="button"
						size="sm"
						variant="outline"
						className="h-7 gap-1.5 text-xs"
						onClick={() => {
							if (!resetAll()) toast.error('保存失败，已保留原快捷键');
						}}
					>
						<RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
						恢复默认
					</Button>
				}
			>
				<KvList>
					<KvListContent>
						{SHORTCUTS.map((item) => {
							const binding = bindings[item.action];
							const capturingThis = capturing === item.action;
							return (
								<ItemRow
									key={item.action}
									icon={<ItemIcon>{ACTION_ICONS[item.action]}</ItemIcon>}
									title={item.label}
									description={item.description}
									actions={
										<>
											<kbd
												data-shortcut-capture={capturingThis || undefined}
												aria-label={`${item.label}的当前快捷键`}
												className={cn(
													`border-hairline mr-1.5 min-w-[76px] rounded-md border
													bg-[var(--husk-bg)] px-2 py-1 text-center
													[font-family:inherit] text-[11px] transition-colors`,
													capturingThis
														? `border-[var(--husk-accent)]
															text-[var(--husk-accent)]`
														: 'text-neutral-600'
												)}
											>
												{capturingThis
													? '按下组合…'
													: bindingLabel(binding) || '未设置'}
											</kbd>
											<TooltipSimple
												content={capturingThis ? '取消' : '重新绑定'}
											>
												<Button
													type="button"
													size="icon"
													variant="ghost"
													className="h-6 w-6"
													aria-label={
														capturingThis
															? `取消绑定${item.label}`
															: `重新绑定${item.label}`
													}
													onClick={() =>
														setCapturing(capturingThis ? null : item.action)
													}
												>
													{capturingThis ? (
														<X className="h-3.5 w-3.5" aria-hidden="true" />
													) : (
														<SquarePen
															className="h-3.5 w-3.5"
															aria-hidden="true"
														/>
													)}
												</Button>
											</TooltipSimple>
											<TooltipSimple content="清除" disabled={!binding}>
												<Button
													type="button"
													size="icon"
													variant="ghost"
													className="h-6 w-6"
													aria-label={`清除${item.label}的快捷键`}
													disabled={!binding}
													onClick={() => {
														if (!clearBinding(item.action))
															toast.error('保存失败，已保留原快捷键');
													}}
												>
													<Eraser className="h-3.5 w-3.5" aria-hidden="true" />
												</Button>
											</TooltipSimple>
										</>
									}
								/>
							);
						})}
					</KvListContent>
				</KvList>
			</SettingsSection>
		</div>
	);
}
