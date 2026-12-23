import { Check } from '@keyline-icons/react';
import './cursor-preview.css';

/** Calm desktop mockup driven by Husk's exact virtual cursor geometry and
 *  palette (`crates/agent-browser/src/scripts/cursor.js`). */
export function CursorPreview({ version }: { version: string }) {
	return (
		<div
			aria-hidden="true"
			className="wn-cursor-stage relative flex h-full w-full items-center
				justify-center overflow-hidden select-none"
		>
			{/* Miniature native-style desktop window (268 x 214) */}
			<div className="wn-window relative h-[214px] w-[268px] rounded-[14px]">
				{/* Title bar */}
				<div className="wn-divider flex h-8 items-center gap-1.5 border-b px-3">
					<span className="wn-bar-soft size-2 rounded-full" />
					<span className="wn-bar-soft size-2 rounded-full" />
					<span className="wn-bar-soft size-2 rounded-full" />
					<span className="wn-bar-soft ml-auto h-1.5 w-10 rounded-full" />
				</div>

				{/* Target 1: search / command field */}
				<div
					className="wn-search mx-3.5 mt-3.5 flex h-9 items-center gap-2
						rounded-lg px-3"
				>
					<span
						className="wn-bar-soft size-2.5 shrink-0 rounded-full border
							border-current opacity-50"
					/>
					<div className="relative flex flex-1 items-center">
						<span className="wn-search-bar h-2 w-24 rounded-full bg-[#8b7cf7]" />
						<span
							className="wn-search-caret ml-0.5 h-3.5 w-[1.5px] rounded-full
								bg-[#8b7cf7]"
						/>
					</div>
				</div>

				{/* Target 2: setting switch row */}
				<div
					className="wn-row mx-3.5 mt-3 flex h-12 items-center justify-between
						rounded-[10px] px-3"
				>
					<div className="flex flex-col gap-1.5">
						<span className="wn-bar-mid h-2 w-20 rounded-full" />
						<span className="wn-bar-soft h-1.5 w-14 rounded-full" />
					</div>
					<div className="wn-toggle-track relative h-5 w-9 rounded-full p-0.5">
						<span
							className="wn-toggle-knob block size-4 rounded-full bg-white
								shadow-xs"
						/>
					</div>
				</div>

				{/* Target 3: action button */}
				<div className="mx-3.5 mt-3">
					<div
						className="wn-btn relative flex h-9 w-full items-center
							justify-center rounded-lg"
					>
						<span
							className="wn-btn-label h-1.5 w-12 rounded-full bg-current
								opacity-85"
						/>
						<span
							className="wn-btn-check absolute inline-flex items-center
								justify-center"
						>
							<Check className="size-4" strokeWidth={2.5} />
						</span>
					</div>
				</div>

				{/* Husk's exact virtual cursor (`cursor.js`) */}
				<div className="wn-cursor">
					<div className="wn-cursor-wave" />
					<div className="wn-cursor-arrow">
						<svg
							viewBox="0 0 28 28"
							width="28"
							height="28"
							className="wn-cursor-svg"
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
			</div>

			<span
				className="text-text-muted/70 absolute bottom-3.5 left-4 text-[11px]
					font-medium tabular-nums"
			>
				v{version}
			</span>
		</div>
	);
}
