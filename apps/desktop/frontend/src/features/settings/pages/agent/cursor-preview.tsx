import { useCallback, useEffect, useRef, useState } from 'react';
import { cn } from '@/lib/utils';
import styles from './cursor-settings.module.css';

type TargetId = 'input' | 'toggle' | 'card' | 'slot' | 'contextCard' | 'menuItem';
type Point = { x: number; y: number };

type DemoState = {
	hovered: 'input' | 'toggle' | 'card' | 'contextCard' | null;
	inputFocused: boolean;
	inputFilled: boolean;
	toggled: boolean;
	dragging: boolean;
	overSlot: boolean;
	dropped: boolean;
	menuOpen: boolean;
	menuItemHovered: boolean;
	contextMarked: boolean;
};

const RESTING_STATE: DemoState = {
	hovered: null,
	inputFocused: false,
	inputFilled: false,
	toggled: false,
	dragging: false,
	overSlot: false,
	dropped: false,
	menuOpen: false,
	menuItemHovered: false,
	contextMarked: false,
};

const STATIC_STATE: DemoState = {
	hovered: null,
	inputFocused: false,
	inputFilled: true,
	toggled: true,
	dragging: false,
	overSlot: false,
	dropped: true,
	menuOpen: true,
	menuItemHovered: true,
	contextMarked: false,
};

function readReducedMotion(): boolean {
	if (typeof window === 'undefined' || !window.matchMedia) return false;
	return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

function CardContent({ active = false }: { active?: boolean }) {
	return (
		<div className="flex items-start gap-2">
			<span
				className={cn(
					'mt-0.5 size-4 shrink-0 rounded-sm transition-colors',
					active ? 'bg-[#8b7cf7]/28' : styles.barSoft
				)}
			/>
			<div className="flex min-w-0 flex-1 flex-col gap-1.5 pt-0.5">
				<span
					className={cn(
						'h-1.5 rounded-full transition-colors',
						active ? 'w-3/4 bg-[#8b7cf7]/65' : cn(styles.barMid, 'w-2/3')
					)}
				/>
				<span className={cn(styles.barSoft, 'h-1.5 w-full rounded-full')} />
			</div>
		</div>
	);
}

export function CursorPreview({
	showCursor = false,
	smooth = false,
	clickFeedback = false,
	loading = false,
	disabled = false,
}: {
	showCursor?: boolean;
	smooth?: boolean;
	clickFeedback?: boolean;
	loading?: boolean;
	disabled?: boolean;
}) {
	const [reduced, setReduced] = useState(readReducedMotion);
	const [demo, setDemo] = useState<DemoState>(() =>
		readReducedMotion() ? STATIC_STATE : RESTING_STATE
	);

	const stageRef = useRef<HTMLDivElement>(null);
	const inputRef = useRef<HTMLDivElement>(null);
	const toggleRef = useRef<HTMLDivElement>(null);
	const sourceSlotRef = useRef<HTMLDivElement>(null);
	const targetSlotRef = useRef<HTMLDivElement>(null);
	const contextCardRef = useRef<HTMLDivElement>(null);
	const menuItemRef = useRef<HTMLDivElement>(null);
	const floatingCardRef = useRef<HTMLDivElement>(null);
	const cursorRef = useRef<HTMLDivElement>(null);
	const arrowRef = useRef<HTMLDivElement>(null);

	const posRef = useRef<Point | null>(null);
	const currentTargetRef = useRef<TargetId>('input');
	const timersRef = useRef<number[]>([]);
	const rafRef = useRef(0);
	const runTokenRef = useRef(0);

	const flagsRef = useRef({ showCursor, smooth, clickFeedback, reduced });
	flagsRef.current = { showCursor, smooth, clickFeedback, reduced };

	const activeDemo = !loading && !disabled;

	const clearTimers = useCallback(() => {
		runTokenRef.current += 1;
		for (const id of timersRef.current) window.clearTimeout(id);
		timersRef.current = [];
		if (rafRef.current) {
			cancelAnimationFrame(rafRef.current);
			rafRef.current = 0;
		}
	}, []);

	const schedule = useCallback((ms: number, fn: () => void) => {
		const token = runTokenRef.current;
		const id = window.setTimeout(() => {
			if (runTokenRef.current === token) fn();
		}, ms);
		timersRef.current.push(id);
	}, []);

	// Drive pointer classes directly just like crates/browser/src/scripts/cursor.js.
	const clearPointerClasses = useCallback(() => {
		cursorRef.current?.classList.remove(
			styles.pressed,
			styles.dragging,
			styles.released,
			styles.hovering
		);
	}, []);

	const pointerHover = useCallback(() => {
		const node = cursorRef.current;
		if (!node || !flagsRef.current.clickFeedback) return;
		node.classList.remove(styles.pressed, styles.dragging, styles.released);
		node.classList.add(styles.hovering);
	}, []);

	const pointerClick = useCallback(() => {
		const node = cursorRef.current;
		if (!node) return;
		node.classList.remove(
			styles.pressed,
			styles.dragging,
			styles.released,
			styles.hovering
		);
		if (flagsRef.current.reduced || !flagsRef.current.clickFeedback) return;
		void node.offsetWidth;
		node.classList.add(styles.pressed);
	}, []);

	const pointerPress = useCallback((on: boolean) => {
		const node = cursorRef.current;
		if (!node) return;
		node.classList.remove(styles.hovering);
		if (on) {
			if (!flagsRef.current.clickFeedback) return;
			node.classList.remove(styles.released);
			node.classList.add(styles.pressed, styles.dragging);
		} else {
			const wasDragging = node.classList.contains(styles.dragging);
			node.classList.remove(styles.pressed, styles.dragging, styles.released);
			if (
				wasDragging &&
				!flagsRef.current.reduced &&
				flagsRef.current.clickFeedback
			) {
				void node.offsetWidth;
				node.classList.add(styles.released);
			}
		}
	}, []);

	const measureTarget = useCallback((target: TargetId): Point | null => {
		const stage = stageRef.current;
		const el =
			target === 'input'
				? inputRef.current
				: target === 'toggle'
					? toggleRef.current
					: target === 'card'
						? sourceSlotRef.current
						: target === 'slot'
							? targetSlotRef.current
							: target === 'contextCard'
								? contextCardRef.current
								: menuItemRef.current;
		if (!stage || !el) return null;
		const s = stage.getBoundingClientRect();
		const r = el.getBoundingClientRect();
		if (s.width === 0 || s.height === 0 || r.width === 0 || r.height === 0)
			return null;
		const x =
			target === 'input'
				? r.left - s.left + Math.min(r.width * 0.36, 74)
				: target === 'contextCard'
					? r.left - s.left + r.width * 0.44
					: r.left - s.left + r.width / 2;
		const y = r.top - s.top + r.height / 2;
		return { x, y };
	}, []);

	const applyCursorTransform = useCallback((p: Point, tilt = 0) => {
		posRef.current = p;
		if (cursorRef.current) {
			cursorRef.current.style.opacity = '1';
			cursorRef.current.style.transform = `translate3d(${p.x.toFixed(1)}px,${p.y.toFixed(1)}px,0)`;
		}
		if (arrowRef.current) {
			arrowRef.current.style.transform = `rotate(${tilt.toFixed(2)}deg)`;
		}
	}, []);

	const applyCardOffset = useCallback(
		(dx: number, dy: number, lifted: boolean) => {
			if (!floatingCardRef.current) return;
			const extra = lifted ? ' scale(1.03) rotate(1.6deg)' : '';
			floatingCardRef.current.style.transform = `translate3d(${dx.toFixed(1)}px,${dy.toFixed(1)}px,0)${extra}`;
		},
		[]
	);

	const moveTo = useCallback(
		(target: TargetId) => {
			currentTargetRef.current = target;
			clearPointerClasses();
			const to = measureTarget(target);
			if (!to) return;
			const from = posRef.current ?? to;
			const dist = Math.hypot(to.x - from.x, to.y - from.y);
			const canAnimate =
				flagsRef.current.smooth &&
				dist > 2 &&
				!flagsRef.current.reduced &&
				!document.hidden;

			if (rafRef.current) {
				cancelAnimationFrame(rafRef.current);
				rafRef.current = 0;
			}

			if (!canAnimate) {
				applyCursorTransform(to, 0);
				return;
			}

			// Match crates/browser/src/scripts/cursor.js spring constants (k=170, c=24, max tilt=18deg).
			let x = from.x;
			let y = from.y;
			let vx = 0;
			let vy = 0;
			let last = performance.now();
			const started = last;

			const tick = (now: number) => {
				if (flagsRef.current.reduced || document.hidden || now - started >= 425) {
					applyCursorTransform(to, 0);
					rafRef.current = 0;
					return;
				}
				let delta = Math.max(0, now - last) / 1000;
				last = now;
				while (delta > 0) {
					const dt = Math.min(delta, 1 / 120);
					vx += (170 * (to.x - x) - 24 * vx) * dt;
					vy += (170 * (to.y - y) - 24 * vy) * dt;
					x += vx * dt;
					y += vy * dt;
					delta -= dt;
				}
				const t = Math.max(0, (now - started - 250) / 175);
				const finish = t * t * (3 - 2 * t);
				const px = x + (to.x - x) * finish;
				const py = y + (to.y - y) * finish;
				const tilt = Math.max(-18, Math.min(18, vx * 0.008)) * (1 - finish);
				applyCursorTransform({ x: px, y: py }, tilt);
				rafRef.current = requestAnimationFrame(tick);
			};

			rafRef.current = requestAnimationFrame(tick);
		},
		[applyCursorTransform, clearPointerClasses, measureTarget]
	);

	// Matches cursor.js dragMove: cursor and card stay locked together while held.
	const dragCardToSlot = useCallback(() => {
		const from = measureTarget('card');
		const to = measureTarget('slot');
		if (!from || !to) return;
		currentTargetRef.current = 'slot';

		if (rafRef.current) {
			cancelAnimationFrame(rafRef.current);
			rafRef.current = 0;
		}

		const dxTotal = to.x - from.x;
		const dyTotal = to.y - from.y;
		if (flagsRef.current.reduced || document.hidden) {
			applyCursorTransform(to, 0);
			applyCardOffset(dxTotal, dyTotal, false);
			return;
		}

		const duration = 680;
		const started = performance.now();
		let crossed = false;

		const tick = (now: number) => {
			if (flagsRef.current.reduced || document.hidden) {
				applyCursorTransform(to, 0);
				applyCardOffset(dxTotal, dyTotal, false);
				rafRef.current = 0;
				return;
			}
			const raw = Math.min(1, Math.max(0, (now - started) / duration));
			const eased =
				raw < 0.5 ? 4 * raw * raw * raw : 1 - Math.pow(-2 * raw + 2, 3) / 2;
			applyCursorTransform(
				{ x: from.x + dxTotal * eased, y: from.y + dyTotal * eased },
				0
			);
			applyCardOffset(dxTotal * eased, dyTotal * eased, raw < 0.96);

			if (!crossed && eased >= 0.45) {
				crossed = true;
				setDemo((prev) => ({ ...prev, overSlot: true }));
			}

			if (raw >= 1) {
				rafRef.current = 0;
				return;
			}
			rafRef.current = requestAnimationFrame(tick);
		};

		rafRef.current = requestAnimationFrame(tick);
	}, [applyCardOffset, applyCursorTransform, measureTarget]);

	const runCycle = useCallback(
		(entry: 'full' | 'to-toggle' | 'click-preview' = 'full') => {
			clearTimers();
			if (!activeDemo || flagsRef.current.reduced) return;

			if (entry === 'click-preview') {
				const target =
					currentTargetRef.current === 'slot' ||
					currentTargetRef.current === 'menuItem'
						? 'toggle'
						: currentTargetRef.current;
				const pt = measureTarget(target);
				if (pt) applyCursorTransform(pt, 0);
				clearPointerClasses();
				setDemo((prev) => ({
					...prev,
					hovered: target,
					...(target === 'input' ? { inputFocused: true } : {}),
				}));
				schedule(100, () => {
					pointerClick();
				});
				schedule(860, () => runCycle('full'));
				return;
			}

			const runRightClickPhase = (delay: number) => {
				schedule(delay, () => {
					moveTo('contextCard');
				});
				schedule(delay + 440, () => {
					pointerHover();
					setDemo((prev) => ({ ...prev, hovered: 'contextCard' }));
				});
				// Right-click opens the abstract context menu beside the card.
				schedule(delay + 680, () => {
					pointerClick();
					setDemo((prev) => ({ ...prev, hovered: null, menuOpen: true }));
				});
				schedule(delay + 1220, () => {
					moveTo('menuItem');
				});
				schedule(delay + 1620, () => {
					pointerHover();
					setDemo((prev) => ({ ...prev, menuItemHovered: true }));
				});
				// Left-click selects the menu item and dismisses the menu.
				schedule(delay + 1880, () => {
					pointerClick();
					setDemo((prev) => ({
						...prev,
						menuOpen: false,
						menuItemHovered: false,
						contextMarked: true,
					}));
				});
				schedule(delay + 2950, () => {
					clearPointerClasses();
					applyCardOffset(0, 0, false);
					setDemo(RESTING_STATE);
				});
				schedule(delay + 3350, () => runCycle('full'));
			};

			const runDragPhase = (delay: number) => {
				schedule(delay, () => {
					setDemo((prev) => ({
						...prev,
						hovered: null,
						inputFocused: false,
					}));
					moveTo('card');
				});
				schedule(delay + 440, () => {
					pointerHover();
					setDemo((prev) => ({ ...prev, hovered: 'card' }));
				});
				// Long press down: hold charged tip without expanding ripple yet.
				schedule(delay + 680, () => {
					pointerPress(true);
					applyCardOffset(0, -2, true);
					setDemo((prev) => ({
						...prev,
						hovered: null,
						dragging: true,
					}));
				});
				// Start dragging after a brief hold beat so press-and-hold reads clearly.
				schedule(delay + 960, () => {
					dragCardToSlot();
				});
				// Release into slot: fire the ripple right on drop.
				schedule(delay + 1680, () => {
					pointerPress(false);
					const from = measureTarget('card');
					const to = measureTarget('slot');
					if (from && to) applyCardOffset(to.x - from.x, to.y - from.y, false);
					setDemo((prev) => ({
						...prev,
						hovered: null,
						dragging: false,
						overSlot: false,
						dropped: true,
					}));
				});
				// Leave ~620ms so the full 460ms release ripple plays before moving on.
				runRightClickPhase(delay + 2300);
			};

			const runTogglePhase = (delay: number) => {
				schedule(delay, () => {
					setDemo((prev) => ({
						...prev,
						hovered: null,
						inputFocused: false,
					}));
					moveTo('toggle');
				});
				schedule(delay + 440, () => {
					pointerHover();
					setDemo((prev) => ({ ...prev, hovered: 'toggle' }));
				});
				schedule(delay + 680, () => {
					pointerClick();
					setDemo((prev) => ({ ...prev, hovered: null, toggled: true }));
				});
				runDragPhase(delay + 1320);
			};

			if (entry === 'to-toggle') {
				applyCardOffset(0, 0, false);
				const start = measureTarget('input');
				if (start) applyCursorTransform(start, 0);
				clearPointerClasses();
				setDemo({ ...RESTING_STATE, inputFilled: true });
				runTogglePhase(150);
				return;
			}

			applyCardOffset(0, 0, false);
			clearPointerClasses();
			setDemo(RESTING_STATE);
			moveTo('input');
			schedule(440, () => {
				pointerHover();
				setDemo((prev) => ({ ...prev, hovered: 'input' }));
			});
			schedule(680, () => {
				pointerClick();
				setDemo((prev) => ({ ...prev, hovered: null, inputFocused: true }));
			});
			schedule(820, () => {
				setDemo((prev) => ({ ...prev, inputFilled: true }));
			});
			runTogglePhase(1560);
		},
		[
			activeDemo,
			applyCardOffset,
			applyCursorTransform,
			clearPointerClasses,
			clearTimers,
			dragCardToSlot,
			measureTarget,
			moveTo,
			pointerClick,
			pointerHover,
			pointerPress,
			schedule,
		]
	);

	useEffect(() => {
		if (typeof window === 'undefined' || !window.matchMedia) return;
		const mq = window.matchMedia('(prefers-reduced-motion: reduce)');
		const onChange = (e: MediaQueryListEvent) => setReduced(e.matches);
		mq.addEventListener?.('change', onChange);
		return () => mq.removeEventListener?.('change', onChange);
	}, []);

	const syncStaticLayout = useCallback(() => {
		const target = currentTargetRef.current;
		const pt = measureTarget(target);
		if (pt) applyCursorTransform(pt, 0);
		const from = measureTarget('card');
		const to = measureTarget('slot');
		if (from && to) {
			if (reduced && activeDemo)
				applyCardOffset(to.x - from.x, to.y - from.y, false);
			else applyCardOffset(0, 0, false);
		}
	}, [
		activeDemo,
		applyCardOffset,
		applyCursorTransform,
		measureTarget,
		reduced,
	]);

	useEffect(() => {
		if (!activeDemo) {
			clearTimers();
			clearPointerClasses();
			applyCardOffset(0, 0, false);
			setDemo(RESTING_STATE);
			return;
		}
		if (reduced) {
			clearTimers();
			clearPointerClasses();
			currentTargetRef.current = 'menuItem';
			setDemo(STATIC_STATE);
			const id = requestAnimationFrame(syncStaticLayout);
			return () => cancelAnimationFrame(id);
		}
		const id = requestAnimationFrame(() => runCycle('full'));
		return () => {
			cancelAnimationFrame(id);
			clearTimers();
		};
	}, [
		activeDemo,
		applyCardOffset,
		clearPointerClasses,
		clearTimers,
		reduced,
		runCycle,
		syncStaticLayout,
	]);

	const prevOptsRef = useRef({ showCursor, smooth, clickFeedback });
	useEffect(() => {
		const prev = prevOptsRef.current;
		prevOptsRef.current = { showCursor, smooth, clickFeedback };
		if (!activeDemo) return;
		if (showCursor && !prev.showCursor) {
			const pt = posRef.current ?? measureTarget(currentTargetRef.current);
			if (pt) applyCursorTransform(pt, 0);
		}
		if (!clickFeedback) clearPointerClasses();
		if (reduced) {
			const id = requestAnimationFrame(syncStaticLayout);
			return () => cancelAnimationFrame(id);
		}
		if (prev.smooth !== smooth) {
			runCycle('to-toggle');
		} else if (prev.clickFeedback !== clickFeedback) {
			runCycle('click-preview');
		}
	}, [
		activeDemo,
		applyCursorTransform,
		clearPointerClasses,
		clickFeedback,
		measureTarget,
		reduced,
		runCycle,
		showCursor,
		smooth,
		syncStaticLayout,
	]);

	useEffect(() => {
		const stage = stageRef.current;
		if (!stage || typeof ResizeObserver === 'undefined') return;
		const observer = new ResizeObserver(() => {
			const pt = measureTarget(currentTargetRef.current);
			if (pt && !rafRef.current) applyCursorTransform(pt, 0);
			if (!rafRef.current && (reduced || demo.dropped)) {
				const from = measureTarget('card');
				const to = measureTarget('slot');
				if (from && to) applyCardOffset(to.x - from.x, to.y - from.y, false);
			}
		});
		observer.observe(stage);
		return () => observer.disconnect();
	}, [
		applyCardOffset,
		applyCursorTransform,
		demo.dropped,
		measureTarget,
		reduced,
	]);

	useEffect(() => {
		const onVis = () => {
			if (document.hidden && rafRef.current) {
				cancelAnimationFrame(rafRef.current);
				rafRef.current = 0;
				const pt = measureTarget(currentTargetRef.current);
				if (pt) applyCursorTransform(pt, 0);
			}
		};
		document.addEventListener('visibilitychange', onVis);
		return () => document.removeEventListener('visibilitychange', onVis);
	}, [applyCursorTransform, measureTarget]);

	return (
		<div
			ref={stageRef}
			aria-hidden="true"
			className={cn(
				styles.stage,
				'relative flex justify-center overflow-hidden px-4 pt-7 pb-12',
				disabled && 'opacity-60'
			)}
		>
			<div
				className={cn(
					styles.window,
					'relative w-full max-w-[388px] rounded-[12px]'
				)}
			>
				{/* Chrome with interactive input field and toggle switch */}
				<div
					className={cn(
						styles.chrome,
						'flex h-10 items-center gap-2.5 rounded-t-[12px] px-3'
					)}
				>
					<div className="flex shrink-0 items-center gap-1.5">
						<span className={cn(styles.barSoft, 'size-2 rounded-full')} />
						<span className={cn(styles.barSoft, 'size-2 rounded-full')} />
						<span className={cn(styles.barSoft, 'size-2 rounded-full')} />
					</div>
					<div
						ref={inputRef}
						className={cn(
							styles.input,
							'flex h-6 min-w-0 flex-1 items-center gap-1.5 rounded-md px-2',
							demo.hovered === 'input' &&
								!demo.inputFocused &&
								styles.inputHover,
							demo.inputFocused && styles.inputFocus
						)}
					>
						<span
							className={cn(
								'size-2.5 shrink-0 rounded-full border transition-colors',
								demo.inputFocused
									? 'border-[#8b7cf7]'
									: 'border-[color-mix(in_srgb,var(--husk-fg)_26%,transparent)]'
							)}
						/>
						<div className="relative flex h-3.5 min-w-0 flex-1 items-center">
							<span
								className={cn(styles.inputBar, 'h-1.5 w-16 rounded-full')}
								style={{
									opacity: demo.inputFilled ? 1 : 0,
									transform: `scaleX(${demo.inputFilled ? 1 : 0})`,
								}}
							/>
							{demo.inputFocused && (
								<span
									className={cn(
										styles.caret,
										'absolute left-0 h-3 w-[1.5px] rounded-full'
									)}
									style={{
										transform: `translateX(${demo.inputFilled ? 68 : 0}px)`,
										transition: reduced
											? 'none'
											: 'transform 340ms cubic-bezier(0.22, 1, 0.36, 1)',
									}}
								/>
							)}
						</div>
					</div>
					<div
						ref={toggleRef}
						className={cn(
							styles.toggleTrack,
							'relative h-[18px] w-[30px] shrink-0 rounded-full p-[2px]',
							demo.hovered === 'toggle' && styles.toggleTrackHover,
							demo.toggled && styles.toggleTrackOn
						)}
					>
						<span
							className={cn(
								styles.toggleKnob,
								'block size-3.5 rounded-full',
								demo.toggled && styles.toggleKnobOn
							)}
						/>
					</div>
				</div>

				{/* Two-column board: long-press drag & drop + right-click context menu */}
				<div className="grid grid-cols-2 gap-2.5 p-3">
					{/* Left column: source slot + movable card */}
					<div className={cn(styles.column, 'flex flex-col gap-2 rounded-lg p-2')}>
						<span className={cn(styles.barMid, 'h-1.5 w-10 rounded-full')} />
						<div className="relative">
							<div
								ref={sourceSlotRef}
								className={cn(styles.dropSlot, 'h-[50px] rounded-md')}
							/>
							<div
								ref={floatingCardRef}
								className={cn(
									styles.card,
									'absolute inset-0 z-10 rounded-md p-2.5 will-change-transform',
									demo.hovered === 'card' &&
										!demo.dragging &&
										!demo.dropped &&
										styles.cardHover,
									demo.dragging && styles.cardDragging,
									demo.dropped && styles.cardSettled
								)}
							>
								<CardContent active={demo.dragging || demo.dropped} />
							</div>
						</div>
						<div className={cn(styles.cardMuted, 'h-[50px] rounded-md p-2.5')}>
							<CardContent />
						</div>
					</div>

					{/* Right column: target drop slot + right-click card & menu */}
					<div className={cn(styles.column, 'flex flex-col gap-2 rounded-lg p-2')}>
						<span className={cn(styles.barMid, 'h-1.5 w-12 rounded-full')} />
						<div
							ref={targetSlotRef}
							className={cn(
								styles.dropSlot,
								'h-[50px] rounded-md',
								demo.overSlot && styles.dropSlotActive
							)}
						/>
						<div className="relative">
							<div
								ref={contextCardRef}
								className={cn(
									styles.cardMuted,
									'h-[50px] rounded-md p-2.5',
									(demo.hovered === 'contextCard' ||
										demo.menuOpen ||
										demo.contextMarked) &&
										styles.cardHover
								)}
							>
								<CardContent active={demo.contextMarked} />
							</div>
							{/* Abstract zero-text context menu triggered by right-click */}
							<div
								className={cn(
									styles.menu,
									`pointer-events-none absolute top-[62%] left-[44%] z-20 flex
									w-[92px] flex-col gap-0.5 rounded-lg p-1`,
									demo.menuOpen && styles.menuOpen
								)}
							>
								<div className="flex h-5 items-center rounded-sm px-2">
									<span className={cn(styles.barMid, 'h-1.5 w-10 rounded-full')} />
								</div>
								<div
									ref={menuItemRef}
									className={cn(
										styles.menuItem,
										'flex h-5 items-center rounded-sm px-2',
										demo.menuItemHovered && styles.menuItemActive
									)}
								>
									<span
										className={cn(
											'h-1.5 w-12 rounded-full transition-colors',
											demo.menuItemHovered
												? styles.menuBarActive
												: styles.barMid
										)}
									/>
								</div>
								<div className="flex h-5 items-center rounded-sm px-2">
									<span className={cn(styles.barSoft, 'h-1.5 w-8 rounded-full')} />
								</div>
							</div>
						</div>
					</div>
				</div>
			</div>

			{/* Real Husk virtual cursor: single #wave + single svg matching cursor.js */}
			{activeDemo && showCursor && (
				<div
					ref={cursorRef}
					className={styles.cursor}
					style={{ opacity: 0 }}
				>
					<div
						className={cn(
							styles.wave,
							reduced && clickFeedback && styles.staticWave
						)}
					/>
					<div ref={arrowRef} className={styles.arrow}>
						<svg
							viewBox="0 0 28 28"
							width="28"
							height="28"
							className={styles.svg}
						>
							<path
								d="M4 4L23 11.5L14.5 14.5L11.5 23Z"
								fill="#8b7cf7"
								stroke="white"
								strokeWidth="2.5"
								strokeLinejoin="round"
							/>
						</svg>
					</div>
				</div>
			)}
		</div>
	);
}
