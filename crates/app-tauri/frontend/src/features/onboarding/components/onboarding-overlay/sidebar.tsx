import { ArrowLeft, Check, X } from '@keyline-icons/react';
import { AnimatePresence, motion, useReducedMotion } from 'motion/react';
import { SidebarScroll } from '@/components/sidebar-scroll';
import { framedShell, isMac } from '@/lib/platform';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';
import type { OnboardingStep } from '@/lib/settings-bus';

import {
	EASE_OUT,
	STEP_SPRING,
	STEP_NUM_VARIANTS,
	REDUCED_FADE_VARIANTS,
} from './motion';

import { CONFIG_STEPS } from './steps';

const SIDEBAR_WIDTH = 240;

interface SidebarProps {
	step: OnboardingStep;
	direction: 1 | -1;
	manual: boolean;
	onSkip: () => void;
	navigateStep: (next: OnboardingStep) => void;
}

export function OnboardingSidebar({
	step,
	direction,
	manual,
	onSkip,
	navigateStep,
}: SidebarProps) {
	const isWelcome = step === 0;
	const activeStepNum = isWelcome ? 1 : step;
	const reduced = useReducedMotion();
	return (
		<div
			aria-hidden={isWelcome}
			inert={isWelcome || undefined}
			className="h-full flex-none overflow-hidden transition-[width]
				duration-300 ease-[cubic-bezier(0.23,1,0.32,1)]
				motion-reduce:transition-none"
			style={{ width: isWelcome ? 0 : SIDEBAR_WIDTH }}
		>
			<aside
				data-tauri-drag-region="deep"
				className={cn(
					`flex h-full w-[240px] flex-none flex-col justify-between
					transition-transform duration-300 ease-[cubic-bezier(0.23,1,0.32,1)]
					select-none motion-reduce:transition-none`,
					isWelcome ? '-translate-x-full' : 'translate-x-0',
					framedShell ? 'bg-transparent' : 'border-hairline bg-panel border-r'
				)}
			>
				<div className="flex min-h-0 flex-1 flex-col">
					<div
						data-tauri-drag-region="deep"
						className={cn(
							`flex h-9 flex-none cursor-default items-center gap-2 px-3
							select-none`,
							framedShell ? 'bg-transparent' : 'bg-panel'
						)}
					>
						{isMac && <div className="w-[68px] shrink-0" />}
						<span
							className="text-[12px] font-semibold tracking-tight
								text-neutral-700"
						>
							初始引导
						</span>
					</div>

					<div className="flex flex-none flex-col px-3 pt-3">
						<button
							type="button"
							onClick={onSkip}
							className={cn(
								`flex h-8 cursor-pointer items-center gap-2 rounded-lg px-2
								text-[13px] font-medium text-neutral-500 transition-colors
								hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
								hover:text-neutral-800`,
								FOCUS_RING
							)}
						>
							{manual ? (
								<>
									<ArrowLeft className="h-4 w-4 shrink-0" />
									返回工作区
								</>
							) : (
								<>
									<X className="h-4 w-4 shrink-0" />
									稍后配置
								</>
							)}
						</button>
					</div>

					<SidebarScroll
						data-onboarding-nav
						data-tauri-drag-region="false"
						className="min-h-0 flex-1 overflow-y-auto px-3 pt-3 pb-3"
					>
						<div
							data-tauri-drag-region="deep"
							className="flex min-h-full flex-col gap-1"
						>
							<div className="px-3 pb-2">
								<div
									className="mb-1.5 flex items-center justify-between
										text-[11px] font-medium tracking-wide text-neutral-500"
								>
									<span
										className="inline-flex items-center gap-0.5 tabular-nums"
									>
										步骤
										<span
											className="relative inline-flex h-4 w-3 items-center
												justify-center overflow-hidden"
										>
											<AnimatePresence
												mode="popLayout"
												initial={false}
												custom={direction}
											>
												<motion.span
													key={activeStepNum}
													custom={direction}
													variants={
														reduced ? REDUCED_FADE_VARIANTS : STEP_NUM_VARIANTS
													}
													initial="enter"
													animate="center"
													exit="exit"
												>
													{activeStepNum}
												</motion.span>
											</AnimatePresence>
										</span>
										/ {CONFIG_STEPS.length}
									</span>
								</div>
								<div
									className="h-[3px] w-full overflow-hidden rounded-full
										bg-[color-mix(in_srgb,var(--husk-black)_8%,transparent)]"
								>
									<motion.div
										className="h-full origin-left rounded-full
											bg-[var(--husk-accent)]"
										initial={false}
										animate={{
											scaleX: activeStepNum / CONFIG_STEPS.length,
										}}
										transition={reduced ? { duration: 0.12 } : STEP_SPRING}
									/>
								</div>
							</div>
							{CONFIG_STEPS.map(({ step: s, label, Icon }) => {
								const active = step === s;
								const completed = !isWelcome && s < step;
								return (
									<button
										key={s}
										type="button"
										aria-current={active ? 'step' : undefined}
										onClick={() => navigateStep(s)}
										className={cn(
											`relative flex h-9 w-full cursor-pointer items-center
											gap-2.5 rounded-lg px-3 text-[13px] transition-colors`,
											FOCUS_RING,
											active
												? 'text-neutral-900'
												: `font-normal text-neutral-600
													hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
													hover:text-neutral-900`
										)}
									>
										{active && (
											<motion.span
												layoutId={
													reduced ? undefined : 'onboarding-active-step'
												}
												transition={STEP_SPRING}
												aria-hidden="true"
												className="pointer-events-none absolute inset-0
													rounded-lg
													bg-[color-mix(in_srgb,var(--husk-black)_6%,transparent)]"
											/>
										)}
										<span
											className="relative z-10 flex h-4 w-4 shrink-0
												items-center justify-center"
										>
											<AnimatePresence mode="wait" initial={false}>
												{completed ? (
													<motion.span
														key="done"
														initial={
															reduced
																? { opacity: 0 }
																: {
																		opacity: 0,
																		scale: 0.5,
																		filter: 'blur(2px)',
																	}
														}
														animate={{
															opacity: 1,
															scale: 1,
															filter: 'blur(0px)',
														}}
														exit={
															reduced
																? { opacity: 0 }
																: {
																		opacity: 0,
																		scale: 0.5,
																		filter: 'blur(2px)',
																	}
														}
														transition={{ duration: 0.16, ease: EASE_OUT }}
														className="flex items-center justify-center"
													>
														<Check
															className="h-4 w-4 text-emerald-600
																dark:text-emerald-400"
														/>
													</motion.span>
												) : (
													<motion.span
														key="idle"
														initial={
															reduced
																? { opacity: 0 }
																: {
																		opacity: 0,
																		scale: 0.7,
																		filter: 'blur(2px)',
																	}
														}
														animate={{
															opacity: 1,
															scale: 1,
															filter: 'blur(0px)',
														}}
														exit={
															reduced
																? { opacity: 0 }
																: {
																		opacity: 0,
																		scale: 0.7,
																		filter: 'blur(2px)',
																	}
														}
														transition={{ duration: 0.16, ease: EASE_OUT }}
														className="flex items-center justify-center"
													>
														<Icon className="h-4 w-4" />
													</motion.span>
												)}
											</AnimatePresence>
										</span>
										<span className="relative z-10">{label}</span>
									</button>
								);
							})}
						</div>
					</SidebarScroll>
				</div>
			</aside>
		</div>
	);
}
