import { Monitor, Moon, Sun } from '@keyline-icons/react';
import { cn } from '@/lib/utils';

export type ThemeMode = 'system' | 'light' | 'dark';

export const THEMES = [
	{ value: 'system', label: '跟随系统', Icon: Monitor },
	{ value: 'light', label: '浅色', Icon: Sun },
	{ value: 'dark', label: '深色', Icon: Moon },
] as const;

/** Literal zinc colours depict each theme independently of the current one. */
export function PreviewWindow({ dark }: { dark: boolean }) {
	return (
		<div
			className={cn(
				'flex h-full min-w-0 flex-1 p-2.5 pb-0',
				dark ? 'bg-zinc-800' : 'bg-zinc-100'
			)}
		>
			<div
				className={cn(
					'flex w-full overflow-hidden rounded-t-lg border border-b-0 shadow-sm',
					dark
						? 'border-zinc-600/50 bg-zinc-900'
						: 'border-zinc-300/70 bg-[#ffffff]'
				)}
			>
				<div
					className={cn(
						'flex w-[28%] flex-col gap-1.5 border-r p-2',
						dark ? 'border-zinc-700 bg-zinc-800' : 'border-zinc-200 bg-zinc-50'
					)}
				>
					<span
						className={cn(
							'mb-1 h-1 w-3/4 rounded-full',
							dark ? 'bg-zinc-500' : 'bg-zinc-300'
						)}
					/>
					<span
						className={cn(
							'h-1 w-full rounded-full',
							dark ? 'bg-zinc-600' : 'bg-zinc-200'
						)}
					/>
					<span
						className={cn(
							'h-1 w-2/3 rounded-full',
							dark ? 'bg-zinc-600' : 'bg-zinc-200'
						)}
					/>
				</div>
				<div className="flex min-w-0 flex-1 flex-col gap-2 p-2.5">
					<span
						className={cn(
							'h-1 w-1/2 rounded-full',
							dark ? 'bg-zinc-500' : 'bg-zinc-300'
						)}
					/>
					<span
						className={cn(
							'h-3 w-3/4 self-end rounded-md',
							dark ? 'bg-zinc-700' : 'bg-zinc-100'
						)}
					/>
					<div className="flex flex-col gap-1">
						<span
							className={cn(
								'h-1 w-full rounded-full',
								dark ? 'bg-zinc-700' : 'bg-zinc-200'
							)}
						/>
						<span
							className={cn(
								'h-1 w-2/3 rounded-full',
								dark ? 'bg-zinc-700' : 'bg-zinc-200'
							)}
						/>
					</div>
					<span
						className={cn(
							'mt-auto h-4 w-full rounded-md border',
							dark
								? 'border-zinc-700 bg-zinc-800'
								: 'border-zinc-200 bg-zinc-50'
						)}
					/>
				</div>
			</div>
		</div>
	);
}

export function ThemePreview({ mode }: { mode: ThemeMode }) {
	return (
		<div
			aria-hidden="true"
			className="border-hairline flex h-28 w-full overflow-hidden rounded-xl
				border"
		>
			{mode === 'system' ? (
				<>
					<PreviewWindow dark={false} />
					<PreviewWindow dark />
				</>
			) : (
				<PreviewWindow dark={mode === 'dark'} />
			)}
		</div>
	);
}
