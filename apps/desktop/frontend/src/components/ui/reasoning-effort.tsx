import { ASCII_FRAME_MS } from '@/lib/ascii-timing';
import { useLayoutEffect, useRef, useState, type PointerEvent } from 'react';
import { EffortWave } from './effort-wave';
import s from './reasoning-effort.module.css';

const DEFAULT_STOPS = ['Low', 'Medium', 'High', 'Extra High'];
const INSET = 14;
const speeds = { blue: ASCII_FRAME_MS, purple: 85, ultra: 65 };

const tails = ['*+--:..', '*+==--::..', '*+===---::...', '*+====----:::...'];

function newMeteor(id: number) {
	const tail = tails[Math.floor(Math.random() * tails.length)];
	// Rotate the entire track so the tail follows the head at every width.
	const style = {
		top: 7 + Math.random() * 15,
		transform: `rotate(${Math.random() * 6 - 3}deg)`,
		'--flight': `${420 + Math.random() * 340}ms`,
		'--tail': `${tail.length}ch`,
	} as React.CSSProperties;
	return { id, tail, style };
}

// Launch times are independent of flight duration, so a faster meteor can
// overtake a previous one. Speed changes always play the original pair first.
function SpeedSweep({
	accent,
	enabled,
}: {
	accent: keyof typeof speeds;
	enabled: boolean;
}) {
	const previous = useRef(accent);
	const nextId = useRef(0);
	const [switching, setSwitching] = useState(false);
	const [meteors, setMeteors] = useState<ReturnType<typeof newMeteor>[]>([]);
	useLayoutEffect(() => {
		const changed = previous.current !== accent;
		previous.current = accent;
		const motion = window.matchMedia('(prefers-reduced-motion: reduce)');
		let timer: number | undefined;
		function schedule(companion = false) {
			const delay = companion
				? 300 + Math.random() * 250
				: 1300 + Math.random() * 1200;
			timer = window.setTimeout(() => {
				const meteor = newMeteor(nextId.current++);
				setMeteors((current) => [...current, meteor]);
				// Only a primary meteor can launch a close companion.
				schedule(!companion && Math.random() < 0.15);
			}, delay);
		}
		function sync() {
			window.clearTimeout(timer);
			if (!enabled || document.hidden || motion.matches) {
				setSwitching(false);
				setMeteors([]);
			} else if (!switching && accent !== 'blue') {
				schedule();
			}
		}
		if (changed && enabled && !document.hidden && !motion.matches) {
			setMeteors([]);
			setSwitching(true);
		} else {
			sync();
		}
		motion.addEventListener('change', sync);
		document.addEventListener('visibilitychange', sync);
		return () => {
			window.clearTimeout(timer);
			motion.removeEventListener('change', sync);
			document.removeEventListener('visibilitychange', sync);
		};
	}, [accent, enabled, switching]);

	if (switching)
		return (
			<span
				key={accent}
				className={`${s.sweep} font-mono`}
				data-speed-sweep="switch"
				aria-hidden="true"
				onAnimationEnd={(event) => {
					if (event.target === event.currentTarget) setSwitching(false);
				}}
			>
				<span className={s.meteor}>*+==---::..</span>
				<span className={s.meteor}>+--:..</span>
			</span>
		);
	return meteors.map(({ id, tail, style }) => (
		<span
			key={id}
			className={`${s.sweep} font-mono`}
			data-speed-sweep="ambient"
			aria-hidden="true"
			style={style}
			onAnimationEnd={(event) => {
				if (event.target === event.currentTarget)
					setMeteors((current) => current.filter((m) => m.id !== id));
			}}
		>
			<span className={s.meteor}>{tail}</span>
		</span>
	));
}

export interface ReasoningEffortProps {
	stops?: readonly string[];
	value?: number;
	label?: string;
	ariaLabel?: string;
	onChange?: (index: number) => void;
	levelTones?: readonly (string | undefined)[];
	accent?: keyof typeof speeds;
	effectsEnabled?: boolean;
	onDraggingChange?: (dragging: boolean) => void;
}

export function ReasoningEffort({
	stops = DEFAULT_STOPS,
	value = 1,
	label = '',
	ariaLabel = '思考等级',
	onChange,
	levelTones,
	accent = 'blue',
	effectsEnabled = true,
	onDraggingChange,
}: ReasoningEffortProps = {}) {
	const max = Math.max(0, stops.length - 1);
	const bounded = (n: number) => Math.min(max, Math.max(0, n));
	const [preview, setPreview] = useState(() => bounded(Math.round(value)));
	const [drag, setDrag] = useState<number | null>(null);
	const gesture = useRef<{ id: number; x: number; start: number } | null>(null);
	const notify = useRef(onDraggingChange);
	const index = bounded(preview);
	const level = stops[index];
	useLayoutEffect(() => {
		notify.current = onDraggingChange;
	}, [onDraggingChange]);
	useLayoutEffect(
		() => () => {
			if (gesture.current) notify.current?.(false);
		},
		[]
	);
	useLayoutEffect(() => {
		if (!gesture.current)
			setPreview(Math.min(max, Math.max(0, Math.round(value))));
	}, [value, max]);

	function read(event: PointerEvent<HTMLDivElement>) {
		const rect = event.currentTarget.getBoundingClientRect();
		const width = rect.width - 2 * INSET;
		return width > 0
			? bounded(((event.clientX - rect.left - INSET) * max) / width)
			: index;
	}
	function finish(event: PointerEvent<HTMLDivElement>, commit: boolean) {
		const g = gesture.current;
		if (!g || event.pointerId !== g.id) return;
		gesture.current = null;
		setDrag(null);
		onDraggingChange?.(false);
		if (!commit) {
			setPreview(g.start);
			return;
		}
		const next = Math.round(read(event));
		setPreview(next);
		if (next !== g.start) onChange?.(next);
	}

	if (!stops.length) return null;
	const position = max ? (drag ?? index) / max : 0.5;
	const subdivisions = max ? Math.max(4, Math.round(36 / max)) : 1;
	return (
		<div
			className={s.root}
			data-accent={accent}
			style={
				accent === 'blue' && levelTones?.[index]
					? ({ '--signal': levelTones[index] } as React.CSSProperties)
					: undefined
			}
		>
			<div
				className={s.slider}
				role="slider"
				tabIndex={0}
				aria-label={ariaLabel}
				aria-valuemin={0}
				aria-valuemax={max}
				aria-valuenow={index}
				aria-valuetext={`${label} ${level}`.trim()}
				aria-disabled={!max}
				onPointerDown={(event) => {
					if (!max || gesture.current || event.button !== 0) return;
					const next = Math.round(read(event));
					gesture.current = {
						id: event.pointerId,
						x: event.clientX,
						start: index,
					};
					event.currentTarget.focus({ preventScroll: true });
					if (event.currentTarget.setPointerCapture) {
						try {
							event.currentTarget.setPointerCapture(event.pointerId);
						} catch {
							/* Synthetic input has no native pointer. */
						}
					}
					onDraggingChange?.(true);
					setPreview(next);
				}}
				onPointerMove={(event) => {
					const g = gesture.current;
					if (
						!g ||
						event.pointerId !== g.id ||
						(drag === null && Math.abs(event.clientX - g.x) < 3)
					)
						return;
					const next = read(event);
					setDrag(next);
					setPreview(Math.round(next));
				}}
				onPointerUp={(event) => finish(event, true)}
				onPointerCancel={(event) => finish(event, false)}
				onLostPointerCapture={(event) => finish(event, false)}
				onKeyDown={(event) => {
					if (gesture.current || !max) return;
					const keys: Record<string, number> = {
						ArrowRight: index + 1,
						ArrowUp: index + 1,
						ArrowLeft: index - 1,
						ArrowDown: index - 1,
						Home: 0,
						End: max,
					};
					if (!Object.prototype.hasOwnProperty.call(keys, event.key)) return;
					event.preventDefault();
					event.stopPropagation();
					const next = bounded(keys[event.key]);
					if (next !== index) {
						setPreview(next);
						onChange?.(next);
					}
				}}
			>
				<span className={s.rail} style={{ inset: INSET }} aria-hidden="true">
					{Array.from({ length: max * subdivisions + 1 }, (_, i) => {
						const x = max ? i / (max * subdivisions) : 0.5;
						return (
							<span
								key={i}
								className={s.tick}
								data-stop={i % subdivisions === 0}
								data-passed={x <= position}
								style={{ left: `${x * 100}%` }}
							/>
						);
					})}
					<EffortWave
						position={position}
						dragging={drag !== null}
						interval={speeds[accent]}
						enabled={effectsEnabled}
						off={level.toLowerCase() === 'off'}
					/>
				</span>
				<SpeedSweep accent={accent} enabled={effectsEnabled} />
			</div>
			<div className={s.caption} aria-hidden="true">
				<span className={s.model}>{label}</span>
				<span
					key={level}
					className={s.level}
					style={levelTones?.[index] ? { color: levelTones[index] } : undefined}
				>
					{level}
				</span>
			</div>
		</div>
	);
}
