import { useEffect, useState } from 'react';
import { ArrowRight } from '@keyline-icons/react';
import { motion, useReducedMotion } from 'motion/react';
import { Button } from '@/components/ui/button';
import iconUrl from '@/assets/husk-icon.png';

const EASE_OUT = [0.22, 1, 0.36, 1] as const;
const BRAND = 'Husk';
// ASCII glyph pool used for the brief brand decode entrance on "Husk".
const DECODE_GLYPHS = '=+xX0S8#@';

/** Briefly decode visual letters out of ASCII glyphs in sync with GradientASCII's
 *  horizon sweep (~0.55s–1.15s). Skipped when reduced motion is preferred. */
function useAsciiDecode(text: string, delayMs: number, reduced: boolean) {
	const [display, setDisplay] = useState(() =>
		reduced ? text : ' '.repeat(text.length)
	);

	useEffect(() => {
		if (reduced) {
			setDisplay(text);
			return;
		}
		let raf = 0;
		let cancelled = false;
		const start = performance.now() + delayMs;
		const stepMs = 110;
		const settleMs = 150;

		const tick = (now: number) => {
			if (cancelled) return;
			const elapsed = now - start;
			if (elapsed < 0) {
				raf = requestAnimationFrame(tick);
				return;
			}
			let done = true;
			let next = '';
			for (let i = 0; i < text.length; i += 1) {
				const charElapsed = elapsed - i * stepMs;
				if (charElapsed >= settleMs) {
					next += text[i];
				} else if (charElapsed >= 0) {
					done = false;
					const idx =
						Math.floor(charElapsed / 38 + i * 3) % DECODE_GLYPHS.length;
					next += DECODE_GLYPHS[idx];
				} else {
					done = false;
					next += ' ';
				}
			}
			setDisplay(next);
			if (!done) raf = requestAnimationFrame(tick);
		};

		raf = requestAnimationFrame(tick);
		return () => {
			cancelled = true;
			cancelAnimationFrame(raf);
		};
	}, [text, delayMs, reduced]);

	return display;
}

export function OnboardingStepWelcome({ onStart }: { onStart: () => void }) {
	const reduced = Boolean(useReducedMotion());
	const decodedBrand = useAsciiDecode(BRAND, 520, reduced);

	return (
		<div
			className="relative z-10 flex h-full w-full items-center justify-center
				px-6 py-10"
		>
			<div className="flex flex-col items-center gap-6 text-center">
				{/* Icon rises as GradientASCII's horizon rim crests the center (~0.25s) */}
				<motion.div
					initial={
						reduced
							? { opacity: 0 }
							: { opacity: 0, y: 28, scale: 0.88, filter: 'blur(8px)' }
					}
					animate={
						reduced
							? { opacity: 1 }
							: { opacity: 1, y: 0, scale: 1, filter: 'blur(0px)' }
					}
					transition={{
						duration: reduced ? 0.16 : 0.72,
						delay: reduced ? 0 : 0.25,
						ease: EASE_OUT,
					}}
					className="relative flex items-center justify-center"
				>
					<motion.span
						aria-hidden="true"
						initial={{ opacity: 0, scale: 0.75 }}
						animate={{ opacity: 0.65, scale: 1 }}
						transition={{
							duration: reduced ? 0.16 : 0.75,
							delay: reduced ? 0 : 0.3,
							ease: EASE_OUT,
						}}
						className="pointer-events-none absolute -inset-6 rounded-full
							bg-[radial-gradient(circle,color-mix(in_srgb,var(--husk-accent)_32%,transparent)_0%,transparent_70%)]
							blur-lg"
					/>
					<img
						src={iconUrl}
						alt=""
						draggable={false}
						className="relative h-20 w-20 shrink-0 drop-shadow-sm"
					/>
				</motion.div>

				{/* Brand + Greeting emerge as ASCII glyphs cascade upward (~0.5s–1.1s) */}
				<div className="flex flex-col items-center gap-2">
					<motion.h1
						initial={
							reduced
								? { opacity: 0 }
								: { opacity: 0, y: 18, filter: 'blur(6px)' }
						}
						animate={
							reduced
								? { opacity: 1 }
								: { opacity: 1, y: 0, filter: 'blur(0px)' }
						}
						transition={{
							duration: reduced ? 0.16 : 0.62,
							delay: reduced ? 0 : 0.5,
							ease: EASE_OUT,
						}}
						className="text-4xl font-semibold tracking-tight text-neutral-900"
					>
						<span className="sr-only">{BRAND}</span>
						<span
							aria-hidden="true"
							className="inline-flex min-w-[4ch] justify-center"
						>
							{decodedBrand.split('').map((ch, idx) => (
								<motion.span
									key={idx}
									initial={reduced ? undefined : { opacity: 0, y: 8 }}
									animate={reduced ? undefined : { opacity: 1, y: 0 }}
									transition={{
										duration: 0.36,
										delay: 0.52 + idx * 0.06,
										ease: EASE_OUT,
									}}
									className="inline-block"
								>
									{ch === ' ' ? '\u00A0' : ch}
								</motion.span>
							))}
						</span>
					</motion.h1>

					<motion.p
						initial={
							reduced
								? { opacity: 0 }
								: {
										opacity: 0,
										y: 14,
										letterSpacing: '0.2em',
										filter: 'blur(6px)',
									}
						}
						animate={
							reduced
								? { opacity: 1 }
								: {
										opacity: 1,
										y: 0,
										letterSpacing: '0.04em',
										filter: 'blur(0px)',
									}
						}
						transition={{
							duration: reduced ? 0.16 : 0.65,
							delay: reduced ? 0 : 0.88,
							ease: EASE_OUT,
						}}
						className="text-base text-neutral-600"
					>
						欢迎使用
					</motion.p>
				</div>

				{/* Primary CTA lands once the hero & ASCII sky settle (~1.2s) */}
				<motion.div
					initial={
						reduced
							? { opacity: 0 }
							: { opacity: 0, y: 16, scale: 0.96, filter: 'blur(4px)' }
					}
					animate={
						reduced
							? { opacity: 1 }
							: { opacity: 1, y: 0, scale: 1, filter: 'blur(0px)' }
					}
					transition={{
						duration: reduced ? 0.16 : 0.55,
						delay: reduced ? 0 : 1.18,
						ease: EASE_OUT,
					}}
					whileHover={reduced ? undefined : { scale: 1.02 }}
					whileTap={reduced ? undefined : { scale: 0.98 }}
					className="pt-2"
				>
					<Button
						type="button"
						size="lg"
						className="rounded-full px-7 shadow-sm"
						onClick={onStart}
					>
						开始配置
						<ArrowRight className="h-4 w-4" />
					</Button>
				</motion.div>
			</div>
		</div>
	);
}
