import { useRef, useState } from 'react';
import { X } from '@keyline-icons/react';
import { AnimatePresence, motion, useReducedMotion } from 'motion/react';
import { Dialog, DialogContent } from '@/components/ui/dialog';
import type { Release } from '../../types';
import { writeLastSeenVersion } from '../../lib/storage';
import { SlideContent } from './slide-content';
import { SlideNavigation } from './slide-navigation';
import { SlideMedia } from './slide-media';
import {
	COPY_VARIANTS,
	MEDIA_VARIANTS,
	REDUCED_VARIANTS,
} from './slide-motion';
import { runReleaseAction } from '../../lib/actions';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';

export function ReleaseDialog({
	release,
	onNewSession,
}: {
	release: Release;
	onNewSession?: () => void;
}) {
	const { slides } = release;
	const [{ slideIndex, direction }, setPosition] = useState({
		slideIndex: 0,
		direction: 1,
	});
	const [open, setOpen] = useState(true);
	const skipCloseFocusRef = useRef(false);
	const reduced = useReducedMotion();
	const current = slides[slideIndex];
	const isOverlayMedia = current.media.kind !== 'preview';

	function move(delta: number) {
		if (!delta) return;
		setPosition(({ slideIndex }) => ({
			slideIndex: (slideIndex + delta + slides.length) % slides.length,
			direction: Math.sign(delta),
		}));
	}
	function dismiss() {
		writeLastSeenVersion(release.version);
		setOpen(false);
	}
	function handlePrimary() {
		skipCloseFocusRef.current =
			current.primaryAction.kind === 'draft' && !!onNewSession;
		dismiss();
		runReleaseAction(current.primaryAction, onNewSession);
	}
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
					if (slides.length < 2) return;
					if (e.key === 'ArrowLeft') {
						e.preventDefault();
						move(-1);
					} else if (e.key === 'ArrowRight') {
						e.preventDefault();
						move(1);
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
						<SlideNavigation
							count={slides.length}
							index={slideIndex}
							move={move}
						/>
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
								<SlideContent slide={current} />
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
					className="relative hidden min-h-[440px] overflow-hidden bg-[#f3f3f5]
						sm:block dark:bg-[#141418]"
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
							<SlideMedia version={release.version} media={current.media} />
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
