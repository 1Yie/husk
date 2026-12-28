/** Attached-file chips above the textarea — icon/thumbnail by kind, click an
 * image chip to inspect it in the lightbox before sending, ✕ removes. Content
 * itself never enters the textarea; it's inlined into the prompt at submit time. */

import { FileText, Image, File, X } from '@keyline-icons/react';
import { ImageLightbox } from '@/features/chat/components/image-lightbox';
import type { Attachment } from '@/lib/agent-ipc/index';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';

function formatBytes(bytes?: number): string | null {
	if (bytes == null || bytes < 0) return null;
	if (bytes < 1024) return `${bytes} B`;
	if (bytes < 1024 * 1024) {
		const kb = bytes / 1024;
		return `${kb >= 10 ? Math.round(kb) : kb.toFixed(1)} KB`;
	}
	return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function AttachmentChips({
	items,
	onRemove,
}: {
	items: Attachment[];
	onRemove: (path: string) => void;
}) {
	if (items.length === 0) return null;
	const lightboxImages = items
		.filter((x): x is Attachment & { data_url: string } =>
			Boolean(x.kind === 'image' && x.data_url)
		)
		.map((x) => ({ path: x.path, name: x.name, src: x.data_url }));

	return (
		<div className="flex flex-wrap gap-1.5 pb-1">
			{items.map((a) => {
				const sizeLabel = formatBytes(a.size);
				const imageIndex =
					a.kind === 'image' && a.data_url
						? lightboxImages.findIndex((img) => img.path === a.path)
						: -1;
				const tooltip = [
					a.path,
					sizeLabel,
					a.truncated ? '仅内联前 32 KB' : null,
				]
					.filter(Boolean)
					.join(' · ');

				const body = (
					<>
						<span className="shrink-0 text-neutral-500">
							{a.kind === 'image' && a.data_url ? (
								<img
									src={a.data_url}
									alt={a.name}
									className="h-4 w-4 rounded-sm object-cover"
								/>
							) : a.kind === 'image' ? (
								<Image className="h-3.5 w-3.5" aria-hidden="true" />
							) : a.kind === 'text' ? (
								<FileText className="h-3.5 w-3.5" aria-hidden="true" />
							) : (
								<File className="h-3.5 w-3.5" aria-hidden="true" />
							)}
						</span>
						<span className="truncate">{a.name}</span>
						{sizeLabel && (
							<span
								className="shrink-0 text-[10.5px] text-neutral-500 tabular-nums"
							>
								{sizeLabel}
							</span>
						)}
						{a.truncated && (
							<span
								className="shrink-0 rounded bg-amber-500/15 px-1 text-[10px]
									font-medium text-amber-700 dark:text-amber-300"
							>
								已截断
							</span>
						)}
					</>
				);

				return (
					<span
						key={a.path}
						title={tooltip}
						className="inline-flex max-w-[280px] items-center gap-1 rounded-md
							border
							border-[color-mix(in_srgb,var(--husk-n200)_60%,transparent)]
							bg-neutral-100 py-0.5 pr-1 pl-1.5 text-[11.5px] text-neutral-700"
					>
						{imageIndex >= 0 ? (
							<ImageLightbox images={lightboxImages} startIndex={imageIndex}>
								<button
									type="button"
									aria-label={`预览图片 ${a.name}`}
									className={cn(
										`flex min-w-0 cursor-zoom-in items-center gap-1.5 rounded-sm
											py-0.5 text-left`,
										FOCUS_RING
									)}
								>
									{body}
								</button>
							</ImageLightbox>
						) : (
							<span className="flex min-w-0 items-center gap-1.5 py-0.5">
								{body}
							</span>
						)}
						<button
							type="button"
							onClick={() => onRemove(a.path)}
							className={cn(
								`relative flex h-4 w-4 shrink-0 cursor-pointer items-center
								justify-center rounded-full text-neutral-500 after:absolute
								after:-inset-1 hover:bg-neutral-200 hover:text-neutral-700`,
								FOCUS_RING
							)}
							aria-label={`移除 ${a.name}`}
						>
							<X className="h-2.5 w-2.5" aria-hidden="true" />
						</button>
					</span>
				);
			})}
		</div>
	);
}
