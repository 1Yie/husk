import { useEffect, useRef } from 'react';

const COLS = 33;
const ROWS = 15;
const RAMP = ' ·:-=+*#%@';
const SCRAMBLE = '.:-=+*#%@/';
const FONT =
	'500 8px "Geist Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace';
const CELL_W = 4.9;
const CELL_H = 7.6;
const WIDTH = Math.ceil(COLS * CELL_W);
const HEIGHT = Math.ceil(ROWS * CELL_H);
const INTRO_DURATION = 0.72;

interface LogoCell {
	col: number;
	row: number;
	/** Normalized radial distance from center (0..1) for intro sweep. */
	dist: number;
	/** Base density (0..1) from the Husk SDF silhouette. */
	base: number;
	/** Whether this cell belongs to the floating inner hex core. */
	isCore: boolean;
	/** Stable pseudo-random seed per cell. */
	seed: number;
	/** Normalized coordinates in [-1, 1] space. */
	nx: number;
	ny: number;
}

function sdHexagon(px: number, py: number, r: number): number {
	const kx = -0.866025404;
	const ky = 0.5;
	const kz = 0.577350269;
	let x = Math.abs(px);
	let y = Math.abs(py);
	const dot = Math.min(kx * x + ky * y, 0);
	x -= 2 * dot * kx;
	y -= 2 * dot * ky;
	x -= Math.max(-kz * r, Math.min(kz * r, x));
	y -= r;
	return Math.hypot(x, y) * (y > 0 ? 1 : -1);
}

function hashCell(c: number, r: number): number {
	const s = Math.sin(c * 127.1 + r * 311.7) * 43758.5453123;
	return s - Math.floor(s);
}

function clamp01(v: number): number {
	return v < 0 ? 0 : v > 1 ? 1 : v;
}

/** Precompute Husk's symmetrical split-hexagon shell + floating core SDF grid. */
function buildCells(): LogoCell[] {
	const cells: LogoCell[] = [];
	const aspect = (COLS / ROWS) * 0.54;
	for (let row = 0; row < ROWS; row++) {
		const y = ((row + 0.5) / ROWS - 0.5) * 1.92;
		for (let col = 0; col < COLS; col++) {
			const x = ((col + 0.5) / COLS - 0.5) * 1.92 * aspect;
			// Pointy-top rounded hexagons matching Husk's real app icon.
			const outer = sdHexagon(y, x, 0.72) - 0.05;
			const innerCut = sdHexagon(y, x, 0.42) - 0.04;
			const ring = Math.max(outer, -innerCut);
			const slit = Math.abs(x) - 0.105;
			const shell = Math.max(ring, -slit);
			const core = sdHexagon(y, x, 0.27) - 0.025;

			const vShell = clamp01(0.5 - shell * 15);
			const vCore = clamp01(0.5 - core * 15);
			const light = 0.8 + 0.2 * (-x * 0.65 - y * 0.75);
			let base = 0;
			let isCore = false;
			if (vShell > 0.06) {
				base = vShell * (x < 0 ? 0.94 : 0.78) * light;
			} else if (vCore > 0.06) {
				base = vCore * 0.62 * light;
				isCore = true;
			}
			if (base <= 0.02) continue;

			cells.push({
				col,
				row,
				dist: clamp01(Math.hypot(x, y) / 0.82),
				base: clamp01(base),
				isCore,
				seed: hashCell(col, row),
				nx: x,
				ny: y,
			});
		}
	}
	return cells;
}

const CELLS = buildCells();

function resolveInkRgb(): [number, number, number] {
	if (typeof window === 'undefined') return [39, 39, 42];
	const probe = document.createElement('span');
	probe.style.color = 'var(--husk-fg, #27272a)';
	probe.style.position = 'fixed';
	probe.style.visibility = 'hidden';
	probe.style.pointerEvents = 'none';
	document.body.appendChild(probe);
	const raw = getComputedStyle(probe).color;
	probe.remove();
	const m = /rgba?\((\d+),\s*(\d+),\s*(\d+)/.exec(raw);
	if (!m) return [39, 39, 42];
	return [Number(m[1]), Number(m[2]), Number(m[3])];
}

/** Animated Retina ASCII emblem derived from Husk's hexagonal shell + core SDF.
 *  Combines an inward entrance decode, a quiet diagonal sheen, gentle core
 *  breathing, and soft hover ripple — pausing automatically when hidden. */
export function EmptyAsciiLogo({ sessionKey }: { sessionKey?: string }) {
	const canvasRef = useRef<HTMLCanvasElement | null>(null);
	const startRef = useRef(0);

	useEffect(() => {
		startRef.current = performance.now();
	}, [sessionKey]);

	useEffect(() => {
		const canvas = canvasRef.current;
		if (!canvas) return;
		const ctx = canvas.getContext('2d');
		if (!ctx) return;

		const reduced =
			typeof window.matchMedia === 'function' &&
			window.matchMedia('(prefers-reduced-motion: reduce)').matches;
		const dpr = Math.min(window.devicePixelRatio || 1, 2);
		canvas.width = Math.round(WIDTH * dpr);
		canvas.height = Math.round(HEIGHT * dpr);

		let ink = resolveInkRgb();
		const isDark = () =>
			document.documentElement.classList.contains('dark') ||
			document.documentElement.dataset.theme === 'dark';

		const pointer = { x: 0, y: 0, active: false, energy: 0 };
		let raf = 0;
		let alive = true;
		let lastFrame = performance.now();
		startRef.current = lastFrame;

		const render = (now: number) => {
			if (!alive) return;
			const dt = Math.min(0.05, Math.max(0, (now - lastFrame) / 1000));
			lastFrame = now;
			const elapsed = now / 1000;
			const sinceStart = Math.max(0, (now - startRef.current) / 1000);
			const intro = reduced ? 1 : clamp01(sinceStart / INTRO_DURATION);

			// Smoothly decay hover energy so leaving the emblem settles gently.
			const targetEnergy = pointer.active ? 1 : 0;
			pointer.energy += (targetEnergy - pointer.energy) * Math.min(1, dt * 7);

			ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
			ctx.clearRect(0, 0, WIDTH, HEIGHT);
			ctx.font = FONT;
			ctx.textAlign = 'center';
			ctx.textBaseline = 'middle';

			const dark = isDark();
			const baseAlphaScale = dark ? 0.52 : 0.42;
			const sheenPos = ((elapsed * 0.42) % 2.6) - 1.3;
			const coreBreath = reduced
				? 0
				: Math.sin(elapsed * 1.65) * 0.12 + Math.sin(elapsed * 0.7) * 0.04;
			const tick = Math.floor(elapsed * 11);

			for (const cell of CELLS) {
				// Inward staggered entrance reveal.
				const revealWindow = cell.dist * 0.55 + cell.seed * 0.18;
				const reveal = reduced
					? 1
					: clamp01((intro - revealWindow * 0.65) / 0.35);
				if (reveal <= 0.01) continue;

				// Diagonal calm sheen gliding across the emblem.
				const diag = cell.nx * 0.78 + cell.ny * 0.62;
				const sheen = reduced ? 0 : Math.exp(-((diag - sheenPos) ** 2) / 0.09);

				// Subtle cursor ripple when hovering the logo.
				let hover = 0;
				if (pointer.energy > 0.01) {
					const dx = cell.nx - pointer.x;
					const dy = cell.ny - pointer.y;
					hover = pointer.energy * Math.exp(-(dx * dx + dy * dy) / 0.14) * 0.95;
				}

				const breath = cell.isCore ? coreBreath : 0;
				const micro =
					!reduced &&
					hashCell(cell.col + tick * 0.37, cell.row + tick * 0.19) > 0.95
						? (hashCell(cell.col, tick) - 0.5) * 0.24
						: 0;

				const density = clamp01(
					cell.base + sheen * 0.34 + breath + hover * 0.38 + micro
				);
				let ch = RAMP[Math.round(density * (RAMP.length - 1))];

				// Brief ASCII scramble during intro settle or under the cursor.
				const scrambleChance = Math.max((1 - reveal) * 0.95, hover * 0.65);
				if (!reduced && scrambleChance > 0.08) {
					const roll = hashCell(cell.col * 1.9 + tick, cell.row * 2.3 + tick);
					if (roll < scrambleChance) {
						ch =
							SCRAMBLE[
								Math.floor(
									hashCell(cell.col + tick * 3, cell.row + tick * 5) *
										SCRAMBLE.length
								)
							];
					}
				}
				if (ch === ' ') continue;

				const alpha = clamp01(
					reveal *
						(baseAlphaScale +
							cell.base * 0.3 +
							sheen * 0.28 +
							hover * 0.34 +
							(cell.isCore ? breath * 0.2 : 0))
				);
				ctx.fillStyle = `rgba(${ink[0]}, ${ink[1]}, ${ink[2]}, ${alpha.toFixed(3)})`;
				ctx.fillText(
					ch,
					(cell.col + 0.5) * CELL_W,
					(cell.row + 0.5) * CELL_H + 0.5
				);
			}

			if (!reduced && !document.hidden) {
				raf = requestAnimationFrame(render);
			}
		};

		const onMove = (e: PointerEvent) => {
			if (reduced) return;
			const rect = canvas.getBoundingClientRect();
			const aspect = (COLS / ROWS) * 0.54;
			pointer.x = ((e.clientX - rect.left) / rect.width - 0.5) * 1.92 * aspect;
			pointer.y = ((e.clientY - rect.top) / rect.height - 0.5) * 1.92;
			pointer.active = true;
		};
		const onLeave = () => {
			pointer.active = false;
		};
		const onVisibility = () => {
			if (!alive || reduced) return;
			if (document.hidden) {
				cancelAnimationFrame(raf);
			} else {
				lastFrame = performance.now();
				raf = requestAnimationFrame(render);
			}
		};

		// Keep ink synced with light/dark theme toggles.
		const themeObserver = new MutationObserver(() => {
			ink = resolveInkRgb();
			if (reduced) render(performance.now());
		});
		themeObserver.observe(document.documentElement, {
			attributes: true,
			attributeFilter: ['class', 'data-theme'],
		});

		canvas.addEventListener('pointermove', onMove);
		canvas.addEventListener('pointerleave', onLeave);
		document.addEventListener('visibilitychange', onVisibility);

		raf = requestAnimationFrame(render);

		return () => {
			alive = false;
			cancelAnimationFrame(raf);
			themeObserver.disconnect();
			canvas.removeEventListener('pointermove', onMove);
			canvas.removeEventListener('pointerleave', onLeave);
			document.removeEventListener('visibilitychange', onVisibility);
		};
	}, []);

	return (
		<canvas
			ref={canvasRef}
			aria-hidden="true"
			data-empty-ascii-logo=""
			style={{ width: WIDTH, height: HEIGHT }}
			className="block cursor-default select-none"
		/>
	);
}
