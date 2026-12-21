// Agent and permission modes share the left side of the composer toolbar.
// Every control follows the toolbar's density tier: labels when the row is wide,
// icons when it is not, and one collapsed menu when even the icons would crowd
// the row. Nothing shrinks below its icon — a squeezed pill is worse than none.

import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuTrigger,
	DropdownMenuLabel,
	DropdownMenuSeparator,
	DropdownMenuItem,
	DropdownMenuGroup,
} from '@/components/ui/dropdown-menu';
import {
	Tooltip,
	TooltipContent,
	TooltipTrigger,
} from '@/components/ui/tooltip';
import {
	ChevronsUpDown,
	Check,
	FileText,
	Hammer,
	Route,
	Flag,
	SlidersHorizontal,
} from '@keyline-icons/react';
import { cn } from '@/lib/utils';
import { OVERLAY_HEADING } from '@/lib/theme';
import type { ToolbarDensity } from '@/features/chat/components/composer-bar/toolbar-density';
import { useRef } from 'react';

import { PERMISSION_MODES, availableModes } from '@/lib/permission-modes';
export { PERMISSION_MODES };

// Icons follow the mode's job: build makes things, plan charts a route,
// goal holds a flag to reach. `office` keeps the document glyph.
export const AGENT_MODES = [
	{
		value: 'build',
		label: '构建',
		icon: Hammer,
		tone: 'text-blue-600 dark:text-blue-400',
	},
	{
		value: 'plan',
		label: '计划',
		icon: Route,
		tone: 'text-violet-600 dark:text-violet-400',
	},
	{
		value: 'goal',
		label: '目标',
		icon: Flag,
		tone: 'text-orange-700 dark:text-orange-400',
	},
	{
		value: 'office',
		label: '工作',
		icon: FileText,
		tone: 'text-blue-600 dark:text-blue-400',
	},
] as const;

type ModeSpec =
	(typeof AGENT_MODES)[number] | ReturnType<typeof availableModes>[number];

function ModeIcon({ mode }: { mode: ModeSpec }) {
	const Icon = mode.icon;
	return (
		<Icon
			aria-hidden="true"
			className={cn('h-3.5 w-3.5 shrink-0', mode.tone)}
		/>
	);
}

/** Pill chrome shared by every left-hand control. `shrink-0` at every tier: a
 *  pill allowed to shrink collapses into a bordered sliver with no label. */
const PILL =
	'flex shrink-0 items-center gap-1.5 px-2.5 py-1 text-[12px] font-medium text-neutral-600 bg-[color-mix(in_srgb,var(--husk-n100)_80%,transparent)] hover:bg-[color-mix(in_srgb,var(--husk-n200)_70%,transparent)] rounded-lg transition-colors border border-[color-mix(in_srgb,var(--husk-n200)_50%,transparent)] select-none cursor-pointer';

/** Icon-only square: the same chrome with one glyph and neither label nor
 *  chevron to crowd it. */
const ICON_PILL = `${PILL} h-7 justify-center px-1.5`;

/** A picker's trigger in its two tiers — labelled pill, or icon-only square
 *  whose tooltip and aria-label carry the text the label gave up. Returns the
 *  DropdownMenuTrigger itself so the caller keeps owning the menu content. */
function PickerTrigger({
	labelled,
	ariaLabel,
	iconLabel,
	label,
	icon,
}: {
	labelled: boolean;
	/** The short name the trigger carries while its label is on screen. */
	ariaLabel: string;
	/** The full sentence the icon-only trigger carries instead — also its tooltip. */
	iconLabel: string;
	label: string;
	icon: React.ReactNode;
}) {
	const trigger = (
		<DropdownMenuTrigger asChild>
			<button
				type="button"
				aria-label={labelled ? ariaLabel : iconLabel}
				className={labelled ? PILL : ICON_PILL}
			>
				{icon}
				{labelled && (
					<>
						<span className="max-w-[7em] truncate">{label}</span>
						<ChevronsUpDown className="h-3.5 w-3.5 shrink-0 text-neutral-500" />
					</>
				)}
			</button>
		</DropdownMenuTrigger>
	);
	if (labelled) return trigger;
	return (
		<Tooltip>
			<TooltipTrigger asChild>{trigger}</TooltipTrigger>
			<TooltipContent side="top">{iconLabel}</TooltipContent>
		</Tooltip>
	);
}

/** One mode choice: the mode's icon and label on a single row. Shared by every
 *  tier's menu, so the collapsed menu at the tightest density reads exactly
 *  like the full ones. */
function ModeItem({
	mode,
	active,
	onSelect,
	disabled = false,
}: {
	mode: ModeSpec;
	active: boolean;
	onSelect: (value: string) => void;
	disabled?: boolean;
}) {
	return (
		<DropdownMenuItem
			onSelect={() => onSelect(mode.value)}
			disabled={disabled}
			className="justify-between gap-2 text-xs font-medium text-neutral-800"
		>
			<span className="flex items-center gap-2">
				<ModeIcon mode={mode} />
				{mode.label}
			</span>
			{active && <Check className="h-3.5 w-3.5 shrink-0 text-neutral-800" />}
		</DropdownMenuItem>
	);
}

/** The composer toolbar's left-side pickers: agent mode and permission mode.
 *  The thinking level is NOT here — it lives in the model picker on the right,
 *  so one menu chooses both what answers and how hard it thinks. */
export function ModePicker({
	agentMode,
	agentModeLabel,
	switchAgentMode,
	officeMode,
	mode,
	modeLabel,
	permissionModes,
	switchMode,
	density = 'full',
}: {
	agentMode: string;
	agentModeLabel: string;
	switchAgentMode: (m: string) => Promise<void>;
	/** The active workspace IS the office pseudo-workspace — office is only
	 *  pickable there; elsewhere it's a sidebar-level switch, not a
	 *  per-session composer option. */
	officeMode?: boolean;
	mode: string;
	modeLabel: string;
	permissionModes?: string[];
	switchMode: (m: string) => Promise<void>;
	/** The toolbar's own width tier (see toolbar-density.ts). */
	density?: ToolbarDensity;
}) {
	const modes = availableModes(permissionModes);
	const permission = modes.find((m) => m.value === mode) ?? PERMISSION_MODES[0];
	const agent =
		AGENT_MODES.find((m) => m.value === agentMode) ?? AGENT_MODES[0];
	// `office` never appears in the agent-mode menu — it's a workspace-level mode
	// switched from the sidebar tab, not a per-session pick.
	const agentModes = AGENT_MODES.filter((m) => m.value !== 'office');
	const labelled = density === 'full';
	const collapsedTrigger = useRef<HTMLButtonElement>(null);
	const restoreKeyboardFocus = useRef(false);
	const trackKeyboardClose = (event: React.KeyboardEvent) => {
		if (['Escape', 'Enter', ' '].includes(event.key))
			restoreKeyboardFocus.current = true;
	};
	const restoreFocus = (trigger: HTMLButtonElement | null) => {
		if (restoreKeyboardFocus.current) trigger?.focus();
		restoreKeyboardFocus.current = false;
	};
	return (
		<>
			{!officeMode && density === 'tight' && (
				<DropdownMenu>
					<Tooltip>
						<TooltipTrigger asChild>
							<DropdownMenuTrigger asChild>
								<button
									type="button"
									ref={collapsedTrigger}
									aria-label="模式与权限"
									className={ICON_PILL}
								>
									<SlidersHorizontal className="h-3.5 w-3.5 text-neutral-500" />
								</button>
							</DropdownMenuTrigger>
						</TooltipTrigger>
						<TooltipContent side="top">模式与权限</TooltipContent>
					</Tooltip>
					<DropdownMenuContent
						align="start"
						side="top"
						className="w-44"
						onKeyDownCapture={trackKeyboardClose}
						onCloseAutoFocus={() => restoreFocus(collapsedTrigger.current)}
					>
						<DropdownMenuLabel className={OVERLAY_HEADING}>
							代理模式
						</DropdownMenuLabel>
						<DropdownMenuSeparator />
						<DropdownMenuGroup>
							{agentModes.map((m) => (
								<ModeItem
									key={m.value}
									mode={m}
									active={m.value === agentMode}
									onSelect={(value) => void switchAgentMode(value)}
								/>
							))}
						</DropdownMenuGroup>
						<DropdownMenuSeparator />
						<DropdownMenuLabel className={OVERLAY_HEADING}>
							权限模式
						</DropdownMenuLabel>
						<DropdownMenuSeparator />
						<DropdownMenuGroup>
							{modes.map((m) => (
								<ModeItem
									key={m.value}
									mode={m}
									active={m.value === mode}
									onSelect={(value) => void switchMode(value)}
								/>
							))}
						</DropdownMenuGroup>
					</DropdownMenuContent>
				</DropdownMenu>
			)}

			{/* Office mode is workspace-scoped — every session there is `office` by
          construction, so the agent-mode picker hides, while the permission
          gate still applies and its picker stays accessible at every width. */}
			{!officeMode && density !== 'tight' && (
				<DropdownMenu>
					<PickerTrigger
						labelled={labelled}
						ariaLabel="代理模式"
						iconLabel={`代理模式：${agentModeLabel}`}
						label={agentModeLabel}
						icon={<ModeIcon mode={agent} />}
					/>
					<DropdownMenuContent align="start" side="top" className="w-44">
						<DropdownMenuLabel className={OVERLAY_HEADING}>
							代理模式
						</DropdownMenuLabel>
						<DropdownMenuSeparator />
						<DropdownMenuGroup>
							{agentModes.map((m) => (
								<ModeItem
									key={m.value}
									mode={m}
									active={m.value === agentMode}
									onSelect={(value) => void switchAgentMode(value)}
								/>
							))}
						</DropdownMenuGroup>
					</DropdownMenuContent>
				</DropdownMenu>
			)}

			{(officeMode || density !== 'tight') && (
				<DropdownMenu>
					<PickerTrigger
						labelled={labelled}
						ariaLabel="权限模式"
						iconLabel={`权限模式：${modeLabel}`}
						label={modeLabel}
						icon={<ModeIcon mode={permission} />}
					/>
					<DropdownMenuContent align="start" side="top" className="w-44">
						<DropdownMenuLabel className={OVERLAY_HEADING}>
							权限模式
						</DropdownMenuLabel>
						<DropdownMenuSeparator />
						<DropdownMenuGroup>
							{modes.map((m) => (
								<ModeItem
									key={m.value}
									mode={m}
									active={m.value === mode}
									onSelect={(value) => void switchMode(value)}
								/>
							))}
						</DropdownMenuGroup>
					</DropdownMenuContent>
				</DropdownMenu>
			)}
		</>
	);
}
