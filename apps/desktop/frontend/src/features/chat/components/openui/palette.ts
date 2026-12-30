// The SDK samples the center for one series and its two neighbors for two.
// Keep these as live CSS values so a preference change also recolors mounted SVGs.
export const palette = [
	'var(--husk-accent)',
	'var(--husk-warn)',
	'var(--husk-activity)',
	'var(--husk-running)',
	'var(--husk-error)',
	'var(--husk-n500)',
	'var(--husk-think-low)',
];
export const chartRamp = [
	palette[6],
	palette[4],
	palette[2],
	palette[0],
	'color-mix(in srgb, var(--husk-accent) 40%, var(--husk-fg))',
	palette[1],
	palette[3],
	palette[5],
	'var(--husk-overlay-success)',
];
