import { GitFork } from '@keyline-icons/react';
import { PreviewWindow } from '../preview-window';
import styles from './orch-preview.module.css';

const ROLES = ['规划', '推理', '执行'] as const;

export function OrchPreview() {
	return (
		<PreviewWindow className="flex flex-col">
			{/* 1-to-3 routing canvas */}
			<div className="relative flex flex-1 flex-col items-center px-4 pt-5">
				{/* Router root node */}
				<div
					className={`${styles.node} flex h-10 w-36 items-center justify-center
						gap-2 rounded-[10px]`}
				>
					<GitFork className="size-3.5 text-[#8b7cf7]" strokeWidth={2} />
					<span className="text-text-primary text-[12px] font-medium">
						编排器
					</span>
				</div>

				{/* Orthogonal branch lines */}
				<svg
					viewBox="0 0 236 44"
					className="h-11 w-[236px] overflow-visible"
					fill="none"
				>
					<path
						d="M118 0 V18 H36 V44"
						className={styles.line}
						strokeWidth="1.5"
					/>
					<path d="M118 0 V44" className={styles.line} strokeWidth="1.5" />
					<path
						d="M118 0 V18 H200 V44"
						className={styles.line}
						strokeWidth="1.5"
					/>
					<path
						pathLength="1"
						d="M118 0 V18 H36 V44"
						className={`${styles.lineActive} ${styles.line1}`}
						strokeWidth="1.5"
					/>
					<path
						pathLength="1"
						d="M118 0 V44"
						className={`${styles.lineActive} ${styles.line2}`}
						strokeWidth="1.5"
					/>
					<path
						pathLength="1"
						d="M118 0 V18 H200 V44"
						className={`${styles.lineActive} ${styles.line3}`}
						strokeWidth="1.5"
					/>
				</svg>

				{/* Three role model targets */}
				<div className="grid w-full grid-cols-3 gap-2.5">
					{ROLES.map((role, idx) => {
						const n = idx + 1;
						return (
							<div
								key={role}
								className={`${styles.node} ${styles[`node${n}`]} flex h-16
								flex-col items-center justify-center gap-2 rounded-[10px] px-2`}
							>
								<span className={`${styles[`dot${n}`]} size-2 rounded-full`} />
								<span className="text-text-secondary text-[11px] font-medium">
									{role}
								</span>
							</div>
						);
					})}
				</div>
			</div>
		</PreviewWindow>
	);
}
