import { useRef, useState } from 'react';
import { Pause, Play } from '@keyline-icons/react';
import type { ReleaseMedia, ReleaseMediaVideo } from '../../types';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';

export function SlideMedia({ media, version }: { media: ReleaseMedia; version: string }) {
	switch (media.kind) {
		case 'preview': {
			const Preview = media.component;
			return (
				<div
					aria-hidden="true"
					className="relative flex h-full w-full items-center justify-center overflow-hidden select-none"
				>
					<Preview />
					<span className="text-text-muted/70 absolute bottom-3.5 left-4 text-[11px] font-medium tabular-nums">
						v{version}
					</span>
				</div>
			);
		}
		case 'video':
			return <VideoPreview media={media} />;
		case 'image':
			return (
				<img
					src={media.src}
					alt={media.alt}
					className="h-full w-full object-cover select-none"
					draggable={false}
				/>
			);
	}
}
function VideoPreview({ media }: { media: ReleaseMediaVideo }) {
	const videoRef = useRef<HTMLVideoElement>(null);
	const [playing, setPlaying] = useState(false);
	function toggleVideo() {
		const el = videoRef.current;
		if (!el) return;
		if (el.paused) void el.play().catch(() => setPlaying(false));
		else el.pause();
	}
	return (
		<div className="relative h-full w-full bg-[#060608]">
			<video
				ref={videoRef}
				src={media.src}
				poster={media.poster}
				aria-label={media.alt}
				onPlaying={() => setPlaying(true)}
				onPause={() => setPlaying(false)}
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
