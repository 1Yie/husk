import { useLayoutEffect, useRef, useState, type PointerEvent } from 'react';
import { EffortWave } from './effort-wave';
import s from './reasoning-effort.module.css';

const DEFAULT_STOPS = ['Low', 'Medium', 'High', 'Extra High'];
const INSET = 14;
const speeds = { blue: 105, purple: 85, ultra: 65 };

// Only a change of speed launches the sweep. Opening an already fast
// model or moving the effort marker should not replay the transition.
function SpeedSweep({ accent }: { accent: keyof typeof speeds }) {
	const previous = useRef(accent);
	const [moving, setMoving] = useState(false);
	useLayoutEffect(() => {
		if (previous.current === accent) return;
		previous.current = accent;
		setMoving(!window.matchMedia('(prefers-reduced-motion: reduce)').matches);
	}, [accent]);
	if (!moving) return null;
	return (
		<span
			key={accent}
			className={`${s.sweep} font-mono`}
			data-speed-sweep=""
			aria-hidden="true"
			onAnimationEnd={(event) => {
				if (event.target === event.currentTarget) setMoving(false);
			}}
		>
			<span className={s.meteor}>*+==---::..</span>
			<span className={s.meteor}>+--:..</span>
		</span>
	);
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
				<SpeedSweep accent={accent} />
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
