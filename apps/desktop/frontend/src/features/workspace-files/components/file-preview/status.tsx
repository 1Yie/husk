import type { FilePreview } from '../../types';

export function sizeLabel(size: number) {
	if (size < 1024) return `${size} B`;
	if (size < 1024 * 1024) return `${(size / 1024).toFixed(1)} KiB`;
	return `${(size / (1024 * 1024)).toFixed(1)} MiB`;
}

export function PreviewStatus({
	file,
	language,
	lines,
	location,
}: {
	file: FilePreview;
	language?: string;
	lines?: number;
	location?: string;
}) {
	return (
		<footer className="workspace-files-status" aria-label="文件状态">
			<span>{language || file.mime || '文件'}</span>
			{lines !== undefined && <span>{lines.toLocaleString()} 行</span>}
			<span>{sizeLabel(file.size)}</span>
			<span className="ml-auto flex items-center gap-3">
				{location && (
					<span
						role="status"
						aria-label="文件定位"
						className="text-text-secondary"
					>
						{location}
					</span>
				)}
				只读
			</span>
		</footer>
	);
}
