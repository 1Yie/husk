const EASE_OUT = [0.23, 1, 0.32, 1] as const;

export const COPY_VARIANTS = {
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

export const MEDIA_VARIANTS = {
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

export const REDUCED_VARIANTS = {
	enter: { opacity: 0 },
	center: { opacity: 1, transition: { duration: 0.12 } },
	exit: { opacity: 0, transition: { duration: 0.1 } },
};
