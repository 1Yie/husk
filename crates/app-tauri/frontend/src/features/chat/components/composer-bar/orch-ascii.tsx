import { ASCII_FRAME_MS } from '@/lib/ascii-timing';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import styles from './orch-ascii.module.css';

const COLS = 36;
const ROWS = 5;
const SETTLED_PHASE = 2.1;

const TONE_CLASSES = [styles.t0, styles.t1, styles.t2, styles.t3] as const;

type SpanRun = { tone: 0 | 1 | 2 | 3; text: string };

function hash(x: number, y: number): number {
	const v = Math.sin(x * 127.1 + y * 311.7) * 43758.5453;
	return v - Math.floor(v);
}

function glyphFor(
	energy: number,
	braid: number,
	slope: number,
	pulse: number,
	x: number,
	y: number,
	phase: number
): [string, 0 | 1 | 2 | 3] {
	// Rare shimmering focal sparks strictly at braided wave intersections.
	const sparkle = Math.sin(phase * 2.4 + x * 1.9 + y * 2.7);
	if (braid > 0.24 && sparkle > 0.15) {
		return [sparkle > 0.65 ? '*' : '+', 3];
	}
	if (energy > 0.72 && pulse > 0.72) {
		return [x % 2 === 0 ? '*' : '+', 3];
	}
	if (energy > 0.76) {
		if (Math.abs(slope) > 0.75) return [slope > 0 ? '/' : '\\', 2];
		return [pulse > 0.35 ? '+' : '=', 2];
	}
	if (energy > 0.48) {
		if (Math.abs(slope) > 0.65) return [slope > 0 ? '/' : '\\', 1];
		return [energy > 0.62 ? '-' : '~', 1];
	}
	if (energy > 0.22) {
		return [hash(x, y) > 0.5 ? ':' : '.', 1];
	}
	// Airy stippled background lattice so negative space stays unmistakably ASCII.
	if (hash(x, y) > 0.78 && (x + y + Math.floor(phase * 0.8)) % 3 === 0) {
		return ['.', 0];
	}
	return [' ', 0];
}

function buildRows(phase: number): SpanRun[][] {
	const pulseX = ((phase * 0.2) % 1.4) - 0.2;
	const rows: SpanRun[][] = [];

	for (let y = 0; y < ROWS; y++) {
		const ny = (y - (ROWS - 1) / 2) / ((ROWS - 1) / 2);
		const runs: SpanRun[] = [];

		for (let x = 0; x < COLS; x++) {
			const nx = x / (COLS - 1);

			// Two thin primary braided waves + one slow counter-harmonic ripple.
			const wA = Math.sin(nx * 6.8 - phase * 1.05) * 0.76;
			const dA = Math.cos(nx * 6.8 - phase * 1.05) * 1.0;

			const wB = Math.sin(nx * 6.8 - phase * 1.05 + Math.PI) * 0.72;
			const dB = Math.cos(nx * 6.8 - phase * 1.05 + Math.PI) * 1.0;

			const wC = Math.sin(nx * 10.6 + phase * 0.68 + 0.9) * 0.42;
			const dC = Math.cos(nx * 10.6 + phase * 0.68 + 0.9) * 0.85;

			const eA = Math.exp(-((ny - wA) ** 2) * 15);
			const eB = Math.exp(-((ny - wB) ** 2) * 16) * 0.9;
			const eC = Math.exp(-((ny - wC) ** 2) * 20) * 0.65;

			let energy = eA;
			let slope = dA;
			if (eB > energy) {
				energy = eB;
				slope = dB;
			}
			if (eC > energy) {
				energy = eC;
				slope = dC;
			}

			// Crossing energy highlights where two streams intersect (braiding).
			const braid = Math.max(
				Math.min(eA, eB),
				Math.min(eA, eC) * 0.9,
				Math.min(eB, eC) * 0.9
			);
			const pulse = Math.exp(-((nx - pulseX) ** 2) * 42);
			energy = Math.min(1, energy + pulse * energy * 0.28);

			const [ch, tone] = glyphFor(energy, braid, slope, pulse, x, y, phase);
			const prev = runs[runs.length - 1];
			if (prev && prev.tone === tone) {
				prev.text += ch;
			} else {
				runs.push({ tone, text: ch });
			}
		}
		rows.push(runs);
	}
	return rows;
}

/** Softly crossfades between the manual `模型` / `思考` rows and an abstract
 *  generative ASCII flow field, keeping the exact 56px height so toggling
 *  `编排器` causes zero layout jump. */
export function OrchSwitchPanel({
	active,
	children,
}: {
	active: boolean;
	children: React.ReactNode;
}) {
	const previousActive = useRef(active);
	const [animate, setAnimate] = useState(false);
	const [phase, setPhase] = useState(SETTLED_PHASE);

	// Skip the crossfade on initial paint; only fade when toggled after mount.
	useLayoutEffect(() => {
		if (previousActive.current === active) return;
		previousActive.current = active;
		const reduce = window.matchMedia(
			'(prefers-reduced-motion: reduce)'
		).matches;
		setAnimate(!reduce);
	}, [active]);

	useEffect(() => {
		const motion = window.matchMedia('(prefers-reduced-motion: reduce)');
		let timer: number | undefined;
		const tick = () => {
			setPhase((p) => p + 0.13);
		};
		const sync = () => {
			window.clearInterval(timer);
			if (!active || document.hidden || motion.matches) return;
			timer = window.setInterval(tick, ASCII_FRAME_MS);
		};
		motion.addEventListener('change', sync);
		document.addEventListener('visibilitychange', sync);
		sync();
		return () => {
			window.clearInterval(timer);
			motion.removeEventListener('change', sync);
			document.removeEventListener('visibilitychange', sync);
		};
	}, [active]);

	const rows = useMemo(() => buildRows(phase), [phase]);

	return (
		<div
			className={styles.root}
			data-active={active ? 'true' : 'false'}
			data-animate={animate ? 'true' : 'false'}
		>
			<div
				className={styles.manualLayer}
				aria-hidden={active || undefined}
				inert={active || undefined}
			>
				{children}
			</div>

			<div
				role={active ? 'status' : undefined}
				aria-label={active ? '编排器已启用，按角色自动调度模型' : undefined}
				aria-hidden={!active || undefined}
				className={styles.asciiLayer}
			>
				<pre aria-hidden="true" className={`${styles.matrix} font-mono`}>
					{rows.map((runs, y) => (
						<span key={y}>
							{runs.map((run, i) => (
								<span key={i} className={TONE_CLASSES[run.tone]}>
									{run.text}
								</span>
							))}
							{y < ROWS - 1 ? '\n' : null}
						</span>
					))}
				</pre>
			</div>
		</div>
	);
}
