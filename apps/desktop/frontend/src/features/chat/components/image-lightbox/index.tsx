import { type ReactElement, useEffect, useRef, useState } from 'react';
import { Content, Overlay } from '@radix-ui/react-dialog';
import {
	ArrowLeft,
	ArrowRight,
	ChevronDown,
	Download,
	Image,
	X,
} from '@keyline-icons/react';
import { invoke } from '@tauri-apps/api/core';
import {
	Dialog,
	DialogClose,
	DialogPortal,
	DialogTitle,
	DialogTrigger,
} from '@/components/ui/dialog';
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Skeleton } from '@/components/ui/skeleton';
import { resolveWorkspaceLink } from '@/features/workspace-files/lib/file-reference';
import type { FilePreview } from '@/features/workspace-files/types';
import { saveDownload } from '@/lib/agent-ipc/sessions';
import { FOCUS_RING, SURFACE_FLOATING_PILL } from '@/lib/theme';
import { cn } from '@/lib/utils';
import { isMac } from '@/lib/platform';

type Props =
	| {
			images: { name: string; src: string | null | undefined }[];
			startIndex: number;
	  }
	| { paths: string[]; root: string; linked?: string[]; sessionKey?: string };
const floating = cn(
	SURFACE_FLOATING_PILL,
	'gap-1.5 text-[13px] font-medium text-neutral-900 transition-colors disabled:opacity-50'
);
const scales = [0, 50, 100, 150, 200, 300];
const scaleLabel = (scale: number) => (scale ? `${scale}%` : '适应窗口');
const filename = (path: string) => path.split(/[\\/]/).pop() || '图像';

export function ToolImageLink({
	label,
	...props
}: Extract<Props, { paths: string[] }> & { label?: string }) {
	const text = label || filename(props.paths[0]);
	return (
		// Portal clicks bubble through React, including next/close in the viewer.
		<span
			className="max-w-full min-w-0"
			onClick={(event) => event.stopPropagation()}
		>
			<ImageLightbox {...props}>
				<button
					type="button"
					title={text}
					className={cn(
						'block max-w-full cursor-pointer truncate text-inherit',
						FOCUS_RING
					)}
				>
					{text}
				</button>
			</ImageLightbox>
		</span>
	);
}

export function ImageLightbox({
	children,
	...props
}: Props & { children: ReactElement }) {
	return (
		<Dialog>
			<DialogTrigger asChild>{children}</DialogTrigger>
			<DialogPortal>
				<Overlay
					className="fixed inset-0 z-50
						bg-[color-mix(in_srgb,var(--husk-n100)_78%,transparent)]
						backdrop-blur-md"
				/>
				<Viewer {...props} />
			</DialogPortal>
		</Dialog>
	);
}

function Viewer(props: Props) {
	const [index, setIndex] = useState(
		'startIndex' in props ? props.startIndex : 0
	);
	const [zoom, setZoom] = useState(0);
	const [preview, setPreview] = useState<{ name: string; src: string }>();
	const [loadError, setError] = useState('');
	const [saveError, setSaveError] = useState(false);
	const [saving, setSaving] = useState(false);
	const [width, setWidth] = useState(0);
	const stage = useRef<HTMLDivElement>(null);
	const imageMenu = useRef<HTMLButtonElement>(null);
	const zoomMenu = useRef<HTMLButtonElement>(null);
	const restoreFocus = (trigger: HTMLButtonElement | null) => {
		if (document.activeElement === document.body)
			trigger?.focus({ preventScroll: true });
	};
	const drag = useRef<{ x: number; y: number } | null>(null);
	const attachment = 'images' in props ? props.images[index] : undefined;
	const names =
		'images' in props
			? props.images.map((image) => image.name)
			: props.paths.map(filename);
	const name = preview?.name ?? names[index];
	const src = attachment ? attachment.src : preview?.src;
	const error =
		attachment?.src === null ? '无法读取图片，文件可能已移动或删除' : loadError;
	const selected =
		'paths' in props
			? resolveWorkspaceLink(props.paths[index], props.root, props.linked)
			: undefined;
	const folder =
		selected?.linkedRoot ?? ('root' in props ? props.root : undefined);
	const path = selected?.path;
	// Only a filename is sent. The Core resolves it against its live session
	// handles. A missing handle must never fall through to a file read.
	const observation =
		'paths' in props && !path
			? /(?:^|[\\/])device-observations[\\/](husk-observation-[\w-]+\.png)$/.exec(
					props.paths[index]
				)?.[1]
			: undefined;
	const session =
		'paths' in props && props.sessionKey?.startsWith(props.root + ':')
			? Number(props.sessionKey.slice(props.root.length + 1))
			: undefined;
	const multiple = names.length > 1;
	const select = (next: number) => {
		if (next < 0 || next >= names.length || next === index) return;
		setZoom(0);
		setWidth(0);
		setPreview(undefined);
		setError('');
		setSaveError(false);
		setIndex(next);
	};

	useEffect(() => {
		if (!folder) return;
		if (!path && !observation) {
			setError('图片不在已授权的工作区内');
			return;
		}
		if (
			observation &&
			(!session || !Number.isSafeInteger(session) || session < 1)
		) {
			setError('截图已过期或不属于当前会话');
			return;
		}
		let current = true;
		const request = observation
			? invoke<FilePreview>('agent_session', {
					op: 'device_image',
					path: folder,
					id: session,
					payload: { name: observation },
				})
			: invoke<FilePreview>('workspace_preview_file', { root: folder, path });
		void request.then(
			(result) => {
				if (!current) return;
				if (
					result.kind === 'image' &&
					result.data &&
					/^image\/(png|jpeg|gif|webp)$/.test(result.mime ?? '')
				) {
					setPreview({
						name: result.name,
						src: `data:${result.mime};base64,${result.data}`,
					});
				} else {
					setError(
						result.kind === 'too_large'
							? '图片超过 8 MiB，无法预览'
							: '不支持此图片格式'
					);
				}
			},
			() => {
				if (current)
					setError(
						observation
							? '截图已过期或不属于当前会话'
							: '无法读取图片，文件可能已移动或删除'
					);
			}
		);
		return () => {
			current = false;
		};
	}, [folder, path, index, observation, session]);

	useEffect(() => {
		const el = stage.current;
		if (el && zoom) {
			el.scrollLeft = (el.scrollWidth - el.clientWidth) / 2;
			el.scrollTop = (el.scrollHeight - el.clientHeight) / 2;
		}
	}, [zoom, width]);

	return (
		<Content
			aria-describedby={undefined}
			data-image-lightbox=""
			className="fixed inset-0 z-50 flex flex-col text-neutral-900 outline-none
				select-none"
			onKeyDown={(event) => {
				if (!event.currentTarget.contains(event.target as Node)) return;
				if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
					event.preventDefault();
					select(index + (event.key === 'ArrowLeft' ? -1 : 1));
				}
			}}
		>
			<DialogTitle className="sr-only">{name}</DialogTitle>
			<div
				data-tauri-drag-region="deep"
				className={cn(
					'flex h-12 shrink-0 items-center gap-1.5 px-3',
					isMac && 'pl-20'
				)}
			>
				{multiple ? (
					<DropdownMenu>
						<DropdownMenuTrigger
							ref={imageMenu}
							data-tauri-drag-region="false"
							className={cn(floating, 'px-3')}
							aria-label="选择图像"
						>
							<Image size={16} aria-hidden />
							<span className="max-[400px]:hidden">图像</span>
							<ChevronDown size={13} aria-hidden />
						</DropdownMenuTrigger>
						<DropdownMenuContent
							onCloseAutoFocus={() => restoreFocus(imageMenu.current)}
							align="start"
							className="max-h-[60vh] max-w-[min(21rem,80vw)] overflow-y-auto"
						>
							<DropdownMenuRadioGroup
								value={String(index)}
								onValueChange={(v) => select(Number(v))}
							>
								{names.map((label, i) => (
									<DropdownMenuRadioItem
										key={i}
										value={String(i)}
										className="text-xs"
									>
										<span className="truncate">
											{i + 1}. {label}
										</span>
									</DropdownMenuRadioItem>
								))}
							</DropdownMenuRadioGroup>
						</DropdownMenuContent>
					</DropdownMenu>
				) : (
					<span className="flex min-w-0 items-center gap-1.5 text-[13px]">
						<Image size={16} className="shrink-0" aria-hidden />
						<span className="truncate">{name}</span>
					</span>
				)}
				<div className="flex-1 self-stretch" />
				<DropdownMenu>
					<DropdownMenuTrigger
						ref={zoomMenu}
						data-tauri-drag-region="false"
						aria-label={`缩放，${scaleLabel(zoom)}`}
						disabled={!width || !!error}
						className={cn(floating, 'px-3')}
					>
						{scaleLabel(zoom)}
						<ChevronDown size={13} aria-hidden />
					</DropdownMenuTrigger>
					<DropdownMenuContent
						align="end"
						onCloseAutoFocus={() => restoreFocus(zoomMenu.current)}
					>
						<DropdownMenuRadioGroup
							value={String(zoom)}
							onValueChange={(v) => setZoom(Number(v))}
						>
							{scales.map((n) => (
								<DropdownMenuRadioItem
									value={String(n)}
									key={n}
									className="text-xs"
								>
									{n === 100 ? '原始尺寸 (100%)' : scaleLabel(n)}
								</DropdownMenuRadioItem>
							))}
						</DropdownMenuRadioGroup>
					</DropdownMenuContent>
				</DropdownMenu>
				<button
					type="button"
					data-tauri-drag-region="false"
					aria-label="另存图片"
					className={cn(floating, 'w-8')}
					disabled={!src || saving || !!error}
					onClick={async () => {
						if (!src) return;
						setSaving(true);
						setSaveError(false);
						try {
							await saveDownload(name, src.slice(src.indexOf(',') + 1));
						} catch {
							setSaveError(true);
						} finally {
							setSaving(false);
						}
					}}
				>
					<Download size={17} aria-hidden />
				</button>
				<DialogClose
					data-tauri-drag-region="false"
					aria-label="关闭图片"
					className={cn(floating, 'w-8')}
				>
					<X size={16} aria-hidden />
				</DialogClose>
			</div>
			<div className="relative min-h-0 flex-1">
				<DialogClose
					aria-label="返回聊天"
					tabIndex={-1}
					className="absolute inset-0 h-full w-full cursor-zoom-out"
				/>
				<div
					ref={stage}
					className={cn(
						'pointer-events-none absolute inset-y-0 flex overscroll-contain',
						multiple ? 'inset-x-14 max-sm:inset-x-3' : 'inset-x-6',
						zoom ? 'overflow-auto' : 'overflow-hidden'
					)}
				>
					{error ? (
						<p role="alert" className="m-auto text-sm">
							{error}
						</p>
					) : src ? (
						<img
							key={index}
							src={src}
							alt={name}
							draggable={false}
							className={cn(
								'pointer-events-auto m-auto shrink-0 rounded-lg shadow-sm',
								zoom
									? 'max-w-none cursor-grab touch-none active:cursor-grabbing'
									: 'max-h-full max-w-full'
							)}
							style={zoom ? { width: (width * zoom) / 100 } : undefined}
							onLoad={(e) => setWidth(e.currentTarget.naturalWidth)}
							onError={() => setError('图片损坏，无法显示')}
							onPointerDown={(e) => {
								const el = stage.current;
								if (!el || !zoom || e.button !== 0) return;
								e.currentTarget.setPointerCapture(e.pointerId);
								drag.current = {
									x: e.clientX + el.scrollLeft,
									y: e.clientY + el.scrollTop,
								};
							}}
							onPointerMove={(e) => {
								if (
									!drag.current ||
									!stage.current ||
									!e.currentTarget.hasPointerCapture(e.pointerId)
								)
									return;
								stage.current.scrollLeft = drag.current.x - e.clientX;
								stage.current.scrollTop = drag.current.y - e.clientY;
							}}
							onLostPointerCapture={() => {
								drag.current = null;
							}}
						/>
					) : (
						<div role="status" aria-label="加载图片" className="m-auto w-2/3">
							<Skeleton className="aspect-video max-h-[60vh]" />
						</div>
					)}
				</div>
				{index > 0 && (
					<button
						type="button"
						className={cn(
							floating,
							'absolute top-1/2 left-2 size-10 -translate-y-1/2'
						)}
						aria-label="上一张"
						onClick={() => select(index - 1)}
					>
						<ArrowLeft size={19} aria-hidden />
					</button>
				)}
				{index + 1 < names.length && (
					<button
						type="button"
						className={cn(
							floating,
							'absolute top-1/2 right-2 size-10 -translate-y-1/2'
						)}
						aria-label="下一张"
						onClick={() => select(index + 1)}
					>
						<ArrowRight size={19} aria-hidden />
					</button>
				)}
			</div>
			<div
				role="status"
				className="flex h-12 shrink-0 items-center justify-center text-xs
					text-neutral-700"
			>
				{saveError
					? '图片保存失败'
					: multiple && (
							<span className="rounded-md bg-neutral-200 px-2 py-0.5">
								第 {index + 1} 张，共 {names.length} 张
							</span>
						)}
			</div>
		</Content>
	);
}
