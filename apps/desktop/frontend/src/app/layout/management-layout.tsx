import { useLayoutEffect, useRef, type ReactNode } from 'react';
import { ArrowLeft } from '@keyline-icons/react';
import { SidebarScroll } from '@/components/sidebar-scroll';
import { WindowControls } from '@/components/window-controls';
import { framedShell, isMac } from '@/lib/platform';
import { FOCUS_RING } from '@/lib/theme';
import { cn } from '@/lib/utils';

export function ManagementLayout<T extends string>({
	title,
	heading,
	navLabel,
	navItems,
	tab,
	setTab,
	onClose,
	contentKey,
	contentClassName,
	children,
}: {
	title: string;
	heading: string;
	navLabel?: string;
	navItems: readonly { key: T; label: string; icon: ReactNode }[];
	tab: T;
	setTab: (key: T) => void;
	onClose: () => void;
	/** Remounts and resets the scroll container when switching subviews inside a tab. */
	contentKey?: string;
	contentClassName?: string;
	children: ReactNode;
}) {
	const resolvedKey = contentKey ?? tab;
	const scrollRef = useRef<HTMLDivElement>(null);
	useLayoutEffect(() => {
		if (scrollRef.current) scrollRef.current.scrollTop = 0;
	}, [resolvedKey]);
	return (
		<div
			className={cn(
				`settings-layout relative flex h-full w-full overflow-hidden
				select-none`,
				framedShell ? 'main-workspace-frame bg-panel' : 'bg-white'
			)}
		>
			<div
				data-tauri-drag-region="deep"
				className="absolute top-0 right-0 left-[240px] z-30 flex h-9
					items-center justify-end px-3 select-none"
			>
				<WindowControls />
			</div>

			<aside
				data-tauri-drag-region="deep"
				className={cn(
					'flex h-full w-[240px] flex-none flex-col justify-between select-none',
					framedShell ? 'bg-transparent' : 'border-hairline bg-panel border-r'
				)}
			>
				<div className="flex min-h-0 flex-1 flex-col">
					<div
						data-tauri-drag-region="deep"
						className={cn(
							`flex h-9 flex-none cursor-default items-center gap-2 px-3
							select-none`,
							framedShell ? 'bg-transparent' : 'bg-panel'
						)}
					>
						{isMac && <div className="w-[68px] shrink-0" />}
						<span
							className="text-[12px] font-semibold tracking-tight
								text-neutral-700"
						>
							{title}
						</span>
					</div>

					<div className="flex flex-none flex-col px-3 pt-3">
						<button
							type="button"
							onClick={onClose}
							className={cn(
								`flex h-8 cursor-pointer items-center gap-2 rounded-lg px-2
								text-[13px] font-medium text-neutral-500 transition-colors
								hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
								hover:text-neutral-800`,
								FOCUS_RING
							)}
						>
							<ArrowLeft className="h-4 w-4 shrink-0" />
							返回工作区
						</button>
					</div>

					<SidebarScroll
						data-tauri-drag-region="false"
						className="min-h-0 flex-1 overflow-y-auto px-3 pt-3 pb-3"
					>
						<div className="flex flex-col gap-1">
							{navLabel && (
								<span
									className="px-3 pb-1 text-[11px] font-medium tracking-wide
										text-neutral-500"
								>
									{navLabel}
								</span>
							)}
							{navItems.map((item) => (
								<button
									key={item.key}
									type="button"
									aria-current={tab === item.key ? 'page' : undefined}
									onClick={() => setTab(item.key)}
									className={cn(
										`flex h-9 w-full cursor-pointer items-center gap-2.5
										rounded-lg px-3 text-[13px] transition-colors`,
										FOCUS_RING,
										tab === item.key
											? `bg-[color-mix(in_srgb,var(--husk-black)_6%,transparent)]
												text-neutral-900`
											: `font-normal text-neutral-600
												hover:bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
												hover:text-neutral-900`
									)}
								>
									{item.icon}
									<span>{item.label}</span>
								</button>
							))}
						</div>
					</SidebarScroll>
				</div>
			</aside>

			<div
				className={cn(
					'relative min-h-0 min-w-0 flex-1 overflow-hidden bg-white',
					framedShell && 'border-hairline m-2 rounded-lg border'
				)}
			>
				<div
					key={resolvedKey}
					ref={scrollRef}
					data-management-content
					className="no-scrollbar h-full overflow-y-auto"
				>
					<div
						className={cn(
							'mx-auto w-full max-w-3xl px-6 py-8 pb-16 sm:px-10',
							contentClassName
						)}
					>
						<h1
							className="mb-6 text-xl font-semibold tracking-tight
								text-neutral-900"
						>
							{heading}
						</h1>

						{children}
					</div>
				</div>
			</div>
		</div>
	);
}
