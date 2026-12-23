import type { DockTab } from '@/features/chat/components/dock/state';
import type { SettingsTarget } from '@/lib/settings-bus';

export type ReleaseFeatureIcon =
	| 'sparkles'
	| 'computer'
	| 'layers'
	| 'bolt'
	| 'shield'
	| 'globe'
	| 'bot'
	| 'clock';

export interface ReleaseFeature {
	icon: ReleaseFeatureIcon;
	text: string;
}

export interface ReleaseMediaImage {
	kind: 'image';
	src: string;
	alt: string;
}

export interface ReleaseMediaVideo {
	kind: 'video';
	src: string;
	poster?: string;
	alt: string;
}

export interface ReleaseMediaBuiltin {
	kind: 'cursor' | 'browser' | 'orch';
}

export type ReleaseMedia =
	ReleaseMediaImage | ReleaseMediaVideo | ReleaseMediaBuiltin;

export interface ReleaseSlide {
	/** Top pill badge text; defaults to "新功能". */
	badge?: string;
	/** Bold multi-line headline. */
	title: string;
	/** Short supporting paragraph below the headline. */
	description: string;
	/** Optional inline link at the end of the description. */
	link?: { label: string; url: string };
	/** Optional 2 to 4 concise highlight rows. */
	features?: ReleaseFeature[];
	/** Primary solid CTA button. */
	primaryAction: {
		label: string;
		settingsPage?: SettingsTarget;
		url?: string;
		/** Start a fresh draft session before applying the quick action. */
		newSession?: boolean;
		/** Prefill the composer textarea and place the caret at the end. */
		composerPrefill?: string;
		/** Open the right session dock on this tab. */
		openDockTab?: DockTab;
	};
	/** Secondary soft button label; defaults to "稍后". */
	secondaryLabel?: string;
	/** Optional full-bleed right-side artwork (defaults to the cursor demo). */
	media?: ReleaseMedia;
}

export interface ReleaseHighlight extends ReleaseSlide {
	/** Exact app version matching `getVersion()` (e.g. "0.5.2"). */
	version: string;
	/** Optional additional switchable cards for the same version. */
	slides?: ReleaseSlide[];
}

/**
 * Per-version "What's New" cards. Add an entry whose `version` matches
 * `crates/app-tauri/Cargo.toml` to show the announcement once after upgrading.
 */
export const RELEASES: ReleaseHighlight[] = [
	{
		version: '0.5.2',
		badge: '新功能',
		title: '用自然语言\n直接操控桌面应用',
		description:
			'全新电脑控制能力上线。智能体可以观察当前界面、识别控件，并在你的授权下完成跨应用操作。',
		primaryAction: {
			label: '立即体验',
			newSession: true,
			composerPrefill: '/computer ',
		},
		secondaryLabel: '稍后',
		media: { kind: 'cursor' },
		slides: [
			{
				badge: '新功能',
				title: '用自然语言\n直接操控桌面应用',
				description:
					'全新电脑控制能力上线。智能体可以观察当前界面、识别控件，并在你的授权下完成跨应用操作。',
				primaryAction: {
					label: '立即体验',
					newSession: true,
					composerPrefill: '/computer ',
				},
				secondaryLabel: '稍后',
				media: { kind: 'cursor' },
			},
			{
				badge: '新功能',
				title: '内置智能浏览器\n自动化完成流水线',
				description:
					'智能体可直接操控内置浏览器，串联浏览、提取与操作步骤，自动化完成流水线工作。',
				primaryAction: {
					label: '立即体验',
					newSession: true,
					composerPrefill: '/browser ',
					openDockTab: 'browser',
				},
				secondaryLabel: '稍后',
				media: { kind: 'browser' },
			},
			{
				badge: '新功能',
				title: '智能编排器\n按角色自动调度模型',
				description:
					'配置角色路由后，系统会根据任务自动分派不同模型协作执行，兼顾效果与成本。',
				primaryAction: {
					label: '前往设置',
					settingsPage: 'orch',
				},
				secondaryLabel: '稍后',
				media: { kind: 'orch' },
			},
		],
	},
];

export function findRelease(version: string): ReleaseHighlight | undefined {
	const normalized = version.trim();
	if (!normalized) return undefined;
	return RELEASES.find((item) => item.version === normalized);
}
