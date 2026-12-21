// Initial onboarding overlay — opens on a full-screen Welcome layer over
// React Bits' GradientASCII WebGL2 backdrop, then transitions into Husk's
// native framed/glass `.settings-layout` configuration shell with a single
// pinned bottom navigation bar shared across all configuration steps.

import { useCallback, useEffect, useState } from 'react';
import {
	ArrowLeft,
	ArrowRight,
	Briefcase,
	Check,
	Cpu,
	FolderPlus,
	Palette,
	ShieldCheck,
	X,
} from '@keyline-icons/react';
import {
	AnimatePresence,
	MotionConfig,
	motion,
	useReducedMotion,
} from 'motion/react';
import { Button } from '@/components/ui/button';
import { SidebarScroll } from '@/components/sidebar-scroll';
import { WindowControls } from '@/components/window-controls';
import { framedShell, isMac } from '@/lib/platform';
import { FOCUS_RING, SURFACE_FROSTED } from '@/lib/theme';
import { cn } from '@/lib/utils';
import type { OnboardingStep } from '@/lib/settings-bus';
import GradientASCII from './gradient-ascii';
import { OnboardingStepWelcome } from './step-welcome';
import { OnboardingStepModel, type ModelFooterState } from './step-model';
import { OnboardingStepAppearance } from './step-appearance';
import { OnboardingStepReady, type OnboardingFinishAction } from './step-ready';

const CONFIG_STEPS: {
	step: Exclude<OnboardingStep, 0>;
	label: string;
	heading: string;
	Icon: typeof Cpu;
}[] = [
	{
		step: 1,
		label: '外观主题',
		heading: '外观主题',
		Icon: Palette,
	},
	{
		step: 2,
		label: '配置模型',
		heading: '配置模型',
		Icon: Cpu,
	},
	{
		step: 3,
		label: '安全与开始',
		heading: '安全与开始',
		Icon: ShieldCheck,
	},
];

const ASCII_COLORS_LIGHT = ['#0b74de', '#dbeafe', '#93c5fd', '#38bdf8'];
const ASCII_COLORS_DARK = ['#1e3fd8', '#e0f2fe', '#60a5fa', '#38bdf8'];
const ASCII_FONT =
	'"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace';

const SIDEBAR_WIDTH = 240;

const EASE_OUT = [0.23, 1, 0.32, 1] as const;
const STEP_SPRING = {
	type: 'spring' as const,
	stiffness: 460,
	damping: 36,
	mass: 0.85,
};

const STEP_VARIANTS = {
	enter: (dir: number) => ({
		opacity: 0,
		x: dir * 44,
		scale: 0.985,
		filter: 'blur(3px)',
		zIndex: 1,
		pointerEvents: 'auto' as const,
	}),
	center: {
		opacity: 1,
		x: 0,
		scale: 1,
		filter: 'blur(0px)',
		zIndex: 1,
		pointerEvents: 'auto' as const,
		transition: {
			duration: 0.28,
			ease: EASE_OUT,
		},
	},
	exit: (dir: number) => ({
		opacity: 0,
		x: -dir * 32,
		scale: 0.99,
		filter: 'blur(2px)',
		zIndex: 0,
		pointerEvents: 'none' as const,
		transition: {
			duration: 0.18,
			ease: EASE_OUT,
		},
	}),
};

const REDUCED_STEP_VARIANTS = {
	enter: { opacity: 0, zIndex: 1, pointerEvents: 'auto' as const },
	center: {
		opacity: 1,
		zIndex: 1,
		pointerEvents: 'auto' as const,
		transition: { duration: 0.14 },
	},
	exit: {
		opacity: 0,
		zIndex: 0,
		pointerEvents: 'none' as const,
		transition: { duration: 0.1 },
	},
};

const STEP_NUM_VARIANTS = {
	enter: (dir: number) => ({ opacity: 0, y: dir * 9 }),
	center: {
		opacity: 1,
		y: 0,
		transition: { duration: 0.18, ease: EASE_OUT },
	},
	exit: (dir: number) => ({
		opacity: 0,
		y: -dir * 9,
		transition: { duration: 0.14, ease: EASE_OUT },
	}),
};

const REDUCED_FADE_VARIANTS = {
	enter: { opacity: 0 },
	center: { opacity: 1, transition: { duration: 0.12 } },
	exit: { opacity: 0, transition: { duration: 0.08 } },
};

const EMPTY_MODEL_FOOTER: ModelFooterState = {
	showAddForm: false,
	canSave: false,
	saving: false,
	submit: () => {},
};

/** Track the active `.dark` class on `<html>` so GradientASCII flips `lightMode` live. */
function useDocumentDarkMode() {
	const [dark, setDark] = useState(
		() =>
			typeof document !== 'undefined' &&
			document.documentElement.classList.contains('dark')
	);
	useEffect(() => {
		const root = document.documentElement;
		const sync = () => setDark(root.classList.contains('dark'));
		sync();
		const observer = new MutationObserver(sync);
		observer.observe(root, { attributes: true, attributeFilter: ['class'] });
		return () => observer.disconnect();
	}, []);
	return dark;
}

export function OnboardingOverlay({
	initialStep = 0,
	manual = false,
	hasWorkspace = false,
	hasOffice = false,
	onSkip,
	onFinish,
	onModelConfigured,
}: {
	initialStep?: OnboardingStep;
	/** Opened explicitly from Settings/Welcome rather than auto-triggered on first run. */
	manual?: boolean;
	hasWorkspace?: boolean;
	hasOffice?: boolean;
	onSkip: () => void;
	onFinish: (action: OnboardingFinishAction) => void;
	onModelConfigured?: () => void;
}) {
	const [[step, direction], setNav] = useState<[OnboardingStep, 1 | -1]>([
		initialStep,
		1,
	]);
	const [modelFooter, setModelFooter] =
		useState<ModelFooterState>(EMPTY_MODEL_FOOTER);
	const [finishing, setFinishing] = useState(false);
	const isDark = useDocumentDarkMode();
	const reduced = useReducedMotion();
	const isWelcome = step === 0;
	const activeStepNum = isWelcome ? 1 : step;

	const navigateStep = useCallback((next: OnboardingStep) => {
		setNav(([prev, dir]) =>
			prev === next ? [prev, dir] : [next, next > prev ? 1 : -1]
		);
	}, []);

	const handleModelFooterChange = useCallback((next: ModelFooterState) => {
		setModelFooter(next);
	}, []);

	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			if (e.key === 'Escape' && !e.defaultPrevented) onSkip();
		};
		window.addEventListener('keydown', onKey);
		return () => window.removeEventListener('keydown', onKey);
	}, [onSkip]);

	const activeMeta =
		CONFIG_STEPS.find((s) => s.step === step) ?? CONFIG_STEPS[0];

	const handleBack = () => {
		if (step === 1) navigateStep(0);
		else if (step === 2) navigateStep(1);
		else if (step === 3) navigateStep(2);
	};

	const handleFinish = (action: OnboardingFinishAction) => {
		if (finishing) return;
		setFinishing(true);
		onFinish(action);
	};

	const footerBusy = (step === 2 && modelFooter.saving) || finishing;

	return (
		<MotionConfig reducedMotion="user">
			<div
				className={cn(
					`settings-layout relative flex h-full w-full overflow-hidden
					select-none`,
					framedShell ? 'main-workspace-frame bg-panel' : 'bg-white'
				)}
			>
				{/* Full-screen Welcome stage over GradientASCII — omits `initial={false}`
				    so the hero choreography plays in sync with GradientASCII's 2.4s intro. */}
				<AnimatePresence>
					{isWelcome && (
						<motion.div
							key="welcome-fullscreen"
							initial={{ opacity: 0 }}
							animate={{ opacity: 1, scale: 1, filter: 'blur(0px)' }}
							exit={
								reduced
									? { opacity: 0 }
									: { opacity: 0, scale: 1.03, filter: 'blur(4px)' }
							}
							transition={{ duration: 0.24, ease: EASE_OUT }}
							className="bg-workspace absolute inset-0 z-20 flex flex-col
								overflow-hidden"
						>
							<div
								aria-hidden="true"
								data-onboarding-bg="gradient-ascii"
								className="pointer-events-none absolute inset-0 z-0"
							>
								<GradientASCII
									lightMode={!isDark}
									colors={isDark ? ASCII_COLORS_DARK : ASCII_COLORS_LIGHT}
									fontFamily={ASCII_FONT}
									shape="horizon"
									speed={0.9}
									gradientOpacity={isDark ? 0.8 : 0.55}
									glyphOpacity={isDark ? 0.55 : 0.45}
									mouseInteraction
									clickEffect="wave"
									intro
								/>
							</div>

							<div
								data-tauri-drag-region="deep"
								className="absolute top-0 right-0 left-0 z-30 flex h-9
									items-center justify-end gap-2 px-3 select-none"
							>
								<button
									type="button"
									onClick={onSkip}
									className={cn(
										`flex h-7 cursor-pointer items-center gap-1.5 rounded-lg
										px-2.5 text-[12px] font-medium text-neutral-600
										transition-colors hover:text-neutral-900`,
										SURFACE_FROSTED,
										FOCUS_RING
									)}
								>
									{manual ? (
										<>
											<ArrowLeft className="h-3.5 w-3.5 shrink-0" />
											返回工作区
										</>
									) : (
										<>
											<X className="h-3.5 w-3.5 shrink-0" />
											稍后配置
										</>
									)}
								</button>
								<WindowControls />
							</div>

							<OnboardingStepWelcome onStart={() => navigateStep(1)} />
						</motion.div>
					)}
				</AnimatePresence>

				{/* Concrete configuration shell — matches SettingsPage's framed glass
				    layout and 240px left rail; no GradientASCII backdrop here. */}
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
							transition-transform duration-300
							ease-[cubic-bezier(0.23,1,0.32,1)] select-none
							motion-reduce:transition-none`,
							isWelcome ? '-translate-x-full' : 'translate-x-0',
							framedShell
								? 'bg-transparent'
								: 'border-hairline bg-panel border-r'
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
												className="inline-flex items-center gap-0.5
													tabular-nums"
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
																reduced
																	? REDUCED_FADE_VARIANTS
																	: STEP_NUM_VARIANTS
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

				<div
					aria-hidden={isWelcome}
					inert={isWelcome || undefined}
					className="relative flex min-h-0 min-w-0 flex-1 flex-col"
				>
					<div
						data-tauri-drag-region="deep"
						className="absolute top-0 right-0 left-0 z-30 flex h-9 items-center
							justify-end px-3 select-none"
					>
						<WindowControls />
					</div>

					<div
						className={cn(
							`relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden
							bg-white`,
							framedShell && 'border-hairline m-2 rounded-lg border'
						)}
					>
						<div className="relative min-h-0 flex-1 overflow-hidden">
							<AnimatePresence initial={false} custom={direction}>
								{!isWelcome && (
									<motion.div
										key={`step-${step}`}
										custom={direction}
										variants={reduced ? REDUCED_STEP_VARIANTS : STEP_VARIANTS}
										initial="enter"
										animate="center"
										exit="exit"
										data-settings-content
										className="no-scrollbar absolute inset-0 overflow-y-auto"
									>
										<div
											className="mx-auto w-full max-w-3xl px-6 py-8 pb-10
												sm:px-10"
										>
											<motion.h1
												initial={
													reduced ? false : { opacity: 0, x: direction * 14 }
												}
												animate={{ opacity: 1, x: 0 }}
												transition={{
													duration: 0.24,
													delay: reduced ? 0 : 0.03,
													ease: EASE_OUT,
												}}
												className="mb-6 text-xl font-semibold tracking-tight
													text-neutral-900"
											>
												{activeMeta.heading}
											</motion.h1>

											<motion.div
												initial={reduced ? false : { opacity: 0, y: 10 }}
												animate={{ opacity: 1, y: 0 }}
												transition={{
													duration: 0.26,
													delay: reduced ? 0 : 0.05,
													ease: EASE_OUT,
												}}
											>
												{step === 1 ? (
													<OnboardingStepAppearance />
												) : step === 2 ? (
													<OnboardingStepModel
														onNext={() => navigateStep(3)}
														onConfigured={onModelConfigured}
														onFooterChange={handleModelFooterChange}
													/>
												) : (
													<OnboardingStepReady />
												)}
											</motion.div>
										</div>
									</motion.div>
								)}
							</AnimatePresence>
						</div>

						{/* Unified pinned step footer shared across all configuration steps */}
						{!isWelcome && (
							<footer
								data-onboarding-footer
								className="border-hairline flex-none border-t bg-white px-6 py-3
									sm:px-10"
							>
								<div
									className="mx-auto flex w-full max-w-3xl flex-wrap
										items-center justify-between gap-2"
								>
									<Button
										type="button"
										variant="outline"
										size="sm"
										className="gap-1.5"
										disabled={footerBusy}
										onClick={handleBack}
									>
										<ArrowLeft className="size-3.5" />
										上一步
									</Button>

									<div className="flex flex-wrap items-center gap-2">
										{step === 1 ? (
											<Button
												type="button"
												size="sm"
												className="gap-1.5"
												onClick={() => navigateStep(2)}
											>
												下一步
												<ArrowRight className="size-3.5" />
											</Button>
										) : step === 2 ? (
											modelFooter.showAddForm ? (
												<>
													<Button
														type="button"
														variant="ghost"
														size="sm"
														className="text-neutral-500"
														disabled={modelFooter.saving}
														onClick={() => navigateStep(3)}
													>
														暂时跳过
													</Button>
													<Button
														type="button"
														size="sm"
														className="gap-1.5"
														disabled={
															!modelFooter.canSave || modelFooter.saving
														}
														onClick={modelFooter.submit}
													>
														{modelFooter.saving ? '保存中…' : '保存并继续'}
														<ArrowRight className="size-3.5" />
													</Button>
												</>
											) : (
												<Button
													type="button"
													size="sm"
													className="gap-1.5"
													onClick={() => navigateStep(3)}
												>
													下一步
													<ArrowRight className="size-3.5" />
												</Button>
											)
										) : hasWorkspace ? (
											<Button
												type="button"
												size="sm"
												className="gap-1.5"
												disabled={finishing}
												onClick={() => handleFinish('close')}
											>
												<Check className="size-3.5" />
												完成并返回工作区
											</Button>
										) : (
											<>
												<Button
													type="button"
													variant="ghost"
													size="sm"
													className="text-neutral-500"
													disabled={finishing}
													onClick={() => handleFinish('close')}
												>
													先进入主页
												</Button>
												{hasOffice && (
													<Button
														type="button"
														variant="outline"
														size="sm"
														className="gap-1.5"
														disabled={finishing}
														onClick={() => handleFinish('office')}
													>
														<Briefcase className="size-3.5" />
														进入工作模式
													</Button>
												)}
												<Button
													type="button"
													size="sm"
													className="gap-1.5"
													disabled={finishing}
													onClick={() => handleFinish('workspace')}
												>
													<FolderPlus className="size-3.5" />
													打开项目文件夹
												</Button>
											</>
										)}
									</div>
								</div>
							</footer>
						)}
					</div>
				</div>
			</div>
		</MotionConfig>
	);
}
