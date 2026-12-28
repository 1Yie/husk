import { Minus, Square, X } from '@keyline-icons/react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Button } from '@/components/ui/button';
import { isMac } from '@/lib/platform';
import { cn } from '@/lib/utils';

const win = getCurrentWindow();

interface WindowControlsProps {
	/**
	 * Whether to render the maximize/restore button. The settings window is
	 * created with `.maximizable(false)`, so the button would be dead there —
	 * pass `maximize={false}` to hide it.
	 */
	maximize?: boolean;
	className?: string;
}

/**
 * Windows-style minimize / maximize / close controls for frameless windows.
 * On macOS the native traffic lights are used, so nothing renders.
 */
export function WindowControls({
	maximize = true,
	className,
}: WindowControlsProps) {
	if (isMac) return null;
	return (
		<div
			data-nodrag
			data-tauri-drag-region="false"
			className={cn('flex shrink-0 items-center gap-0.5', className)}
		>
			<WinButton
				label="最小化"
				onClick={() =>
					void win.minimize().catch((e) => console.error('minimize:', e))
				}
			>
				<Minus className="size-[18px]" aria-hidden="true" />
			</WinButton>
			{maximize && (
				<WinButton
					label="最大化"
					onClick={() =>
						void win
							.toggleMaximize()
							.catch((e) => console.error('maximize:', e))
					}
				>
					<Square className="size-[14px]" aria-hidden="true" />
				</WinButton>
			)}
			<WinButton
				label="关闭窗口"
				danger
				onClick={() =>
					void win.close().catch((e) => console.error('close:', e))
				}
			>
				<X className="size-[20px]" aria-hidden="true" />
			</WinButton>
		</div>
	);
}

function WinButton({
	label,
	children,
	onClick,
	danger,
}: {
	label: string;
	children: React.ReactNode;
	onClick: () => void;
	danger?: boolean;
}) {
	return (
		<Button
			variant="ghost"
			size="icon-sm"
			aria-label={label}
			onClick={onClick}
			className={cn(
				'text-neutral-500',
				danger
					? 'hover:bg-red-500 hover:text-zinc-50'
					: `hover:bg-[color-mix(in_srgb,var(--husk-n200)_80%,transparent)]
						hover:text-neutral-900`
			)}
		>
			{children}
		</Button>
	);
}
