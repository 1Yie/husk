import type { ReactNode } from 'react';
import styles from './preview-window.module.css';

export function PreviewWindow({
	children,
	header,
	className = '',
}: {
	children: ReactNode;
	header?: ReactNode;
	className?: string;
}) {
	return (
		<div
			className={`${styles.window} ${className} relative h-[214px] w-[268px]
				rounded-[14px]`}
		>
			<div
				className={`${styles.divider} relative flex items-center border-b px-3
					${header ? 'h-10 gap-2' : 'h-8 gap-1.5'}`}
			>
				<div className="flex shrink-0 items-center gap-1.5">
					<PreviewBar className="size-2 rounded-full" />
					<PreviewBar className="size-2 rounded-full" />
					<PreviewBar className="size-2 rounded-full" />
				</div>
				{header ?? <PreviewBar className="ml-auto h-1.5 w-10 rounded-full" />}
			</div>
			{children}
		</div>
	);
}

export function PreviewBar({
	className,
	tone = 'soft',
}: {
	className: string;
	tone?: 'soft' | 'mid';
}) {
	return (
		<span
			className={`${tone === 'soft' ? styles.barSoft : styles.barMid}
				${className}`}
		/>
	);
}

export function Pointer({ motion }: { motion: Record<string, string> }) {
	return (
		<div className={`${styles.cursor} ${motion.pointer}`}>
			<div className={`${styles.cursorWave} ${motion.wave}`} />
			<div className={`${styles.cursorArrow} ${motion.arrow}`}>
				<svg
					viewBox="0 0 28 28"
					width="28"
					height="28"
					className={`${styles.cursorSvg} ${motion.press}`}
				>
					<path
						d="M4 4L23 11.5L14.5 14.5L11.5 23Z"
						fill="#8b7cf7"
						stroke="white"
						strokeWidth="2.5"
						strokeLinejoin="round"
					/>
				</svg>
			</div>
		</div>
	);
}
