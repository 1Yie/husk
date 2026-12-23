import { GitFork } from '@keyline-icons/react';
import './cursor-preview.css';
import './orch-preview.css';

const ROLES = ['规划', '推理', '执行'] as const;

/** Calm miniature routing diagram for the Orchestrator highlight slide. */
export function OrchPreview({ version }: { version: string }) {
	return (
		<div
			aria-hidden="true"
			className="wn-cursor-stage relative flex h-full w-full items-center
				justify-center overflow-hidden select-none"
		>
			<div
				className="wn-window relative flex h-[214px] w-[268px] flex-col
					rounded-[14px]"
			>
				{/* Minimal header bar */}
				<div className="wn-divider flex h-8 items-center gap-1.5 border-b px-3">
					<span className="wn-bar-soft size-2 rounded-full" />
					<span className="wn-bar-soft size-2 rounded-full" />
					<span className="wn-bar-soft size-2 rounded-full" />
					<span className="wn-bar-soft ml-auto h-1.5 w-10 rounded-full" />
				</div>

				{/* 1-to-3 routing canvas */}
				<div className="relative flex flex-1 flex-col items-center px-4 pt-5">
					{/* Router root node */}
					<div
						className="wn-orch-node flex h-10 w-36 items-center justify-center
							gap-2 rounded-[10px]"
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
							className="wn-orch-line"
							strokeWidth="1.5"
						/>
						<path d="M118 0 V44" className="wn-orch-line" strokeWidth="1.5" />
						<path
							d="M118 0 V18 H200 V44"
							className="wn-orch-line"
							strokeWidth="1.5"
						/>
						<path
							pathLength="1"
							d="M118 0 V18 H36 V44"
							className="wn-orch-line-active wn-orch-line-1"
							strokeWidth="1.5"
						/>
						<path
							pathLength="1"
							d="M118 0 V44"
							className="wn-orch-line-active wn-orch-line-2"
							strokeWidth="1.5"
						/>
						<path
							pathLength="1"
							d="M118 0 V18 H200 V44"
							className="wn-orch-line-active wn-orch-line-3"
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
									className={`wn-orch-node wn-orch-node-${n} flex h-16 flex-col
									items-center justify-center gap-2 rounded-[10px] px-2`}
								>
									<span className={`wn-orch-dot-${n} size-2 rounded-full`} />
									<span className="text-text-secondary text-[11px] font-medium">
										{role}
									</span>
								</div>
							);
						})}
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
