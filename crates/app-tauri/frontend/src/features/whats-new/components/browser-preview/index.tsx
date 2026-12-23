import { Check, Globe } from '@keyline-icons/react';
import { PreviewWindow, PreviewBar, Pointer } from '../preview-window';
import styles from './browser-preview.module.css';

export function BrowserPreview() {
	return (
		<PreviewWindow
			header={
				<>
					<div
						className={`${styles.url} flex h-6 min-w-0 flex-1 items-center
						gap-1.5 rounded-md px-2`}
					>
						<Globe className="text-text-muted size-3 shrink-0" />
						<PreviewBar tone="mid" className="h-1.5 w-20 rounded-full" />
					</div>
					<span
						className={`${styles.progress} absolute right-0 bottom-[-1px] left-0
						h-[2px]`}
					/>
				</>
			}
		>
			{/* Automated 3-step pipeline rows */}
			<div className="relative flex flex-col gap-2.5 px-3.5 pt-4">
				{[1, 2, 3].map((step) => (
					<div key={step} className="relative">
						<div
							className={`${styles.step} ${styles[`step${step}`]} flex h-10
							items-center justify-between rounded-[10px] px-3`}
						>
							<div className="flex items-center gap-2.5">
								<span
									className={`${styles[`dot${step}`]} flex size-4 items-center
									justify-center rounded-full text-white`}
								>
									<Check
										className={`${styles[`check${step}`]} size-2.5`}
										strokeWidth={3}
									/>
								</span>
								<PreviewBar
									tone="mid"
									className={`h-2 rounded-full ${
										step === 1 ? 'w-24' : step === 2 ? 'w-20' : 'w-28'
									}`}
								/>
							</div>
							<PreviewBar className="h-1.5 w-6 rounded-full" />
						</div>
						{step < 3 && (
							<PreviewBar
								className="absolute top-10 left-[19px] h-2.5 w-[1.5px]"
							/>
						)}
					</div>
				))}
			</div>

			<Pointer motion={styles} />
		</PreviewWindow>
	);
}
