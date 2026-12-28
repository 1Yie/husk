import {
	Bot,
	Clock,
	CursorSparkles,
	Globe,
	Layers,
	ShieldCheck,
	Sparkles,
	Zap,
} from '@keyline-icons/react';
import { DialogTitle, DialogDescription } from '@/components/ui/dialog';
import { openUrl } from '@/lib/agent-ipc/sessions';
import type { ReleaseFeatureIcon, ReleaseSlide } from '../../types';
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

export function SlideContent({ slide }: { slide: ReleaseSlide }) {
	const { link } = slide;
	return (
		<>
			<DialogTitle
				className="mt-3 text-[26px] leading-[1.2] font-semibold tracking-tight
					whitespace-pre-line text-neutral-900 sm:text-[28px]"
			>
				{slide.title}
			</DialogTitle>

			<DialogDescription
				className="mt-3 text-[13px] leading-[1.6] text-neutral-500"
			>
				{slide.description}
				{link && (
					<>
						{' '}
						<button
							type="button"
							onClick={() => void openUrl(link.url).catch(() => {})}
							className="cursor-pointer underline underline-offset-2
								hover:text-neutral-700"
						>
							{link.label}
						</button>
					</>
				)}
			</DialogDescription>

			{slide.features && slide.features.length > 0 && (
				<ul className="mt-6 flex flex-col gap-3.5">
					{slide.features.map((feature, idx) => {
						const Icon = FEATURE_ICON[feature.icon];
						return (
							<li key={idx} className="flex items-start gap-2.5">
								<Icon
									aria-hidden="true"
									className="mt-0.5 size-4 shrink-0 text-neutral-600"
								/>
								<span className="text-[13px] leading-[1.5] text-neutral-700">
									{feature.text}
								</span>
							</li>
						);
					})}
				</ul>
			)}
		</>
	);
}
