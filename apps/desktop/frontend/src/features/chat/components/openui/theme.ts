import {
	CHART_PALETTE_KEYS,
	type Theme,
} from '@openuidev/react-components/theme';
import { chartRamp } from './palette';

const font = 'var(--husk-ui-font), system-ui, sans-serif';
const mono = 'var(--husk-code-font)';
const ink = 'var(--husk-fg)';
const accent = 'var(--husk-accent)';
const primary = 'var(--husk-n900)';
const inverse = 'var(--husk-n50)';
const border = 'var(--husk-border)';
const muted = 'var(--husk-fg-muted)';
const warn = 'var(--husk-warn)';
const danger = 'var(--husk-error)';
const success = 'var(--husk-overlay-success)';
const tint = (value: string, amount = 12) =>
	'color-mix(in srgb, ' + value + ' ' + amount + '%, transparent)';

// The SDK consumes composite font shorthands separately from fontBody.
const textStyles: Record<string, string> = {};
for (const family of ['Body', 'Label', 'Numbers', 'Code']) {
	const code = family === 'Code';
	const sizes = code
		? { Sm: 12, Default: 13 }
		: { Xs: 12, Sm: 13, Default: 14, Lg: 16 };
	for (const [size, px] of Object.entries(sizes)) {
		const key = 'text' + family + size;
		const face =
			px +
			'px/' +
			(family === 'Label' ? '1.35 ' : '1.5 ') +
			(code ? mono : font);
		textStyles[key] = '400 ' + face;
		textStyles[key + 'Heavy'] = '550 ' + face;
	}
}
for (const [size, px] of Object.entries({
	Xs: 14,
	Sm: 16,
	Md: 20,
	Lg: 24,
	Xl: 28,
})) {
	const face = '600 ' + px + 'px/1.3 ' + font;
	textStyles['textHeading' + size] = face;
	if (size !== 'Xs') textStyles['textNumbersHeading' + size] = face;
}

export const huskTheme: Theme = {
	...textStyles,
	...Object.fromEntries(CHART_PALETTE_KEYS.map((k) => [k, chartRamp])),
	fontBody: font,
	fontHeading: font,
	fontLabel: font,
	fontNumbers: font,
	fontCode: mono,
	fontSizeXs: '12px',
	fontSizeSm: '13px',
	fontSizeMd: '14px',
	fontSizeLg: '16px',
	fontWeightHeavy: '600',
	fontVariationRegular: 'normal',
	fontVariationMedium: 'normal',
	background: 'var(--husk-bg)',
	foreground: 'var(--husk-card)',
	popoverBackground: 'var(--husk-white)',
	sunkLight: 'var(--husk-subtle-surface)',
	sunk: 'var(--husk-panel)',
	sunkDeep: 'var(--husk-n200)',
	elevatedLight: 'var(--husk-card)',
	elevated: 'var(--husk-active)',
	elevatedStrong: 'var(--husk-hover)',
	elevatedIntense: 'var(--husk-n200)',
	highlightSubtle: 'var(--husk-subtle-surface)',
	highlight: 'var(--husk-overlay-highlight)',
	highlightStrong: 'var(--husk-hover)',
	highlightIntense: 'var(--husk-n200)',
	invertedBackground: primary,
	textNeutralPrimary: ink,
	textNeutralSecondary: 'var(--husk-fg-secondary)',
	textNeutralTertiary: muted,
	textNeutralLink: accent,
	textBrand: accent,
	textAccentPrimary: inverse,
	textAccentSecondary: tint(inverse, 80),
	textAccentTertiary: tint(inverse, 60),
	interactiveAccentDefault: primary,
	interactiveAccentHover: tint(primary, 90),
	interactiveAccentPressed: 'var(--husk-n800)',
	interactiveAccentDisabled: tint(primary, 50),
	interactiveDestructiveDefault: danger,
	interactiveDestructiveHover: tint(danger, 90),
	interactiveDestructivePressed: danger,
	interactiveDestructiveDisabled: tint(danger, 50),
	textDangerPrimary: danger,
	textDangerSecondary: tint(danger, 85),
	textDangerTertiary: tint(danger, 65),
	textSuccessPrimary: success,
	textAlertPrimary: warn,
	textInfoPrimary: 'var(--husk-token-fg)',
	textPurplePrimary: 'var(--husk-running)',
	textPinkPrimary: 'var(--husk-think-xhigh)',
	infoBackground: 'var(--husk-token-bg)',
	dangerBackground: tint(danger),
	successBackground: tint('var(--husk-activity)'),
	alertBackground: tint(warn),
	purpleBackground: tint('var(--husk-running)'),
	pinkBackground: tint('var(--husk-think-xhigh)'),
	borderDefault: border,
	borderInteractive: 'var(--husk-n300)',
	borderInteractiveEmphasis: 'var(--husk-focus)',
	borderInteractiveSelected: primary,
	borderAccent: primary,
	borderAccentEmphasis: tint(accent, 55),
	borderDanger: tint(danger, 25),
	borderDangerEmphasis: danger,
	borderAlert: tint(warn, 25),
	borderAlertEmphasis: warn,
	borderSuccess: tint(success, 25),
	borderSuccessEmphasis: success,
	borderInfo: 'var(--husk-token-ring)',
	borderInfoEmphasis: accent,
	spaceXs: '4px',
	spaceS: '8px',
	spaceM: '12px',
	spaceL: '16px',
	spaceXl: '20px',
	space2xl: '24px',
	radiusXs: '4px',
	radiusS: '6px',
	radiusM: '10px',
	radiusL: '14px',
	radiusXl: '18px',
	radius2xl: '18px',
	radius3xl: '22px',
	shadowS: '0 1px 2px rgb(0 0 0 / 0.05)',
	shadowM: '0 1px 3px rgb(0 0 0 / 0.1)',
	shadowL: '0 4px 12px var(--husk-scroll-shadow)',
};
