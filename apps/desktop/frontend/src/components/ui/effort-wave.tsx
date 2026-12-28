import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import s from './reasoning-effort.module.css';

// The moving end follows the pointer. After release the trail settles
// behind the selected tick, facing into the scale at the lower limit.
export function EffortWave({
	position,
	dragging,
	interval,
	enabled,
	off,
}: {
	position: number;
	dragging: boolean;
	interval: number;
	enabled: boolean;
	off: boolean;
}) {
	const previous = useRef(position);
	const [direction, setDirection] = useState(0);
	const [phase, setPhase] = useState(0);
	useLayoutEffect(() => {
		const delta = position - previous.current;
		previous.current = position;
		if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
			setDirection(0);
			return;
		}
		if (delta) setDirection(Math.sign(delta));
		if (!delta && !direction) return;
		const settle = window.setTimeout(
			() => setDirection(0),
			dragging ? 130 : 280
		);
		return () => window.clearTimeout(settle);
	}, [position, dragging, direction]);
	useEffect(() => {
		if (!enabled || off) return;
		const media = window.matchMedia('(prefers-reduced-motion: reduce)');
		let timer: number | undefined;
		function sync() {
			window.clearInterval(timer);
			if (!document.hidden && !media.matches) {
				timer = window.setInterval(
					() => setPhase((p) => (p + 1) % 24),
					interval
				);
			}
		}
		sync();
		media.addEventListener('change', sync);
		document.addEventListener('visibilitychange', sync);
		return () => {
			window.clearInterval(timer);
			media.removeEventListener('change', sync);
			document.removeEventListener('visibilitychange', sync);
		};
	}, [enabled, off, interval]);
	const reverse = direction < 0 || (!direction && position === 0);
	// Scale the glyph pattern itself, including the bright core. A four-stop
	// model gets 5, 13, 24 and 37 columns before the motion extension.
	const columns = off
		? 0
		: 5 + Math.round(32 * position ** 1.3) + (direction ? 4 : 0);
	const width = columns ? Math.ceil(columns * 5.4) + 3 : 0;
	// The lower stop mirrors the trail. Reverse its local phase as well
	// so the glyphs still travel right to left in screen coordinates.
	return (
		<span
			className={s.marker}
			data-effort-thumb=""
			data-dragging={dragging}
			style={{ left: `${position * 100}%` }}
		>
			<span aria-hidden="true" data-effort-wave="" className="font-mono">
				{[false, true].map((right) => (
					<span
						key={String(right)}
						className={s.trail}
						data-moving={!!direction}
						data-reverse={right}
						style={{ width: reverse === right ? width : 0 }}
					>
						<span>{ribbon(columns, right ? -phase : phase)}</span>
					</span>
				))}
			</span>
			<span className={s.needle} />
		</span>
	);
}

function ribbon(columns: number, phase: number) {
	const rows = ['', '', ''];
	for (let i = 0; i < columns; i++) {
		const x = i / (columns - 1);
		const wave = Math.sin((i - columns) * 0.82 + (phase * Math.PI) / 6);
		const peak = 0.28 + x * 0.82 + wave * 0.16;
		rows[0] +=
			wave > 0.15 && x > 0.34
				? peak > 0.94
					? '+'
					: ':'
				: x > 0.62
					? '.'
					: ' ';
		rows[1] +=
			peak > 1
				? '*'
				: peak > 0.81
					? '+'
					: peak > 0.56
						? '='
						: peak > 0.27
							? '-'
							: '.';
		rows[2] +=
			wave < -0.15 && x > 0.34 ? (x > 0.86 ? '+' : ':') : x > 0.62 ? '.' : ' ';
	}
	return rows.join('\n');
}
