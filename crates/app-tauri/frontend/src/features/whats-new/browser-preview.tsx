import { Check, Globe } from '@keyline-icons/react';
import './cursor-preview.css';
import './browser-preview.css';

/** Calm miniature built-in browser mockup demonstrating automated pipeline
 *  execution with Husk's exact virtual cursor (`cursor.js`). */
export function BrowserPreview({ version }: { version: string }) {
	return (
		<div
			aria-hidden="true"
			className="wn-cursor-stage relative flex h-full w-full items-center
				justify-center overflow-hidden select-none"
		>
			<div className="wn-window relative h-[214px] w-[268px] rounded-[14px]">
				{/* Browser address bar chrome */}
				<div
					className="wn-divider relative flex h-10 items-center gap-2 border-b
						px-3"
				>
					<div className="flex shrink-0 items-center gap-1.5">
						<span className="wn-bar-soft size-2 rounded-full" />
						<span className="wn-bar-soft size-2 rounded-full" />
						<span className="wn-bar-soft size-2 rounded-full" />
					</div>
					<div
						className="wn-browser-url flex h-6 min-w-0 flex-1 items-center
							gap-1.5 rounded-md px-2"
					>
						<Globe className="text-text-muted size-3 shrink-0" />
						<span className="wn-bar-mid h-1.5 w-20 rounded-full" />
					</div>
					<span
						className="wn-browser-progress absolute right-0 bottom-[-1px] left-0
							h-[2px]"
					/>
				</div>

				{/* Automated 3-step pipeline rows */}
				<div className="relative flex flex-col gap-2.5 px-3.5 pt-4">
					{[1, 2, 3].map((step) => (
						<div key={step} className="relative">
							<div
								className={`wn-browser-step wn-browser-step-${step} flex h-10
								items-center justify-between rounded-[10px] px-3`}
							>
								<div className="flex items-center gap-2.5">
									<span
										className={`wn-browser-dot-${step} flex size-4 items-center
										justify-center rounded-full text-white`}
									>
										<Check
											className={`wn-browser-check-${step} size-2.5`}
											strokeWidth={3}
										/>
									</span>
									<span
										className={`wn-bar-mid h-2 rounded-full ${
											step === 1 ? 'w-24' : step === 2 ? 'w-20' : 'w-28'
										}`}
									/>
								</div>
								<span className="wn-bar-soft h-1.5 w-6 rounded-full" />
							</div>
							{step < 3 && (
								<span
									className="wn-bar-soft absolute top-10 left-[19px] h-2.5
										w-[1.5px]"
								/>
							)}
						</div>
					))}
				</div>

				{/* Husk's exact virtual cursor (`cursor.js`) */}
				<div className="wn-browser-cursor">
					<div className="wn-browser-cursor-wave" />
					<div className="wn-browser-cursor-arrow">
						<svg
							viewBox="0 0 28 28"
							width="28"
							height="28"
							className="wn-browser-cursor-svg"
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
