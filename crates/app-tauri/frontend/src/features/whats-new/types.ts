import type { ComponentType } from 'react';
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

interface ReleaseFeature {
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

export type ReleaseMedia =
	| ReleaseMediaImage
	| ReleaseMediaVideo
	| {
			kind: 'preview';
			component: ComponentType;
	  };

export type ReleaseAction =
	| { kind: 'draft'; prefill: string; dock?: DockTab }
	| { kind: 'settings'; page: SettingsTarget }
	| { kind: 'url'; url: string };

export interface ReleaseSlide {
	badge?: string;
	title: string;
	description: string;
	link?: { label: string; url: string };
	features?: readonly ReleaseFeature[];
	primaryAction: ReleaseAction & { label: string };
	secondaryLabel?: string;
	media: ReleaseMedia;
}

export type ReleaseSlides = readonly [ReleaseSlide, ...ReleaseSlide[]];
export interface Release {
	version: string;
	slides: ReleaseSlides;
}
