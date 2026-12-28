import {
	useCallback,
	useEffect,
	useLayoutEffect,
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
import { ReasoningEffort } from '@/components/ui/reasoning-effort';
import { Switch } from '@/components/ui/switch';
import { Skeleton } from '@/components/ui/skeleton';
import { TooltipSimple } from '@/components/ui/tooltip';
import { THINKING_LEVELS, thinkingTone } from '@/lib/thinking';
import { cn } from '@/lib/utils';
import {
	INK_OVERLAY_SECONDARY,
	OVERLAY_HEADING,
	SURFACE_OVERLAY_FOCUS,
	SURFACE_OVERLAY_HOVER,
	SURFACE_OVERLAY_SELECTED,
} from '@/lib/theme';
import type { ToolbarDensity } from '@/features/chat/components/composer-bar/toolbar-density';
import { OrchSwitchPanel } from '@/features/chat/components/composer-bar/orch-ascii';
import orchStyles from '@/features/chat/components/composer-bar/orch-ascii.module.css';
import {
	Bot,
	Brain,
	ChevronRight,
	ChevronsUpDown,
	GitFork,
	Zap,
} from '@keyline-icons/react';
import { Zap as ZapFilled } from '@keyline-icons/react/fill';
import type * as agent from '@/lib/agent-ipc/index';

import { ModelPanel, modelLabel } from './model-list';
import { LevelHeader } from './picker-header';
export { modelLabel } from './model-list';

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

type View = 'manual' | 'models' | 'thinking';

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
	loading = false,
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
		animate?: boolean;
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
	/** True only before the first `model_info` lands so the trigger never flashes
	 *  a placeholder or stale model name ahead of `编排器`. */
	loading?: boolean;
	onConfigureModel?: (page: 'model' | 'orch') => void;
}) {
	const hasOrch = Boolean(orch?.configured);
	const automatic = configured && hasOrch && orch!.mode !== 'off';
	const animateOrch = Boolean(orch?.animate);
	// The active model's config entry — supplies the display name. `undefined`
	// when the model isn't in the configured list (a hand-encoded `/model`
	// target, or a config edited outside the app): the raw id is then the only
	// thing we can show.
	const activeItem = models.find(
		(model) => model.model === activeModel && model.provider === activeProvider
	);
	const hasUltra = !!activeItem?.supports_ultra_fast_mode;
	const [selectedView, setView] = useState<View>('manual');
	const view: View = automatic ? 'manual' : selectedView;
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
				: '[role="switch"]:not([data-disabled]), [role="menuitem"]:not([data-disabled])';
		content.current
			?.querySelector<HTMLElement>(selector)
			?.focus({ preventScroll: true });
	}, [open, view]);
	const setOpen = (next: boolean) => {
		setSelfOpen(next);
		if (!next) {
			setSpeedOpen(false);
			setView('manual');
		}
		onOpenChange?.(next);
	};

	const manualLabel = activeItem
		? modelLabel(activeItem)
		: activeModel || '未选择';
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
	const SpeedIcon = fastActive ? ZapFilled : Zap;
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
						<SpeedIcon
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
				<SpeedIcon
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
	const showTier = thinkingAvailable && density !== 'tight';
	const clusterKey = automatic
		? 'orch'
		: configured
			? 'manual'
			: 'unconfigured';
	const slotRef = useRef<HTMLSpanElement>(null);
	const enteringRef = useRef<HTMLSpanElement>(null);
	const widthAnimRef = useRef<Animation | null>(null);
	const lastClusterRef = useRef<{
		automatic: boolean;
		node: React.ReactNode;
		width: number;
	} | null>(null);
	const [switching, setSwitching] = useState(false);
	const [exiting, setExiting] = useState<{
		id: number;
		node: React.ReactNode;
	} | null>(null);
	const exitIdRef = useRef(0);
	const activeCluster = (
		<span
			className={cn(
				'inline-flex min-w-0 items-center gap-1.5 whitespace-nowrap',
				(automatic || switching) && 'shrink-0'
			)}
		>
			{automatic && (
				<GitFork aria-hidden="true" className="size-3.5 shrink-0" />
			)}
			<span
				className={cn(
					'min-w-0',
					switching ? 'shrink-0 whitespace-nowrap' : 'truncate',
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
			{!automatic && showTier && (
				<span
					className="shrink-0 border-l
						border-[color-mix(in_srgb,var(--husk-n200)_70%,transparent)] pl-1.5
						text-[11px] whitespace-nowrap transition-colors duration-200
						motion-reduce:transition-none"
					style={{ color: thinkingTone(activeThinkingLevel) }}
				>
					{activeTierToken}
				</span>
			)}
			<FastIndicator
				toolbar
				animate={animateFastMode && !automatic}
				tier={!automatic && fastActive ? activeFastMode : 'off'}
			/>
		</span>
	);

	// Animate the trigger as one unified width + crossfade instead of resizing
	// individual flex children; keep `switching` active through `anim.onfinish`
	// so `truncate` and `shrink` never flip mid-flight and snap `Astra` to `...`.
	useLayoutEffect(() => {
		const slot = slotRef.current;
		const entering = enteringRef.current;
		if (loading || !slot || !entering) {
			widthAnimRef.current?.cancel();
			widthAnimRef.current = null;
			lastClusterRef.current = null;
			setSwitching(false);
			setExiting(null);
			return;
		}
		const prev = lastClusterRef.current;
		const reduce = window.matchMedia(
			'(prefers-reduced-motion: reduce)'
		).matches;
		const liveWidth = widthAnimRef.current
			? slot.getBoundingClientRect().width
			: (prev?.width ?? null);

		if (prev && prev.automatic !== automatic && animateOrch && !reduce) {
			widthAnimRef.current?.cancel();
			// Measure exact subpixel width of the unclipped entering cluster rather
			// than integer `slot.scrollWidth` (which rounds down and triggers `...`).
			const targetWidth = entering.getBoundingClientRect().width;
			const startWidth = liveWidth ?? targetWidth;
			const id = ++exitIdRef.current;
			setSwitching(true);
			setExiting({ id, node: prev.node });
			const exitTimer = window.setTimeout(() => {
				setExiting((cur) => (cur?.id === id ? null : cur));
			}, 170);
			let settleTimer: number | undefined;
			const finish = () => {
				window.clearTimeout(settleTimer);
				if (exitIdRef.current === id) {
					setSwitching(false);
				}
			};
			if (Math.abs(targetWidth - startWidth) > 0.5 && slot.animate) {
				const anim = slot.animate(
					[{ width: `${startWidth}px` }, { width: `${targetWidth}px` }],
					{ duration: 240, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' }
				);
				widthAnimRef.current = anim;
				anim.onfinish = () => {
					if (widthAnimRef.current === anim) widthAnimRef.current = null;
					finish();
				};
				anim.oncancel = () => {
					if (widthAnimRef.current === anim) widthAnimRef.current = null;
				};
				settleTimer = window.setTimeout(finish, 280);
			} else {
				settleTimer = window.setTimeout(finish, 220);
			}
			lastClusterRef.current = {
				automatic,
				node: activeCluster,
				width: targetWidth,
			};
			return () => {
				window.clearTimeout(exitTimer);
				window.clearTimeout(settleTimer);
			};
		}

		widthAnimRef.current?.cancel();
		widthAnimRef.current = null;
		setSwitching(false);
		setExiting(null);
		lastClusterRef.current = {
			automatic,
			node: activeCluster,
			width: entering.getBoundingClientRect().width,
		};
	}, [
		automatic,
		animateOrch,
		loading,
		clusterKey,
		manualLabel,
		activeThinkingLevel,
		activeFastMode,
		showTier,
		density,
	]);

	useEffect(() => {
		return () => {
			widthAnimRef.current?.cancel();
			widthAnimRef.current = null;
		};
	}, []);

	return (
		<DropdownMenu open={open} onOpenChange={setOpen}>
			<DropdownMenuTrigger asChild>
				<button
					type="button"
					ref={trigger}
					aria-busy={loading || undefined}
					aria-label={
						loading
							? '当前模型: 正在加载'
							: configured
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
					{loading ? (
						<>
							<Skeleton
								aria-hidden="true"
								className="h-3.5 w-16 animate-pulse rounded-sm"
							/>
							<ChevronsUpDown className="h-3.5 w-3.5 shrink-0 text-neutral-500" />
						</>
					) : (
						<>
							<span
								ref={slotRef}
								className={cn(
									'relative inline-flex max-w-full min-w-0 items-center',
									switching ? 'shrink-0 justify-end overflow-hidden' : 'shrink'
								)}
							>
								{exiting && (
									<span
										key={`exit-${exiting.id}`}
										aria-hidden="true"
										className={cn(
											`pointer-events-none absolute right-0 inline-flex shrink-0
												items-center whitespace-nowrap`,
											orchStyles.triggerExit
										)}
									>
										{exiting.node}
									</span>
								)}
								<span
									ref={enteringRef}
									key={clusterKey}
									className={cn(
										'inline-flex min-w-0 items-center',
										switching && 'shrink-0 whitespace-nowrap',
										animateOrch && orchStyles.triggerEnter
									)}
								>
									{activeCluster}
								</span>
							</span>
							<ChevronsUpDown className="h-3.5 w-3.5 shrink-0 text-neutral-500" />
						</>
					)}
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
					!configured || view === 'models'
						? 'w-80'
						: view === 'thinking'
							? 'w-72'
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
							{view === 'manual' && (
								<>
									{hasOrch && orch ? (
										<DropdownMenuGroup>
											<DropdownMenuItem
												role="switch"
												aria-checked={automatic}
												aria-busy={orch.pending || undefined}
												aria-disabled={orch.pending || undefined}
												className="cursor-pointer gap-2 text-xs"
												onSelect={(e) => {
													e.preventDefault();
													if (!orch.pending)
														void orch.select(automatic ? 'off' : 'on');
												}}
											>
												<GitFork
													aria-hidden="true"
													className={cn(
														'size-3.5 shrink-0',
														INK_OVERLAY_SECONDARY
													)}
												/>
												<span className="flex-1 font-medium">编排器</span>
												<Switch
													role="presentation"
													aria-hidden="true"
													tabIndex={-1}
													checked={automatic}
													className="pointer-events-none"
												/>
											</DropdownMenuItem>
										</DropdownMenuGroup>
									) : (
										<>
											<DropdownMenuLabel className={OVERLAY_HEADING}>
												模型与思考
											</DropdownMenuLabel>
											<DropdownMenuSeparator />
										</>
									)}
									{hasOrch && orch ? (
										<OrchSwitchPanel active={automatic}>
											<DropdownMenuGroup>
												<SummaryRow
													icon={<Bot className="size-3.5" />}
													label="模型"
													value={
														activeItem
															? modelLabel(activeItem)
															: activeModel || '未选择'
													}
													disabled={automatic}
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
													disabled={
														automatic || (!thinkingAvailable && !fastAvailable)
													}
													onOpen={() => setView('thinking')}
												/>
											</DropdownMenuGroup>
										</OrchSwitchPanel>
									) : (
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
									)}
								</>
							)}

							{view === 'models' && (
								<ModelPanel
									models={models}
									activeModel={activeModel}
									activeProvider={activeProvider}
									onBack={() => setView('manual')}
									onSelect={(item) => {
										void onSelectModel(item.provider, item.model);
										setView('manual');
									}}
								/>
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
