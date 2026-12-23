import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from 'react';
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuGroup,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { TruncatedText } from '@/components/ui/truncated-text';
import { useScrollEdges } from '@/components/ui/scroll-edges';
import { ReasoningEffort } from '@/components/ui/reasoning-effort';
import { TooltipSimple } from '@/components/ui/tooltip';
import { THINKING_LEVELS, thinkingTone } from '@/lib/thinking';
import { groupOptions } from '@/lib/group-options';
import { cn } from '@/lib/utils';
import {
	INK_OVERLAY_SECONDARY,
	OVERLAY_HEADING,
	SURFACE_OVERLAY_FOCUS,
	SURFACE_OVERLAY_HOVER,
	SURFACE_OVERLAY_SELECTED,
} from '@/lib/theme';
import type { ToolbarDensity } from '@/features/chat/components/composer-bar/toolbar-density';
import {
	Bot,
	Brain,
	Check,
	ChevronLeft,
	ChevronRight,
	ChevronsUpDown,
	GitFork,
	Zap,
} from '@keyline-icons/react';
import type * as agent from '@/lib/agent-ipc/index';

/** The picker's primary label: the `name` set in settings, falling back to the
 *  wire id when the config declares none. */
export function modelLabel(m: agent.ModelItem): string {
	return m.name?.trim() || m.model;
}

/** The picker's small second line — the raw model id, what actually goes on
 *  the wire and what `/model` expects. Empty when the id IS the label, so a
 *  nameless model never prints its own name twice; the provider is the row's
 *  section heading, not a sub-label. */
function modelSubLabel(m: agent.ModelItem): string {
	return modelLabel(m) !== m.model ? m.model : '';
}

/** Full name of a thinking tier — `THINKING_LEVELS` is the one list. */
function tierLabel(value: string): string {
	return THINKING_LEVELS.find((level) => level.value === value)?.label ?? value;
}

const FAST_INK = 'text-purple-700 dark:text-purple-300';

const FAST_LABELS = {
	off: '默认',
	fast: 'Fast',
	ultra_fast: 'Ultra Fast',
} as const;

export function effectiveFastTier(
	model: agent.ModelItem | undefined,
	tier: agent.FastTier = 'off'
): agent.FastTier {
	if (tier === 'fast' && model?.supports_fast_mode) return tier;
	if (tier === 'ultra_fast' && model?.supports_ultra_fast_mode) return tier;
	return 'off';
}

function FastIndicator({
	tier,
	toolbar = false,
	animate = false,
}: {
	tier: agent.FastTier;
	toolbar?: boolean;
	animate?: boolean;
}) {
	const active = tier !== 'off';
	const ultra = tier === 'ultra_fast';
	const size = toolbar ? 'size-3' : 'size-3.5';
	return (
		<span
			role="img"
			aria-hidden={!active}
			aria-label={active ? `${FAST_LABELS[tier]} 已开启` : undefined}
			className={cn(
				'inline-flex shrink-0 items-center overflow-hidden',
				FAST_INK,
				animate &&
					`transition-[width,margin-left,opacity] duration-200 ease-out
					motion-reduce:transition-none`,
				toolbar && [
					// Collapse the trigger's flex gap with the icon.
					!active ? '-ml-1.5 w-0 opacity-0' : ultra ? 'w-5' : 'w-3',
				]
			)}
		>
			<Zap aria-hidden="true" className={cn('shrink-0', size)} />
			{(toolbar || ultra) && (
				<Zap
					aria-hidden="true"
					className={cn(
						'-ml-1 shrink-0',
						animate &&
							`transition-opacity duration-200 ease-out
							motion-reduce:transition-none`,
						size,
						!ultra && 'opacity-0'
					)}
				/>
			)}
		</span>
	);
}

function SummaryRow({
	icon,
	label,
	value,
	status,
	disabled,
	onOpen,
}: {
	icon: React.ReactNode;
	label: string;
	value?: string;
	status?: React.ReactNode;
	disabled?: boolean;
	onOpen: () => void;
}) {
	return (
		<DropdownMenuItem
			disabled={disabled}
			// The row only navigates: the popover must stay open for the level it
			// opens (Radix closes a menu on select by default).
			onSelect={(e) => {
				e.preventDefault();
				onOpen();
			}}
			className="min-w-0 cursor-pointer gap-2 text-xs"
		>
			<span className={cn('flex-none', INK_OVERLAY_SECONDARY)}>{icon}</span>
			<span className="shrink-0 font-medium">{label}</span>
			<span className="flex-1" />
			{value && (
				<TruncatedText
					side="left"
					text={value}
					className={cn('min-w-0 truncate', INK_OVERLAY_SECONDARY)}
				/>
			)}
			{status}
			<ChevronRight
				className={cn('size-3.5 flex-none', INK_OVERLAY_SECONDARY)}
			/>
		</DropdownMenuItem>
	);
}

/** The picker's one scrolling list. It carries the same edge fade as the
 *  session sidebar: a row dissolving under the header instead of being cut
 *  mid-line by the separator above it. Mounted only while the 模型 level is
 *  open, so the hook measures the list rather than a missing ref. */
function ModelList({ children }: { children: React.ReactNode }) {
	const ref = useRef<HTMLDivElement>(null);
	useScrollEdges(ref, 'fade');
	return (
		<DropdownMenuGroup
			ref={ref}
			className="max-h-[min(14rem,calc(var(--radix-dropdown-menu-content-available-height)-3rem))]
				overflow-x-hidden overflow-y-auto"
		>
			{children}
		</DropdownMenuGroup>
	);
}

/** The header every drilled-in level carries: back arrow, title, and whatever
 *  the level wants on the right (a wire mapping, a count). */
function LevelHeader({
	title,
	onBack,
	trailing,
}: {
	title: string;
	onBack: () => void;
	trailing?: React.ReactNode;
}) {
	return (
		<div className="flex items-center gap-1 px-2 py-1">
			<button
				type="button"
				aria-label="返回"
				onClick={(e) => {
					e.stopPropagation();
					onBack();
				}}
				className={cn(
					`relative flex size-5 flex-none items-center justify-center rounded-md
					transition-colors after:absolute after:-inset-y-1 after:-right-1
					after:-left-2 hover:text-neutral-800`,
					INK_OVERLAY_SECONDARY,
					SURFACE_OVERLAY_HOVER
				)}
			>
				<ChevronLeft className="size-4" />
			</button>
			<span className={cn('text-xs leading-5', OVERLAY_HEADING)}>{title}</span>
			{trailing && (
				<div className="ml-auto flex items-center gap-2">{trailing}</div>
			)}
		</div>
	);
}

type View = 'root' | 'manual' | 'models' | 'thinking';

const SPEED_MENU_GAP = 6;
const SPEED_VIEWPORT_MARGIN = 10;
const SPEED_MENU_REM = 11; // w-44

type SpeedPlacement = {
	side: 'right' | 'top';
	align: 'start' | 'end';
	sideOffset: number;
	alignOffset: number;
};

/** Cross-fades between the picker's levels and animates the box height, so a
 *  drill-in grows out of the summary instead of hard-swapping from one size to
 *  the next. The measured child is a sibling of the animated box, not inside
 *  it, so its natural height is never confused with the height being tweened. */
function LevelSwitch({
	view,
	children,
	onReadyChange,
}: {
	view: View;
	children: React.ReactNode;
	onReadyChange: (ready: boolean) => void;
}) {
	const measureRef = useRef<HTMLDivElement>(null);
	const [height, setHeight] = useState<number | undefined>(undefined);
	// The first measurement lands with the popover's own opening animation: no
	// tween from zero.
	const settled = useRef(false);
	const targetHeight = useRef<number>(undefined);
	const moving = useRef(false);

	useLayoutEffect(() => {
		onReadyChange(false);
		const el = measureRef.current;
		if (!el) return;
		const motion = window.matchMedia('(prefers-reduced-motion: reduce)');
		const apply = () => {
			// Clamped to the popover's own ceiling; the lists scroll inside it.
			const next = Math.min(el.offsetHeight, 320);
			if (
				settled.current &&
				!motion.matches &&
				targetHeight.current !== undefined &&
				Math.abs(next - targetHeight.current) > 0.5
			) {
				moving.current = true;
				onReadyChange(false);
			}
			targetHeight.current = next;
			setHeight(next);
			settled.current = true;
			if (!moving.current) onReadyChange(true);
		};
		const finishReduced = () => {
			if (motion.matches) {
				moving.current = false;
				onReadyChange(true);
			}
		};
		apply();
		const ro = new ResizeObserver(apply);
		ro.observe(el);
		motion.addEventListener('change', finishReduced);
		return () => {
			ro.disconnect();
			motion.removeEventListener('change', finishReduced);
		};
	}, [view, onReadyChange]);

	return (
		<div
			className={cn(
				'overflow-hidden',
				settled.current &&
					`transition-[height] duration-200 ease-out
					motion-reduce:transition-none`
			)}
			style={{ height }}
			onTransitionEnd={(event) => {
				if (
					event.target === event.currentTarget &&
					event.propertyName === 'height'
				) {
					moving.current = false;
					onReadyChange(true);
				}
			}}
		>
			<div ref={measureRef} key={view}>
				{children}
			</div>
		</div>
	);
}

export function ModelPicker({
	activeModel,
	activeProvider,
	models,
	onSelectModel,
	hasReasoning,
	activeThinkingLevel,
	thinkingMap,
	effectiveThinkingLevels,
	onSelectThinkingLevel,
	orch,
	activeFastMode = 'off',
	animateFastMode = false,
	fastModePending = false,
	onSelectFastMode,
	open: openProp,
	onOpenChange,
	density = 'full',
	configured = true,
	onConfigureModel,
}: {
	activeModel: string;
	activeProvider: string;
	models: agent.ModelItem[];
	onSelectModel: (provider: string, model: string) => Promise<void>;
	hasReasoning: boolean;
	activeThinkingLevel: string;
	thinkingMap?: Record<string, string | null>;
	effectiveThinkingLevels: readonly { value: string; token: string }[];
	onSelectThinkingLevel: (level: string) => Promise<void>;
	orch?: {
		mode: agent.OrchMode;
		configured: boolean;
		pending: boolean;
		select: (mode: agent.OrchMode) => Promise<void>;
	};
	activeFastMode?: agent.FastTier;
	animateFastMode?: boolean;
	fastModePending?: boolean;
	onSelectFastMode?: (tier: agent.FastTier) => Promise<void>;
	/** Controlled open state — `/model` opens the picker from the panel, which
	 *  the trigger alone cannot do. Uncontrolled when absent. */
	open?: boolean;
	onOpenChange?: (open: boolean) => void;
	/** The toolbar's width tier — caps the name, then drops the tier's word. */
	density?: ToolbarDensity;
	/** False when no provider is configured: there is no model to pick, so the
	 *  trigger asks for one instead of naming a placeholder. */
	configured?: boolean;
	onConfigureModel?: (page: 'model' | 'orch') => void;
}) {
	const hasOrch = Boolean(orch?.configured);
	const automatic = configured && hasOrch && orch!.mode !== 'off';
	// The active model's config entry — supplies the display name. `undefined`
	// when the model isn't in the configured list (a hand-encoded `/model`
	// target, or a config edited outside the app): the raw id is then the only
	// thing we can show.
	const activeItem = models.find(
		(model) => model.model === activeModel && model.provider === activeProvider
	);
	const hasUltra = !!activeItem?.supports_ultra_fast_mode;
	const [selectedView, setView] = useState<View>('root');
	const view: View =
		selectedView === 'root' && !hasOrch ? 'manual' : selectedView;
	const trigger = useRef<HTMLButtonElement>(null);
	const content = useRef<HTMLDivElement>(null);
	const keyboardClose = useRef(false);
	// True while the effort slider has the pointer: the popup must survive a drag
	// that ends past its edge, so every outside-dismiss is cancelled meanwhile.
	const effortDragging = useRef(false);
	const [readyView, setReadyView] = useState<View | null>(null);
	const handleLevelReady = useCallback(
		(ready: boolean) => setReadyView(ready ? view : null),
		[view]
	);
	const [selfOpen, setSelfOpen] = useState(false);
	const open = openProp ?? selfOpen;
	const [speedOpen, setSpeedOpen] = useState(false);
	const speedMenuOpen = open && view === 'thinking' && hasUltra && speedOpen;
	const speedTrigger = useRef<HTMLButtonElement>(null);
	const speedContent = useRef<HTMLDivElement>(null);
	const speedKeyboardOpen = useRef(false);
	const speedKeyboardClose = useRef(false);
	const [speedPlacement, setSpeedPlacement] = useState<SpeedPlacement>({
		side: 'right',
		align: 'start',
		sideOffset: 19,
		alignOffset: -9,
	});
	const measureSpeedPlacement = useCallback(() => {
		const parentRect = content.current?.getBoundingClientRect();
		const triggerRect = speedTrigger.current?.getBoundingClientRect();
		if (!parentRect || !triggerRect) return;
		const rootFontSize =
			Number.parseFloat(getComputedStyle(document.documentElement).fontSize) ||
			16;
		const neededRight =
			SPEED_MENU_REM * rootFontSize + SPEED_MENU_GAP + SPEED_VIEWPORT_MARGIN;
		const rightGap = Math.max(
			0,
			Math.round(parentRect.right - triggerRect.right)
		);
		const topGap = Math.max(0, Math.round(triggerRect.top - parentRect.top));
		const spaceRight = window.innerWidth - parentRect.right;
		if (spaceRight >= neededRight) {
			setSpeedPlacement({
				side: 'right',
				align: 'start',
				sideOffset: rightGap + SPEED_MENU_GAP,
				alignOffset: -topGap,
			});
		} else {
			setSpeedPlacement({
				side: 'top',
				align: 'end',
				sideOffset: topGap + SPEED_MENU_GAP,
				alignOffset: -rightGap,
			});
		}
	}, []);
	useLayoutEffect(() => {
		if (!speedMenuOpen) return;
		measureSpeedPlacement();
		window.addEventListener('resize', measureSpeedPlacement);
		return () => window.removeEventListener('resize', measureSpeedPlacement);
	}, [speedMenuOpen, measureSpeedPlacement]);
	useEffect(() => {
		if (!open || view !== 'thinking' || !hasUltra) setSpeedOpen(false);
	}, [open, view, hasUltra]);
	useEffect(() => {
		if (!speedMenuOpen || !speedKeyboardOpen.current) return;
		speedKeyboardOpen.current = false;
		speedContent.current
			?.querySelector<HTMLElement>(
				'[role="menuitemradio"][aria-checked="true"], [role="menuitemradio"]'
			)
			?.focus({ preventScroll: true });
	}, [speedMenuOpen]);
	const handleSpeedOpenChange = (next: boolean) => {
		if (next) measureSpeedPlacement();
		setSpeedOpen(next);
	};
	const isInsideSpeedMenu = (target: EventTarget | null) =>
		target instanceof Node &&
		(Boolean(speedContent.current?.contains(target)) ||
			(target instanceof Element &&
				Boolean(target.closest('[data-fast-speed-menu]'))));
	useLayoutEffect(() => {
		if (!open || !keyboardClose.current) return;
		const selector =
			view === 'thinking'
				? '[role="slider"], [role="switch"], [role="menuitem"]'
				: '[role="menuitem"]:not([data-disabled])';
		content.current
			?.querySelector<HTMLElement>(selector)
			?.focus({ preventScroll: true });
	}, [open, view]);
	const setOpen = (next: boolean) => {
		setSelfOpen(next);
		if (!next) {
			setSpeedOpen(false);
			setView('root');
		}
		onOpenChange?.(next);
	};

	const manualLabel = activeItem
		? modelLabel(activeItem)
		: activeModel || '未选择';
	const modelSections = useMemo(
		() =>
			groupOptions(
				models,
				(m) => m.provider || undefined,
				(a, b) => modelLabel(a).localeCompare(modelLabel(b))
			),
		[models]
	);
	/** The wire value the active tier rewrites to, when the model remaps it
	 *  (e.g. picking Low sends `max`) — shown so the control never lies. */
	const thinkingOverride =
		thinkingMap?.[activeThinkingLevel] &&
		thinkingMap[activeThinkingLevel] !== activeThinkingLevel
			? thinkingMap[activeThinkingLevel]
			: null;
	const tiers = effectiveThinkingLevels.map((level) => ({
		value: level.value,
		token: level.token,
		label: tierLabel(level.value),
	}));
	const thinkingAvailable = configured && hasReasoning && tiers.length > 0;
	const fastAvailable = Boolean(
		configured &&
		(activeItem?.supports_fast_mode || hasUltra) &&
		onSelectFastMode
	);
	const fastActive = fastAvailable && activeFastMode !== 'off';
	const fastLabel = FAST_LABELS[activeFastMode];
	const fastToggle = !fastAvailable ? null : hasUltra ? (
		<DropdownMenu open={speedMenuOpen} onOpenChange={handleSpeedOpenChange}>
			<TooltipSimple
				content="更快速的吐字模式，可能会产生额外费用"
				sideOffset={12}
				disabled={speedMenuOpen}
				onEscapeKeyDown={() => {
					keyboardClose.current = true;
					setOpen(false);
				}}
			>
				<DropdownMenuTrigger asChild>
					<button
						ref={speedTrigger}
						type="button"
						role="menuitem"
						aria-label={`加速模式，当前${fastLabel}`}
						aria-busy={fastModePending}
						aria-disabled={fastModePending || undefined}
						onPointerDown={() => {
							speedKeyboardOpen.current = false;
						}}
						onKeyDown={(event) => {
							if (
								['Enter', ' ', 'ArrowDown', 'ArrowRight'].includes(event.key)
							) {
								speedKeyboardOpen.current = true;
							}
							if (event.key === 'ArrowRight') {
								event.preventDefault();
								handleSpeedOpenChange(true);
							}
						}}
						className={cn(
							`relative flex h-5 shrink-0 cursor-pointer items-center
								justify-center gap-1 rounded-lg px-1 text-xs outline-none
								select-none`,
							SURFACE_OVERLAY_HOVER,
							SURFACE_OVERLAY_FOCUS,
							speedMenuOpen && SURFACE_OVERLAY_SELECTED
						)}
					>
						<Zap
							aria-hidden="true"
							className={cn(
								'size-4',
								fastActive ? FAST_INK : INK_OVERLAY_SECONDARY
							)}
						/>
						<span
							className={cn(
								'text-xs',
								fastActive ? FAST_INK : INK_OVERLAY_SECONDARY
							)}
						>
							{fastLabel}
						</span>
						<ChevronRight
							aria-hidden="true"
							className={cn(
								`size-3 transition-transform duration-150
									ease-[cubic-bezier(0.23,1,0.32,1)]
									motion-reduce:transition-none`,
								INK_OVERLAY_SECONDARY,
								speedMenuOpen && speedPlacement.side === 'top' && '-rotate-90'
							)}
						/>
					</button>
				</DropdownMenuTrigger>
			</TooltipSimple>
			<DropdownMenuContent
				ref={speedContent}
				data-fast-speed-menu=""
				side={speedPlacement.side}
				align={speedPlacement.align}
				sideOffset={speedPlacement.sideOffset}
				alignOffset={speedPlacement.alignOffset}
				collisionPadding={8}
				className="w-44 max-w-[calc(100vw-1rem)]"
				onEscapeKeyDown={() => {
					speedKeyboardClose.current = true;
				}}
				onKeyDown={(event) => {
					if (event.key === 'ArrowLeft') {
						event.preventDefault();
						speedKeyboardClose.current = true;
						setSpeedOpen(false);
					}
				}}
				onCloseAutoFocus={() => {
					if (speedKeyboardClose.current)
						speedTrigger.current?.focus({ preventScroll: true });
					speedKeyboardClose.current = false;
				}}
				onInteractOutside={() => {
					speedKeyboardClose.current = false;
				}}
			>
				<DropdownMenuRadioGroup
					value={activeFastMode}
					aria-label="加速模式"
					aria-busy={fastModePending}
				>
					{(['off', 'fast', 'ultra_fast'] as const).map((tier) =>
						effectiveFastTier(activeItem, tier) === tier ? (
							<DropdownMenuRadioItem
								key={tier}
								value={tier}
								aria-label={FAST_LABELS[tier]}
								aria-disabled={fastModePending || undefined}
								className="gap-2 pl-7 text-xs"
								onSelect={(event) => {
									event.preventDefault();
									if (!fastModePending && tier !== activeFastMode)
										void onSelectFastMode?.(tier);
								}}
							>
								<span className="flex-1 font-medium">{FAST_LABELS[tier]}</span>
								{tier !== 'off' && (
									<span aria-hidden="true">
										<FastIndicator tier={tier} />
									</span>
								)}
							</DropdownMenuRadioItem>
						) : null
					)}
				</DropdownMenuRadioGroup>
			</DropdownMenuContent>
		</DropdownMenu>
	) : (
		<TooltipSimple
			content="更快速的吐字模式，可能会产生额外费用"
			sideOffset={12}
			onEscapeKeyDown={() => {
				keyboardClose.current = true;
				setOpen(false);
			}}
		>
			<DropdownMenuItem
				density="compact"
				role="switch"
				aria-checked={fastActive}
				aria-label="Fast 模式"
				aria-busy={fastModePending}
				aria-disabled={fastModePending || undefined}
				className="h-5 w-5 shrink-0 justify-center"
				onSelect={(event) => {
					event.preventDefault();
					if (fastModePending) return;
					void onSelectFastMode?.(fastActive ? 'off' : 'fast');
				}}
			>
				<Zap
					aria-hidden="true"
					className={cn(
						'size-4',
						fastActive ? FAST_INK : INK_OVERLAY_SECONDARY
					)}
				/>
			</DropdownMenuItem>
		</TooltipSimple>
	);

	/** How much of the model name the trigger may print. Full keeps a cap so a
	 *  long id cannot stretch a roomy row; below full the name takes whatever the
	 *  row has left and truncates only when that runs out — a fixed cap there cut
	 *  it short while space sat empty beside it. */
	const nameCap = density === 'full' ? 'max-w-[180px]' : 'max-w-full';
	const activeTierToken =
		tiers.find((l) => l.value === activeThinkingLevel)?.token ??
		activeThinkingLevel;

	return (
		<DropdownMenu open={open} onOpenChange={setOpen}>
			<DropdownMenuTrigger asChild>
				<button
					type="button"
					ref={trigger}
					aria-label={
						configured
							? automatic
								? '当前模型: 编排器'
								: `当前模型: ${manualLabel} (${activeProvider}/${activeModel})${fastActive ? `，${fastLabel} 已开启` : ''}`
							: '当前模型: 未配置，点击设置模型'
					}
					className={cn(
						`flex min-w-0 cursor-pointer items-center gap-1.5 rounded-lg px-2.5
						py-1 text-[12px] font-medium text-neutral-600 transition-colors
						select-none hover:bg-neutral-100`,
						// Below full the trigger is the one thing on the row that gives way:
						// it may shrink, and only its name truncates inside it.
						density !== 'full' && 'shrink'
					)}
				>
					{automatic && (
						<GitFork aria-hidden="true" className="size-3.5 shrink-0" />
					)}
					<span
						className={cn(
							'min-w-0 truncate',
							nameCap,
							configured
								? // No display name → the label IS the id; keep the old mono
									// look instead of re-styling an identifier as prose.
									!automatic &&
										(!activeItem || modelLabel(activeItem) === activeModel) &&
										'font-mono text-[11.5px]'
								: 'text-neutral-500'
						)}
					>
						{automatic ? '编排器' : configured ? manualLabel : '设置模型'}
					</span>
					{!automatic && thinkingAvailable && density !== 'tight' && (
						<span
							className="flex shrink-0 items-center gap-1 border-l
								border-[color-mix(in_srgb,var(--husk-n200)_70%,transparent)]
								pl-1.5"
						>
							<Brain
								className={cn(
									'h-3 w-3 shrink-0',
									activeThinkingLevel === 'off' ? 'text-neutral-400' : FAST_INK
								)}
							/>
							<span
								className="max-w-[5em] truncate text-[11px] text-neutral-500"
							>
								{activeTierToken}
							</span>
						</span>
					)}
					<FastIndicator
						toolbar
						animate={animateFastMode && !automatic}
						tier={!automatic && fastActive ? activeFastMode : 'off'}
					/>
					<ChevronsUpDown className="h-3.5 w-3.5 shrink-0 text-neutral-500" />
				</button>
			</DropdownMenuTrigger>

			<DropdownMenuContent
				ref={content}
				align="end"
				side="top"
				className={cn(
					`max-h-[min(20rem,var(--radix-dropdown-menu-content-available-height))]
					max-w-[calc(100vw-1rem)] overflow-hidden`,
					`transition-[width] duration-200 ease-out
					motion-reduce:transition-none`,
					!configured || view === 'thinking'
						? 'w-80'
						: view === 'root'
							? 'w-44'
							: 'w-60'
				)}
				onEscapeKeyDown={() => {
					keyboardClose.current = true;
				}}
				onKeyDownCapture={(event) => {
					keyboardClose.current = ['Enter', ' ', 'Escape'].includes(event.key);
				}}
				onCloseAutoFocus={() => {
					if (keyboardClose.current)
						trigger.current?.focus({ preventScroll: true });
					keyboardClose.current = false;
				}}
				// A drag that starts on the effort slider is one gesture, wherever it
				// ends: dismissing on the release would make the last tiers unreachable.
				onPointerDownOutside={(e) => {
					if (effortDragging.current || isInsideSpeedMenu(e.target))
						e.preventDefault();
				}}
				onFocusOutside={(e) => {
					if (effortDragging.current || isInsideSpeedMenu(e.target))
						e.preventDefault();
				}}
				onInteractOutside={(e) => {
					if (isInsideSpeedMenu(e.target)) {
						e.preventDefault();
						return;
					}
					keyboardClose.current = false;
					if (effortDragging.current) e.preventDefault();
				}}
			>
				<LevelSwitch view={view} onReadyChange={handleLevelReady}>
					{!configured ? (
						// No provider in the config: there is no list to show, and a made-up
						// `default` row here is exactly the entry nothing can delete.
						<>
							<DropdownMenuLabel className={OVERLAY_HEADING}>
								模型设置
							</DropdownMenuLabel>
							<DropdownMenuSeparator />
							<div
								className={cn(
									'flex flex-col gap-2 px-3 py-3 text-[12px]',
									INK_OVERLAY_SECONDARY
								)}
							>
								<span>尚未配置模型。请先在设置里添加提供商和模型。</span>
								<button
									type="button"
									onClick={() => {
										setOpen(false);
										onConfigureModel?.('model');
									}}
									className={cn(
										`self-start rounded-lg border border-neutral-200 px-2.5 py-1
											text-[12px] font-medium text-neutral-800
											transition-colors`,
										SURFACE_OVERLAY_HOVER
									)}
								>
									打开模型设置
								</button>
							</div>
						</>
					) : (
						<>
							{view === 'root' && hasOrch && orch && (
								<DropdownMenuGroup>
									<DropdownMenuItem
										aria-current={automatic || undefined}
										disabled={orch.pending}
										className="cursor-pointer gap-2 text-xs"
										onSelect={() => {
											if (orch.mode !== 'on') void orch.select('on');
										}}
									>
										<GitFork
											aria-hidden="true"
											className={cn('size-3.5 shrink-0', INK_OVERLAY_SECONDARY)}
										/>
										<span className="flex-1 font-medium">编排器</span>
										{automatic && (
											<Check aria-hidden="true" className="size-3.5" />
										)}
									</DropdownMenuItem>
									<SummaryRow
										icon={<Bot aria-hidden="true" className="size-3.5" />}
										label="模型"
										onOpen={() => setView('manual')}
									/>
								</DropdownMenuGroup>
							)}

							{view === 'manual' && (
								<>
									{hasOrch ? (
										<LevelHeader
											title="模型与思考"
											onBack={() => setView('root')}
										/>
									) : (
										<DropdownMenuLabel className={OVERLAY_HEADING}>
											模型与思考
										</DropdownMenuLabel>
									)}
									<DropdownMenuSeparator />
									<DropdownMenuGroup>
										<SummaryRow
											icon={<Bot className="size-3.5" />}
											label="模型"
											value={
												activeItem
													? modelLabel(activeItem)
													: activeModel || '未选择'
											}
											onOpen={() => setView('models')}
										/>
										<SummaryRow
											icon={<Brain className="size-3.5" />}
											label="思考"
											value={
												thinkingAvailable
													? tierLabel(activeThinkingLevel)
													: '该模型不支持思考等级'
											}
											status={
												fastActive ? (
													<FastIndicator tier={activeFastMode} />
												) : undefined
											}
											disabled={!thinkingAvailable && !fastAvailable}
											onOpen={() => setView('thinking')}
										/>
									</DropdownMenuGroup>
								</>
							)}

							{view === 'models' && (
								<>
									<LevelHeader title="模型" onBack={() => setView('manual')} />
									<DropdownMenuSeparator />
									{models.length > 0 ? (
										<ModelList>
											{/* One section per provider, alphabetical — the provider map
                    upstream carries no order of its own. */}
											{modelSections.map((section, i) => (
												<div key={section.group ?? `solo-${i}`}>
													{i > 0 && <DropdownMenuSeparator />}
													{section.group && (
														<DropdownMenuLabel
															className={cn(
																'truncate text-[11px] font-medium',
																INK_OVERLAY_SECONDARY
															)}
														>
															{section.group}
														</DropdownMenuLabel>
													)}
													{section.items.map((item) => {
														const active =
															!automatic &&
															item.model === activeModel &&
															item.provider === activeProvider;
														return (
															<DropdownMenuItem
																key={`${item.provider}/${item.model}`}
																// Stay open and return to 模型与思考 so the reader can
																// adjust thinking/fast for the model they just picked.
																onSelect={(e) => {
																	e.preventDefault();
																	void onSelectModel(item.provider, item.model);
																	setView('manual');
																}}
																className="flex min-w-0 cursor-pointer
																	items-center justify-between overflow-hidden
																	py-2 text-xs"
															>
																<div
																	className="flex min-w-0 flex-1 flex-col pr-2"
																>
																	<TruncatedText
																		text={modelLabel(item)}
																		className="truncate font-medium
																			text-neutral-900"
																	/>
																	{modelSubLabel(item) && (
																		<TruncatedText
																			text={modelSubLabel(item)}
																			className={cn(
																				'truncate font-mono text-[10px]',
																				INK_OVERLAY_SECONDARY
																			)}
																		/>
																	)}
																</div>
																{active && (
																	<Check
																		className="size-3.5 shrink-0
																			text-neutral-800"
																	/>
																)}
															</DropdownMenuItem>
														);
													})}
												</div>
											))}
										</ModelList>
									) : (
										<div
											className={cn(
												'px-3 py-3 text-center text-xs',
												INK_OVERLAY_SECONDARY
											)}
										>
											未检测到模型
										</div>
									)}
								</>
							)}

							{view === 'thinking' && (
								<>
									<LevelHeader
										title="思考"
										onBack={() => setView('manual')}
										trailing={
											<>
												{thinkingOverride && (
													<span
														className={cn(
															'max-w-28 truncate font-mono text-[10px]',
															INK_OVERLAY_SECONDARY
														)}
													>
														→ {thinkingOverride}
													</span>
												)}
												{fastToggle}
											</>
										}
									/>
									<DropdownMenuSeparator />
									<div className="px-2 pt-1.5 pb-2">
										{/* The stepped control: stops follow the active model's own
                  tiers, and one gesture reports the tier it landed on. */}
										{thinkingAvailable ? (
											<ReasoningEffort
												accent={
													!fastActive
														? 'blue'
														: activeFastMode === 'ultra_fast'
															? 'ultra'
															: 'purple'
												}
												effectsEnabled={readyView === 'thinking'}
												stops={tiers.map((tier) => tier.label)}
												levelTones={tiers.map((tier) =>
													thinkingTone(tier.value)
												)}
												value={Math.max(
													0,
													tiers.findIndex(
														(tier) => tier.value === activeThinkingLevel
													)
												)}
												label={
													activeItem ? modelLabel(activeItem) : activeModel
												}
												ariaLabel="思考等级"
												onDraggingChange={(dragging) => {
													effortDragging.current = dragging;
												}}
												onChange={(index) => {
													const tier = tiers[index];
													if (tier && tier.value !== activeThinkingLevel) {
														void onSelectThinkingLevel(tier.value);
													}
												}}
											/>
										) : (
											<p className={cn('py-1 text-xs', INK_OVERLAY_SECONDARY)}>
												此模型没有可调思考等级。
											</p>
										)}
									</div>
								</>
							)}
						</>
					)}
				</LevelSwitch>
			</DropdownMenuContent>
		</DropdownMenu>
	);
}
