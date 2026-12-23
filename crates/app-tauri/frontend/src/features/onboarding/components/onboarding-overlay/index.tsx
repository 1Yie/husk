// Initial onboarding overlay — opens on a full-screen Welcome layer over
// React Bits' GradientASCII WebGL2 backdrop, then transitions into Husk's
// native framed/glass `.settings-layout` configuration shell with a single
// pinned bottom navigation bar shared across all configuration steps.

import { useCallback, useEffect, useState } from 'react';
import { ArrowLeft, X } from '@keyline-icons/react';
import {
	AnimatePresence,
	MotionConfig,
	motion,
	useReducedMotion,
} from 'motion/react';
import { WindowControls } from '@/components/window-controls';
import { framedShell } from '@/lib/platform';
import { FOCUS_RING, SURFACE_FROSTED } from '@/lib/theme';
import { cn } from '@/lib/utils';
import type { OnboardingStep } from '@/lib/settings-bus';
import { OnboardingStepWelcome } from '../step-welcome';
import { OnboardingStepModel, type ModelFooterState } from '../step-model';
import { OnboardingStepAppearance } from '../step-appearance';
import {
	OnboardingStepReady,
	type OnboardingFinishAction,
} from '../step-ready';

import { useDocumentDarkMode } from '../../hooks/use-document-dark-mode';
import { EASE_OUT, STEP_VARIANTS, REDUCED_STEP_VARIANTS } from './motion';

import { CONFIG_STEPS } from './steps';
import GradientASCII from '../gradient-ascii';
import { OnboardingSidebar } from './sidebar';
import { OnboardingFooter } from './footer';

const ASCII_COLORS_LIGHT = ['#0b74de', '#dbeafe', '#93c5fd', '#38bdf8'];
const ASCII_COLORS_DARK = ['#1e3fd8', '#e0f2fe', '#60a5fa', '#38bdf8'];
const ASCII_FONT =
	'"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace';

const EMPTY_MODEL_FOOTER: ModelFooterState = {
	showAddForm: false,
	canSave: false,
	saving: false,
	submit: () => {},
};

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

				<OnboardingSidebar
					step={step}
					direction={direction}
					manual={manual}
					onSkip={onSkip}
					navigateStep={navigateStep}
				/>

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
							<OnboardingFooter
								step={step}
								modelFooter={modelFooter}
								finishing={finishing}
								hasWorkspace={hasWorkspace}
								hasOffice={hasOffice}
								onBack={handleBack}
								onFinish={handleFinish}
								navigateStep={navigateStep}
							/>
						)}
					</div>
				</div>
			</div>
		</MotionConfig>
	);
}
