export const EASE_OUT = [0.23, 1, 0.32, 1] as const;
export const STEP_SPRING = {
	type: 'spring' as const,
	stiffness: 460,
	damping: 36,
	mass: 0.85,
};

export const STEP_VARIANTS = {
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

export const REDUCED_STEP_VARIANTS = {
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

export const STEP_NUM_VARIANTS = {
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

export const REDUCED_FADE_VARIANTS = {
	enter: { opacity: 0 },
	center: { opacity: 1, transition: { duration: 0.12 } },
	exit: { opacity: 0, transition: { duration: 0.08 } },
};
