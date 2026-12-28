import * as React from 'react';
import { ChevronsUpDown } from '@keyline-icons/react';
import { cn } from '@/lib/utils';
import { FOCUS_RING, INPUT_FRAME } from '@/lib/theme';
import { groupOptions } from '@/lib/group-options';
import { TruncatedText } from '@/components/ui/truncated-text';
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuLabel,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';

export interface SelectOption {
	value: string;
	label: React.ReactNode;
	/** Muted trailing text after the label, e.g. "— 不使用额外推理". */
	description?: React.ReactNode;
	/** Section heading — options sharing a group render together under it,
	 *  in first-seen order; ungrouped options stay on top. */
	group?: string;
}

export interface SelectProps {
	value: string;
	onChange: (value: string) => void;
	options: SelectOption[];
	placeholder?: string;
	/** Node rendered before the label inside the trigger (e.g. the "Aa" badge). */
	prefix?: React.ReactNode;
	triggerClassName?: string;
	contentClassName?: string;
	ariaLabel?: string;
	restoreKeyboardFocus?: boolean;
	disabled?: boolean;
	id?: string;
}

/** Shared modeless Select control. Backed by DropdownMenu (modal={false}) so
 *  opening a list never scroll-locks the document body via RemoveScroll. */
export function Select({
	value,
	onChange,
	options,
	placeholder = '请选择',
	prefix,
	triggerClassName,
	contentClassName,
	ariaLabel,
	restoreKeyboardFocus,
	disabled,
	id,
}: SelectProps) {
	const trigger = React.useRef<HTMLButtonElement>(null);
	const keyboardClose = React.useRef(false);
	const current = options.find((o) => o.value === value);
	const sections = React.useMemo(
		() => groupOptions(options, (o) => o.group),
		[options]
	);
	return (
		<DropdownMenu>
			<DropdownMenuTrigger asChild>
				<button
					type="button"
					id={id}
					ref={trigger}
					aria-label={ariaLabel}
					disabled={disabled}
					className={cn(
						`flex h-8 max-w-full min-w-44 cursor-pointer items-center
						justify-between gap-2 px-3 text-xs whitespace-nowrap
						text-neutral-800 transition-[color,box-shadow,border-color]
						select-none disabled:pointer-events-none disabled:opacity-50
						data-[state=open]:border-neutral-400 data-[state=open]:ring-[3px]
						data-[state=open]:ring-[color-mix(in_srgb,var(--husk-n950)_12%,transparent)]`,
						INPUT_FRAME,
						FOCUS_RING,
						triggerClassName
					)}
				>
					<span className="flex min-w-0 items-center gap-2">
						{prefix}
						<span className="truncate">{current?.label ?? placeholder}</span>
					</span>
					<ChevronsUpDown
						className="h-3.5 w-3.5 shrink-0 opacity-50"
						aria-hidden="true"
					/>
				</button>
			</DropdownMenuTrigger>
			<DropdownMenuContent
				onKeyDownCapture={(event) => {
					keyboardClose.current = ['Enter', ' ', 'Escape'].includes(event.key);
				}}
				onInteractOutside={() => {
					keyboardClose.current = false;
				}}
				onCloseAutoFocus={() => {
					if (restoreKeyboardFocus && keyboardClose.current)
						trigger.current?.focus({ preventScroll: true });
					keyboardClose.current = false;
				}}
				align="end"
				className={cn(
					`max-w-[min(24rem,calc(100vw-2rem))]
					min-w-[var(--radix-dropdown-menu-trigger-width)]`,
					contentClassName
				)}
			>
				<div
					className="max-h-[min(24rem,calc(var(--radix-dropdown-menu-content-available-height)-0.5rem))]
						overflow-x-hidden overflow-y-auto overscroll-contain"
				>
					<DropdownMenuRadioGroup value={value} onValueChange={onChange}>
						{sections.map((section, i) => (
							<React.Fragment key={section.group ?? ''}>
								{i > 0 && <DropdownMenuSeparator />}
								{section.group && (
									<DropdownMenuLabel
										className="truncate text-[11px] font-medium
											text-neutral-700"
									>
										{section.group}
									</DropdownMenuLabel>
								)}
								{section.items.map((o) => (
									<DropdownMenuRadioItem
										key={o.value}
										value={o.value}
										className="cursor-pointer py-2 text-xs"
									>
										<span className="flex min-w-0 flex-1 items-baseline">
											{typeof o.label === 'string' ? (
												<TruncatedText
													text={o.label}
													className="min-w-0 shrink truncate font-medium
														text-neutral-900"
												/>
											) : (
												<span
													className="min-w-0 shrink truncate font-medium
														text-neutral-900"
												>
													{o.label}
												</span>
											)}
											{o.description && (
												<span
													className="ml-2 min-w-0 shrink-[2] truncate text-xs
														text-neutral-500"
												>
													— {o.description}
												</span>
											)}
										</span>
									</DropdownMenuRadioItem>
								))}
							</React.Fragment>
						))}
					</DropdownMenuRadioGroup>
				</div>
			</DropdownMenuContent>
		</DropdownMenu>
	);
}
