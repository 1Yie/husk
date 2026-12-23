import { Check } from '@keyline-icons/react';
import { PreviewWindow, PreviewBar, Pointer } from '../preview-window';
import styles from './cursor-preview.module.css';

export function CursorPreview() {
	return (
		<PreviewWindow>
			{/* Target 1: search / command field */}
			<div
				className={`${styles.search} mx-3.5 mt-3.5 flex h-9 items-center gap-2
					rounded-lg px-3`}
			>
				<PreviewBar
					className="size-2.5 shrink-0 rounded-full border border-current
						opacity-50"
				/>
				<div className="relative flex flex-1 items-center">
					<span
						className={`${styles.searchBar} h-2 w-24 rounded-full bg-[#8b7cf7]`}
					/>
					<span
						className={`${styles.searchCaret} ml-0.5 h-3.5 w-[1.5px]
							rounded-full bg-[#8b7cf7]`}
					/>
				</div>
			</div>

			{/* Target 2: setting switch row */}
			<div
				className={`${styles.row} mx-3.5 mt-3 flex h-12 items-center
					justify-between rounded-[10px] px-3`}
			>
				<div className="flex flex-col gap-1.5">
					<PreviewBar tone="mid" className="h-2 w-20 rounded-full" />
					<PreviewBar className="h-1.5 w-14 rounded-full" />
				</div>
				<div
					className={`${styles.toggleTrack} relative h-5 w-9 rounded-full p-0.5`}
				>
					<span
						className={`${styles.toggleKnob} block size-4 rounded-full bg-white
							shadow-xs`}
					/>
				</div>
			</div>

			{/* Target 3: action button */}
			<div className="mx-3.5 mt-3">
				<div
					className={`${styles.btn} relative flex h-9 w-full items-center
						justify-center rounded-lg`}
				>
					<span
						className={`${styles.btnLabel} h-1.5 w-12 rounded-full bg-current
							opacity-85`}
					/>
					<span
						className={`${styles.btnCheck} absolute inline-flex items-center
							justify-center`}
					>
						<Check className="size-4" strokeWidth={2.5} />
					</span>
				</div>
			</div>

			<Pointer motion={styles} />
		</PreviewWindow>
	);
}
