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
	Hammer,
	Route,
	Flag,
	FileText,
	SlidersHorizontal,
	ChevronsUpDown,
} from '@keyline-icons/react';
import { OVERLAY_HEADING } from '@/lib/theme';
import { cn } from '@/lib/utils';

import type { ToolbarDensity } from '@/features/chat/components/composer-bar/toolbar-density';
import styles from './mode-picker.module.css';
import { useRef, useState } from 'react';

import { PERMISSION_MODES, availableModes } from '@/lib/permission-modes';
export { PERMISSION_MODES };

export const AGENT_MODES = [
	{
		value: 'build',
		icon: Hammer,
		label: '构建',
		tone: 'text-blue-600 dark:text-blue-400',
	},
	{
		value: 'plan',
		icon: Route,
		label: '计划',
		tone: 'text-violet-600 dark:text-violet-400',
	},
	{
		value: 'goal',
		icon: Flag,
		label: '目标',
		tone: 'text-orange-700 dark:text-orange-400',
	},
	{
		value: 'office',
		icon: FileText,
		label: '工作',
		tone: 'text-blue-600 dark:text-blue-400',
	},
] as const;

type ModeSpec =
	(typeof AGENT_MODES)[number] | ReturnType<typeof availableModes>[number];

function ModeIcon({ mode }: { mode: ModeSpec }) {
	const Icon = mode.icon;
	return <Icon aria-hidden className={cn('size-3.5 shrink-0', mode.tone)} />;
}

/** Pill chrome shared by every left-hand control. `shrink-0` at every tier: a
 *  pill allowed to shrink collapses into a bordered sliver with no label. */
const PILL =
	'flex shrink-0 items-center gap-1.5 px-2.5 py-1 text-[12px] font-medium text-neutral-600 rounded-lg transition-colors hover:bg-neutral-100 data-[state=open]:bg-neutral-100 select-none cursor-pointer';

// Compact triggers drop only the text, keeping the menu affordance.
const ICON_PILL = cn(PILL, 'h-7 justify-center gap-0.5 px-1');
const chevron = (
	<ChevronsUpDown aria-hidden className="size-3.5 shrink-0 text-neutral-500" />
);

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
				{labelled && <span className="max-w-[7em] truncate">{label}</span>}
				{chevron}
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

const HINTS = {
	build: '直接动手，修改文件并验证结果',
	plan: '先梳理思路，制定实施计划',
	goal: '围绕目标持续推进，直到完成或受阻',
	office: '处理文档和日常工作',
};

function ModeChoice({
	choice,
	active,
	preview,
	onSelect,
}: {
	choice: ModeSpec;
	active: boolean;
	preview: boolean;
	onSelect: (value: string) => Promise<void>;
}) {
	const Icon = choice.icon;
	const item = useRef<HTMLDivElement>(null);
	// Each exiting tooltip must keep its own position when focus changes rows.
	const [placement, setPlacement] = useState({ open: false, offset: 6 });
	function handleOpenChange(open: boolean) {
		const target = item.current;
		const panel = target?.closest('[role=menu]');
		if (open && target && panel)
			setPlacement({
				open: true,
				offset:
					target.getBoundingClientRect().top -
					panel.getBoundingClientRect().top +
					6,
			});
		else setPlacement((prev) => ({ ...prev, open: false }));
	}

	const hint = 'desc' in choice ? choice.desc : HINTS[choice.value];
	return (
		<Tooltip
			open={placement.open}
			onOpenChange={handleOpenChange}
			delayDuration={320}
			disableHoverableContent
		>
			<TooltipTrigger asChild>
				<DropdownMenuItem
					textValue={choice.label}
					aria-label={choice.label}
					aria-current={active || undefined}
					data-current={active}
					onSelect={() => void onSelect(choice.value)}
					ref={item}
					className={cn(
						styles.tile,
						'px-0 py-1 text-xs font-medium focus:bg-transparent',
						!preview && 'focus-visible:bg-[var(--husk-overlay-highlight)]'
					)}
				>
					<span
						className={cn(
							'flex items-center gap-1',
							preview ? choice.tone : 'text-neutral-600'
						)}
					>
						<Icon aria-hidden className="size-3.5 shrink-0" />
						{choice.label}
					</span>
				</DropdownMenuItem>
			</TooltipTrigger>
			<TooltipContent
				side="top"
				sideOffset={placement.offset}
				className="pointer-events-none max-w-[min(18rem,85vw)] text-[11px]
					leading-4 text-balance"
			>
				{hint}
			</TooltipContent>
		</Tooltip>
	);
}

function ModeSection({
	alignStart = false,
	showTitle,
	title,
	choices,
	current,
	onSelect,
}: {
	alignStart?: boolean;
	showTitle: boolean;
	title: string;
	choices: readonly ModeSpec[];
	current: ModeSpec;
	onSelect: (value: string) => Promise<void>;
}) {
	const selected = choices.findIndex(
		(choice) => choice.value === current.value
	);
	const [preview, setPreview] = useState<number | null>(null);
	const position = preview ?? selected;
	// Keep four choices balanced in two rows and cap longer menus at three columns.
	const columns =
		choices.length === 4 ? 2 : Math.min(3, Math.max(1, choices.length));
	const rows = Math.ceil(choices.length / columns);
	const cellWidth = Math.max(
		58,
		...choices.map(({ label }) => label.length * 12 + 32)
	);
	const press = useRef<{
		id: number;
		x: number;
		y: number;
		dragging: boolean;
	} | null>(null);
	const suppressClick = useRef(false);

	function segment(event: React.PointerEvent<HTMLDivElement>) {
		const rect = event.currentTarget.getBoundingClientRect();
		if (
			!rect.width ||
			event.clientX < rect.left ||
			event.clientX >= rect.right ||
			event.clientY < rect.top ||
			event.clientY >= rect.bottom
		)
			return null;
		const column = Math.floor(
			((event.clientX - rect.left) * columns) / rect.width
		);
		const row = Math.floor(((event.clientY - rect.top) * rows) / rect.height);
		const index = row * columns + column;
		return index < choices.length ? index : null;
	}

	function cancelDrag() {
		press.current = null;
		setPreview(null);
	}

	return (
		<DropdownMenuGroup aria-label={title}>
			{showTitle && (
				<DropdownMenuLabel className={cn(OVERLAY_HEADING, 'py-1 text-xs')}>
					{title}
				</DropdownMenuLabel>
			)}

			<div
				className={cn(styles.track, alignStart && styles.alignStart)}
				style={{
					width: columns * cellWidth,
					gridTemplateColumns: `repeat(${columns}, 1fr)`,
				}}
				onPointerDown={(event) => {
					if (event.button !== 0 || event.isPrimary === false) return;
					suppressClick.current = false;
					press.current = {
						id: event.pointerId,
						x: event.clientX,
						y: event.clientY,
						dragging: false,
					};
					event.currentTarget.setPointerCapture(event.pointerId);
				}}
				onPointerMove={(event) => {
					const start = press.current;
					if (!start || start.id !== event.pointerId) return;
					if (Math.hypot(event.clientX - start.x, event.clientY - start.y) >= 4)
						start.dragging = true;
					if (start.dragging) setPreview(segment(event));
				}}
				onPointerCancel={cancelDrag}
				onLostPointerCapture={cancelDrag}
				onPointerUpCapture={(event) => {
					const start = press.current;
					if (!start || start.id !== event.pointerId) return;
					const track = event.currentTarget;
					cancelDrag();
					// Without capture, a regular tap already goes to the Radix item.
					if (!start.dragging && !track.hasPointerCapture(event.pointerId))
						return;
					event.preventDefault();
					suppressClick.current = true;
					const index = segment(event);
					if (index !== null) {
						// Let Radix handle selection and closing just as for Enter.
						track
							.querySelectorAll<HTMLElement>('[role="menuitem"]')
							[index]?.click();
					}
				}}
				onClickCapture={(event) => {
					if (suppressClick.current && event.detail > 0) {
						event.preventDefault();
						event.stopPropagation();
					}
				}}
			>
				{position >= 0 && (
					<span
						aria-hidden
						className={cn(styles.thumb, 'rounded-lg')}
						style={{
							width: 100 / columns + '%',
							height: 100 / rows + '%',
							transform: `translate(${(position % columns) * 100}%, ${Math.floor(position / columns) * 100}%)`,
						}}
					/>
				)}
				{choices.map((choice, index) => (
					<ModeChoice
						key={choice.value}
						choice={choice}
						active={selected === index}
						preview={position === index}
						onSelect={onSelect}
					/>
				))}
			</div>
		</DropdownMenuGroup>
	);
}

const PANEL =
	'max-w-[calc(100vw-1rem)] max-h-[min(20rem,var(--radix-dropdown-menu-content-available-height))] overflow-y-auto';

function moveAcross(event: React.KeyboardEvent<HTMLDivElement>) {
	if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
	const items = Array.from(
		event.currentTarget.querySelectorAll<HTMLElement>('[role="menuitem"]')
	);
	const index = items.indexOf(event.target as HTMLElement);
	const next = items[index + (event.key === 'ArrowRight' ? 1 : -1)];
	if (next) {
		event.preventDefault();
		next.focus();
	}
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
	const folded = density === 'tight' && !officeMode;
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
	const agents = (
		<ModeSection
			showTitle={folded}
			title="代理模式"
			choices={agentModes}
			current={agent}
			onSelect={switchAgentMode}
		/>
	);
	const permissions = (
		<ModeSection
			alignStart
			showTitle={folded}
			title="权限模式"
			choices={modes}
			current={permission}
			onSelect={switchMode}
		/>
	);
	return (
		<>
			{folded && (
				<DropdownMenu>
					<DropdownMenuTrigger asChild>
						<button
							type="button"
							ref={collapsedTrigger}
							aria-label="模式与权限"
							className={cn(ICON_PILL, 'size-7 p-0')}
						>
							<SlidersHorizontal
								aria-hidden
								className="size-3.5 text-neutral-500"
							/>
						</button>
					</DropdownMenuTrigger>
					<DropdownMenuContent
						align="start"
						side="top"
						className={PANEL}
						onKeyDown={moveAcross}
						onKeyDownCapture={trackKeyboardClose}
						onCloseAutoFocus={() => restoreFocus(collapsedTrigger.current)}
					>
						{agents}
						<DropdownMenuSeparator />
						{permissions}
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
					<DropdownMenuContent
						align="start"
						side="top"
						className={PANEL}
						onKeyDown={moveAcross}
					>
						{agents}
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
					<DropdownMenuContent
						align="start"
						side="top"
						className={PANEL}
						onKeyDown={moveAcross}
					>
						{permissions}
					</DropdownMenuContent>
				</DropdownMenu>
			)}
		</>
	);
}
