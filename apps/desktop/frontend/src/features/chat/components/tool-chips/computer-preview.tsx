import {
	createContext,
	useCallback,
	useContext,
	useEffect,
	useRef,
	useState,
} from 'react';
import { Image } from '@keyline-icons/react';
import { ImageLightbox } from '../image-lightbox';
import {
	ExpiredDeviceImage,
	readToolImage,
	type ToolImages,
} from '../image-lightbox/tool-image';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';

// A new device frame can evict a preview in an earlier, memoized turn.
export const ImageRevision = createContext(0);

// The journal can outlive the image. Check metadata even while collapsed,
// so the summary and its detail always use the same set of live images.
export function ComputerPreview({
	images,
	dimensions,
	children,
}: {
	images: ToolImages;
	dimensions?: string;
	children: (preview: React.ReactElement | null) => React.ReactElement;
}) {
	const revision = useContext(ImageRevision);
	// The parent keys this boundary by the session, authorizations and paths.
	// Batch rows can reconstruct equivalent arrays on every render.
	const [{ root, linked, sessionKey, paths }] = useState(images);
	// Retired session handles cannot return. Retry transient IPC failures
	// and workspace files on the next revision.
	const expired = useRef(new Set<string>());
	const failedReads = useRef(new Set<string>());
	const [available, setAvailable] = useState<string[]>([]);
	useEffect(() => {
		let current = true;
		failedReads.current.clear();
		const candidates = paths.filter((path) => !expired.current.has(path));
		if (!candidates.length) return;
		const checks = candidates.map(async (path) => {
			try {
				await readToolImage({ root, linked, sessionKey }, path, true);
				return true;
			} catch (error) {
				return error instanceof ExpiredDeviceImage ? 'expired' : false;
			}
		});
		void Promise.all(checks).then((ok) => {
			if (!current) return;
			setAvailable(
				candidates.filter((path, i) => {
					if (ok[i] === 'expired') expired.current.add(path);
					return ok[i] === true && !failedReads.current.has(path);
				})
			);
		});
		return () => {
			current = false;
		};
	}, [paths, root, linked, sessionKey, revision]);
	const remove = useCallback((path: string) => {
		failedReads.current.add(path);
		setAvailable((current) => current.filter((p) => p !== path));
	}, []);
	if (!available.length) return children(null);
	return children(
		<ImageLightbox
			key={JSON.stringify(available)}
			paths={available}
			root={root}
			linked={linked}
			sessionKey={sessionKey}
			onUnavailable={remove}
		>
			<button
				type="button"
				aria-label="预览画面"
				className={cn(
					`ml-2.5 flex min-h-7 max-w-[calc(100%-0.625rem)] cursor-pointer
					items-center gap-2 rounded-md px-1.5 text-[13px] text-neutral-500
					transition-colors hover:text-neutral-800`,
					FOCUS_RING
				)}
			>
				<Image
					size={15}
					strokeWidth={1.7}
					aria-hidden
					className="shrink-0 opacity-80"
				/>
				<span className="shrink-0">预览画面</span>
				{dimensions && (
					<span className="truncate text-xs text-neutral-400 tabular-nums">
						{dimensions}
					</span>
				)}
			</button>
		</ImageLightbox>
	);
}
