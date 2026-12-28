import { ASCII_FRAME_MS } from '@/lib/ascii-timing';
import { useEffect, useState } from 'react';
import styles from './mode-art.module.css';

import type { AGENT_MODES, PERMISSION_MODES } from './mode-picker';

type Mode = (typeof AGENT_MODES | typeof PERMISSION_MODES)[number]['value'];
// A quiet structure stays in place while a brighter detail moves through it.
const period = 432;
function signal(mode: Mode, tick: number) {
	// Match the orchestrator wave (~0.7 columns per frame) even on short paths.
	const column = Math.round((tick * 2) / 3);
	const step = column % 16;
	const drift = (radius: number) =>
		radius - Math.abs(((column + radius) % (4 * radius)) - 2 * radius);
	const trace = (line: string, x: number, mark: string) =>
		line.slice(0, x) + mark + line.slice(x + mark.length);
	switch (mode) {
		case 'build': {
			const start = column % 12;
			const strands = ['  .:~~:.    ', ':+.    .:+. ', "   '--'     "];
			return strands.map((row, y) => {
				const line = row.repeat(3).slice(start, start + 18);
				const x = (tick + 4) % 18;
				return line[x] !== ' ' && y !== 2 ? trace(line, x, '*') : line;
			});
		}
		case 'plan': {
			const rows = [
				'      .--o---.    ',
				'..o---+      +--o.',
				"      '--o---'    ",
			];
			const row = step <= 6 || step >= 13 ? 1 : column % 32 < 16 ? 0 : 2;
			rows[row] = trace(rows[row], step, '*');
			return rows;
		}
		case 'goal': {
			const path = '  .      |     .  ';
			const flag = path.indexOf('|');
			// Hold at the flag, then leave the path clear before restarting.
			const position = 1 + (column % 12);
			return [
				'    .    |' + (tick % 12 < 6 ? '~>' : '~~>') + '  .',
				position <= flag + 1
					? trace(path, Math.min(position, flag), '+')
					: path,
				'.._/\\___/ \\__/\\_..',
			];
		}
		case 'default':
			return [
				'     .:----:.     ',
				trace('...:--[ + ]--:....', 8 + drift(4), '*'),
				"     ':----:'     ",
			];
		case 'readOnly':
			return [
				'    .:------:.    ',
				trace('..:<          >:..', 7 + drift(2), '(o)'),
				"    ':------:'    ",
			];
		case 'office':
			return [
				'   .---------:    ',
				'   :------   :    ',
				"   '---------'    ",
			].map((row, i) =>
				i === Math.floor(column / 8) % 3 ? trace(row, 4 + (column % 8), '+') : row
			);
		case 'acceptEdits':
			return [
				'   ..------.      ',
				'  .----------..   ',
				'   ..----..       ',
			].map((line, y) => {
				const pos = (column + 16 - y * 8) % 24;
				return pos < 14 ? trace(line, 2 + pos, '/_') : line;
			});
		case 'auto':
			return [
				'  .::---     .:   ',
				'..:---   .:---    ',
				'   .:--     .:    ',
			].map((line, y) =>
				trace(line, (step + (y === 1 ? 4 : 0)) % 16, y === 1 ? '>>' : '>')
			);
		case 'dontAsk':
			return [
				'       .--.       ',
				trace('..:----|  |----:..', 1 + (column % 6), '>'),
				"       '--'       ",
			];
		case 'bypassPermissions': {
			const gap = column % 6;
			return [
				"   .--'    '--.   ",
				trace(trace('...:..  ++  ..:...', 5 - gap, '<:'), 11 + gap, ':>'),
				"   '--.    .--'   ",
			];
		}
	}
}

function renderSignal(rows: string[]) {
	return rows
		.join('\n')
		.split(/([.:']+|[+*o<>]+)/)
		.map((run, i) => {
			if (!run || i % 2 === 0) return run;
			return (
				<span
					key={i}
					className={/[+*o<>]/.test(run) ? styles.highlight : styles.faint}
				>
					{run}
				</span>
			);
		});
}

export function ModeSignal({ mode, tone }: { mode: Mode; tone: string }) {
	const [tick, setTick] = useState(0);
	useEffect(() => {
		const motion = window.matchMedia('(prefers-reduced-motion: reduce)');
		let id: number | undefined;
		function sync() {
			window.clearInterval(id);
			if (motion.matches) setTick(0);
			else if (!document.hidden)
				id = window.setInterval(
					() => setTick((t) => (t + 1) % period),
					ASCII_FRAME_MS
				);
		}
		sync();
		motion.addEventListener('change', sync);
		document.addEventListener('visibilitychange', sync);
		return () => {
			window.clearInterval(id);
			motion.removeEventListener('change', sync);
			document.removeEventListener('visibilitychange', sync);
		};
	}, []);
	return (
		<span
			aria-hidden
			className={styles.signal + ' ' + tone}
			data-mode-signal={mode}
		>
			{renderSignal(signal(mode, tick))}
		</span>
	);
}
