import { useCallback, useEffect, useRef, useState } from 'react';
import { getVersion } from '@tauri-apps/api/app';
import {
	Bot,
	ChevronLeft,
	ChevronRight,
	Clock,
	CursorSparkles,
	Globe,
	Layers,
	Pause,
	Play,
	ShieldCheck,
	Sparkles,
	X,
	Zap,
} from '@keyline-icons/react';
import { AnimatePresence, motion, useReducedMotion } from 'motion/react';
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogTitle,
} from '@/components/ui/dialog';
import { useDockStore } from '@/features/chat/components/dock/state';
import { openUrl } from '@/lib/agent-ipc/sessions';
import { requestComposerPrefill } from '@/lib/selection-bus';
import { openSettings } from '@/lib/settings-bus';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';
import type {
	ReleaseFeatureIcon,
	ReleaseHighlight,
	ReleaseSlide,
} from './releases';
import { BrowserPreview } from './browser-preview';
import { CursorPreview } from './cursor-preview';
import { OrchPreview } from './orch-preview';
import { resolveWhatsNewRelease, writeLastSeenVersion } from './storage';

const EASE_OUT = [0.23, 1, 0.32, 1] as const;

const COPY_VARIANTS = {
	enter: (dir: number) => ({ opacity: 0, x: dir * 18 }),
	center: {
		opacity: 1,
		x: 0,
		transition: { duration: 0.24, ease: EASE_OUT },
	},
	exit: (dir: number) => ({
		opacity: 0,
		x: dir * -14,
		transition: { duration: 0.16, ease: EASE_OUT },
	}),
};

const MEDIA_VARIANTS = {
	enter: (dir: number) => ({ opacity: 0, x: dir * 28, scale: 0.985 }),
	center: {
		opacity: 1,
		x: 0,
		scale: 1,
		transition: { duration: 0.28, ease: EASE_OUT },
	},
	exit: (dir: number) => ({
		opacity: 0,
		x: dir * -22,
		scale: 0.99,
		transition: { duration: 0.2, ease: EASE_OUT },
	}),
};

const REDUCED_VARIANTS = {
	enter: { opacity: 0 },
	center: { opacity: 1, transition: { duration: 0.12 } },
	exit: { opacity: 0, transition: { duration: 0.1 } },
};

const FEATURE_ICON: Record<ReleaseFeatureIcon, typeof Sparkles> = {
	sparkles: Sparkles,
	computer: CursorSparkles,
	layers: Layers,
	bolt: Zap,
	shield: ShieldCheck,
	globe: Globe,
	bot: Bot,
	clock: Clock,
};

function ReleaseMediaPanel({
	version,
	slide,
}: {
	version: string;
	slide: ReleaseSlide;
}) {
	const videoRef = useRef<HTMLVideoElement>(null);
	const [playing, setPlaying] = useState(true);
	const media = slide.media;

	const toggleVideo = () => {
		const el = videoRef.current;
		if (!el) return;
		if (el.paused) {
			void el.play().catch(() => {});
			setPlaying(true);
		} else {
			el.pause();
			setPlaying(false);
		}
	};

	if (!media || media.kind === 'cursor') {
		return <CursorPreview version={version} />;
	}
	if (media.kind === 'browser') {
		return <BrowserPreview version={version} />;
	}
	if (media.kind === 'orch') {
		return <OrchPreview version={version} />;
	}
	if (media.kind === 'image') {
		return (
			<img
				src={media.src}
				alt={media.alt}
				className="h-full w-full object-cover select-none"
				draggable={false}
			/>
		);
	}
	if (media.kind !== 'video') {
		return <CursorPreview version={version} />;
	}
	return (
		<div className="relative h-full w-full bg-[#060608]">
			<video
				ref={videoRef}
				src={media.src}
				poster={media.poster}
				aria-label={media.alt}
				autoPlay
				loop
				muted
				playsInline
				className="h-full w-full object-cover"
			/>
			<button
				type="button"
				onClick={toggleVideo}
				aria-label={playing ? '暂停预览' : '播放预览'}
				className={cn(
					`absolute right-3.5 bottom-3.5 flex size-8 cursor-pointer items-center
					justify-center rounded-lg bg-white/85 text-neutral-900 shadow-sm
					backdrop-blur-sm transition-colors hover:bg-white`,
					FOCUS_RING
				)}
			>
				{playing ? (
					<Pause className="size-3.5" aria-hidden="true" />
				) : (
					<Play className="size-3.5 translate-x-px" aria-hidden="true" />
				)}
			</button>
		</div>
	);
}

export interface WhatsNewDialogProps {
	/** Gate automatic popup until the main workspace is settled and no other modal is up. */
	enabled: boolean;
	/** Start a fresh draft session when a slide's CTA launches a workspace action. */
	onNewSession?: () => void;
}

/**
 * Shows the split-layout "新功能" announcement once per upgraded app version
 * when `RELEASES` contains highlights for the running version.
 */
export function WhatsNewDialog({ enabled, onNewSession }: WhatsNewDialogProps) {
	const [release, setRelease] = useState<ReleaseHighlight | null>(null);
	const [slideIndex, setSlideIndex] = useState(0);
	const [direction, setDirection] = useState(1);
	const [open, setOpen] = useState(false);
	const checkedRef = useRef(false);
	const skipCloseFocusRef = useRef(false);
	const reduced = useReducedMotion();

	useEffect(() => {
		if (!enabled || checkedRef.current) return;
		checkedRef.current = true;
		let alive = true;
		void getVersion()
			.then((version) => {
				if (!alive) return;
				const { release: next, shouldRecordSilently } =
					resolveWhatsNewRelease(version);
				if (shouldRecordSilently) {
					writeLastSeenVersion(version);
					return;
				}
				if (next) {
					setRelease(next);
					setSlideIndex(0);
					setOpen(true);
				}
			})
			.catch(() => {
				// Non-Tauri / test environments without app version metadata stay silent.
			});
		return () => {
			alive = false;
		};
	}, [enabled]);

	const slides: ReleaseSlide[] = release
		? release.slides?.length
			? release.slides
			: [release]
		: [];
	const current = slides[Math.min(slideIndex, Math.max(0, slides.length - 1))];
	const hasMultiple = slides.length > 1;
	const isOverlayMedia =
		current?.media?.kind === 'image' || current?.media?.kind === 'video';

	const goTo = useCallback(
		(nextIdx: number) => {
			if (!hasMultiple || nextIdx === slideIndex) return;
			setDirection(nextIdx > slideIndex ? 1 : -1);
			setSlideIndex(nextIdx);
		},
		[hasMultiple, slideIndex]
	);

	const goPrev = useCallback(() => {
		if (!hasMultiple) return;
		setDirection(-1);
		setSlideIndex((i) => (i - 1 + slides.length) % slides.length);
	}, [hasMultiple, slides.length]);

	const goNext = useCallback(() => {
		if (!hasMultiple) return;
		setDirection(1);
		setSlideIndex((i) => (i + 1) % slides.length);
	}, [hasMultiple, slides.length]);

	const dismiss = useCallback(() => {
		if (release) writeLastSeenVersion(release.version);
		setOpen(false);
	}, [release]);

	const handlePrimary = useCallback(() => {
		if (!release || !current) return;
		const { settingsPage, url, newSession, composerPrefill, openDockTab } =
			current.primaryAction;
		writeLastSeenVersion(release.version);
		if (composerPrefill) skipCloseFocusRef.current = true;
		setOpen(false);
		if (newSession) {
			if (!onNewSession) {
				if (settingsPage) openSettings(settingsPage);
				if (url) void openUrl(url).catch(() => {});
				return;
			}
			onNewSession();
		}
		if (openDockTab) {
			const dock = useDockStore.getState();
			dock.setTab(openDockTab);
			dock.setOpen(true);
		}
		if (composerPrefill) requestComposerPrefill(composerPrefill);
		if (settingsPage) openSettings(settingsPage);
		if (url) void openUrl(url).catch(() => {});
	}, [release, current, onNewSession]);

	if (!release || !current) return null;

	return (
		<Dialog
			open={open}
			onOpenChange={(next) => {
				if (!next) dismiss();
			}}
		>
			<DialogContent
				hideClose
				onCloseAutoFocus={(e) => {
					if (skipCloseFocusRef.current) {
						skipCloseFocusRef.current = false;
						e.preventDefault();
					}
				}}
				onKeyDown={(e) => {
					if (!hasMultiple) return;
					if (e.key === 'ArrowLeft') {
						e.preventDefault();
						goPrev();
					} else if (e.key === 'ArrowRight') {
						e.preventDefault();
						goNext();
					}
				}}
				className="border-hairline grid w-[calc(100vw-2rem)] max-w-[780px]
					grid-cols-1 gap-0 overflow-hidden rounded-[20px] border bg-white p-0
					shadow-2xl sm:min-h-[440px]
					sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]"
			>
				{/* Left content panel */}
				<div
					className="relative flex min-w-0 flex-col px-6 pt-4 pb-6 sm:px-8
						sm:pt-4 sm:pb-7"
				>
					{/* Mobile-only close button when the right visual column is hidden */}
					<button
						type="button"
						onClick={dismiss}
						aria-label="关闭"
						className={cn(
							`absolute top-4 right-4 inline-flex size-8 cursor-pointer
							items-center justify-center rounded-lg bg-neutral-100
							text-neutral-600 transition-colors hover:bg-neutral-200 sm:hidden`,
							FOCUS_RING
						)}
					>
						<X className="size-4" aria-hidden="true" />
					</button>

					<div className="flex items-center justify-between gap-3 pr-10 sm:pr-0">
						<span
							className="w-fit rounded-full bg-sky-500/12 px-2.5 py-0.5
								text-[11.5px] font-medium text-sky-700 dark:bg-sky-400/15
								dark:text-sky-300"
						>
							{current.badge ?? '新功能'}
						</span>
						{hasMultiple && (
							<div
								className="flex items-center gap-1"
								role="group"
								aria-label="切换新功能"
							>
								<button
									type="button"
									onClick={goPrev}
									aria-label="上一项"
									className={cn(
										`inline-flex size-6 cursor-pointer items-center
										justify-center rounded-md text-neutral-500 transition-colors
										hover:bg-neutral-100 hover:text-neutral-800`,
										FOCUS_RING
									)}
								>
									<ChevronLeft className="size-3.5" aria-hidden="true" />
								</button>
								<div className="flex items-center gap-1 px-0.5">
									{slides.map((_, idx) => (
										<button
											key={idx}
											type="button"
											onClick={() => goTo(idx)}
											aria-label={`查看第 ${idx + 1} 项`}
											aria-current={idx === slideIndex ? 'true' : undefined}
											className={cn(
												`h-1.5 cursor-pointer rounded-full transition-all
												motion-reduce:transition-none`,
												idx === slideIndex
													? 'w-4 bg-neutral-800 dark:bg-neutral-200'
													: 'w-1.5 bg-neutral-300 hover:bg-neutral-400',
												FOCUS_RING
											)}
										/>
									))}
								</div>
								<button
									type="button"
									onClick={goNext}
									aria-label="下一项"
									className={cn(
										`inline-flex size-6 cursor-pointer items-center
										justify-center rounded-md text-neutral-500 transition-colors
										hover:bg-neutral-100 hover:text-neutral-800`,
										FOCUS_RING
									)}
								>
									<ChevronRight className="size-3.5" aria-hidden="true" />
								</button>
							</div>
						)}
					</div>

					<div className="relative min-h-0 flex-1 overflow-x-clip">
						<AnimatePresence initial={false} mode="wait" custom={direction}>
							<motion.div
								key={slideIndex}
								custom={direction}
								variants={reduced ? REDUCED_VARIANTS : COPY_VARIANTS}
								initial="enter"
								animate="center"
								exit="exit"
								className="flex flex-col"
							>
								<DialogTitle
									className="mt-3 text-[26px] leading-[1.2] font-semibold
										tracking-tight whitespace-pre-line text-neutral-900
										sm:text-[28px]"
								>
									{current.title}
								</DialogTitle>

								<DialogDescription
									className="mt-3 text-[13px] leading-[1.6] text-neutral-500"
								>
									{current.description}
									{current.link && (
										<>
											{' '}
											<button
												type="button"
												onClick={() =>
													void openUrl(current.link!.url).catch(() => {})
												}
												className="cursor-pointer underline underline-offset-2
													hover:text-neutral-700"
											>
												{current.link.label}
											</button>
										</>
									)}
								</DialogDescription>

								{current.features && current.features.length > 0 && (
									<ul className="mt-6 flex flex-col gap-3.5">
										{current.features.map((feature, idx) => {
											const Icon = FEATURE_ICON[feature.icon] ?? Sparkles;
											return (
												<li key={idx} className="flex items-start gap-2.5">
													<Icon
														aria-hidden="true"
														className="mt-0.5 size-4 shrink-0 text-neutral-600"
													/>
													<span
														className="text-[13px] leading-[1.5]
															text-neutral-700"
													>
														{feature.text}
													</span>
												</li>
											);
										})}
									</ul>
								)}
							</motion.div>
						</AnimatePresence>
					</div>

					<div className="mt-auto flex flex-col gap-2 pt-7">
						<button
							type="button"
							onClick={handlePrimary}
							className={cn(
								`h-10 w-full cursor-pointer rounded-[10px] bg-neutral-900 px-4
								text-[13px] font-medium text-white transition-colors
								hover:bg-neutral-800 dark:bg-white dark:text-neutral-900
								dark:hover:bg-neutral-200`,
								FOCUS_RING
							)}
						>
							{current.primaryAction.label}
						</button>
						<button
							type="button"
							onClick={dismiss}
							className={cn(
								`h-10 w-full cursor-pointer rounded-[10px] bg-neutral-100 px-4
								text-[13px] font-medium text-neutral-700 transition-colors
								hover:bg-neutral-200/80 dark:bg-[var(--husk-hover)]
								dark:text-neutral-200 dark:hover:bg-[var(--husk-border)]`,
								FOCUS_RING
							)}
						>
							{current.secondaryLabel ?? '稍后'}
						</button>
					</div>
				</div>

				{/* Right full-bleed artwork panel */}
				<div
					className="wn-cursor-stage relative hidden min-h-[440px]
						overflow-hidden sm:block"
				>
					<AnimatePresence initial={false} mode="popLayout" custom={direction}>
						<motion.div
							key={slideIndex}
							custom={direction}
							variants={reduced ? REDUCED_VARIANTS : MEDIA_VARIANTS}
							initial="enter"
							animate="center"
							exit="exit"
							className="absolute inset-0"
						>
							<ReleaseMediaPanel version={release.version} slide={current} />
						</motion.div>
					</AnimatePresence>
					<button
						type="button"
						onClick={dismiss}
						aria-label="关闭"
						className={cn(
							`absolute top-3.5 right-3.5 inline-flex size-8 cursor-pointer
							items-center justify-center rounded-lg backdrop-blur-sm
							transition-colors`,
							isOverlayMedia
								? 'bg-white/18 text-white/90 hover:bg-white/28'
								: `text-text-secondary hover:text-text-primary
									bg-[var(--husk-hover)] hover:bg-[var(--husk-border)]`,
							FOCUS_RING
						)}
					>
						<X className="size-4" aria-hidden="true" />
					</button>
				</div>
			</DialogContent>
		</Dialog>
	);
}
