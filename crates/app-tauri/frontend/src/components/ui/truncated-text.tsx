// Text that truncates (single line or clamped multi-line), with the full text
// in a tooltip only when actually clipped.

import { useCallback, useRef, useState } from 'react';
import {
	Tooltip,
	TooltipContent,
	TooltipSimple,
	TooltipTrigger,
} from '@/components/ui/tooltip';

const WRAP_TOOLTIP_CLASS = `max-h-[min(20rem,var(--radix-tooltip-content-available-height))]
	max-w-[min(24rem,var(--radix-tooltip-content-available-width))]
	select-text overflow-y-auto overflow-x-hidden overscroll-contain
	whitespace-pre-wrap [overflow-wrap:anywhere]`;

/** Truncated text that reveals the full text in a tooltip ONLY when clipped.
 *  - Default (single line): checks `scrollWidth > clientWidth + 1`.
 *  - Multi-line (`lines`): checks `scrollHeight > clientHeight + 1`, keeps the
 *    trigger mounted across overflow changes, and re-checks on pointer enter
 *    so late font swaps never leave a stale measurement. */
export function TruncatedText({
	text,
	className,
	side = 'left',
	wrapTooltip = false,
	lines,
}: {
	text: string;
	className?: string;
	wrapTooltip?: boolean;
	side?: 'top' | 'right' | 'bottom' | 'left';
	/** Set for multi-line clamped boxes (e.g. `lines={3}` paired with `line-clamp-3`). */
	lines?: number;
}) {
	const [clipped, setClipped] = useState(false);
	const boxRef = useRef<HTMLElement | null>(null);
	const roRef = useRef<ResizeObserver | null>(null);
	const multiline = lines !== undefined;

	const check = useCallback(() => {
		const el = boxRef.current;
		if (!el) return;
		setClipped(
			multiline
				? el.scrollHeight > el.clientHeight + 1
				: el.scrollWidth > el.clientWidth + 1
		);
	}, [multiline]);

	// Keyed to `text`: a rename arrives through a config re-fetch and swaps the
	// string WITHOUT changing the box, which the observer below cannot see. A
	// changed ref identity makes React detach/reattach, re-running `check`.
	const measure = useCallback(
		(el: HTMLElement | null) => {
			roRef.current?.disconnect();
			roRef.current = null;
			boxRef.current = el;
			if (!el) return;
			check();
			if (typeof ResizeObserver === 'undefined') return;
			const ro = new ResizeObserver(check);
			ro.observe(el);
			roRef.current = ro;
		},
		[text, check]
	);

	if (multiline) {
		return (
			<Tooltip>
				<TooltipTrigger asChild>
					<div ref={measure} onPointerEnter={check} className={className}>
						{text}
					</div>
				</TooltipTrigger>
				{clipped && (
					<TooltipContent
						side={side}
						sideOffset={6}
						className="max-w-[24rem] p-2.5 select-text"
					>
						<div
							className="max-h-[min(20rem,var(--radix-tooltip-content-available-height))]
								overflow-x-hidden overflow-y-auto overscroll-contain text-left
								text-xs leading-relaxed break-words whitespace-pre-wrap
								select-text"
						>
							{text}
						</div>
					</TooltipContent>
				)}
			</Tooltip>
		);
	}

	const line = (
		<span ref={measure} onPointerEnter={check} className={className}>
			{text}
		</span>
	);
	if (!clipped) return line;
	return (
		<TooltipSimple
			content={text}
			side={side}
			className={wrapTooltip ? WRAP_TOOLTIP_CLASS : undefined}
		>
			{line}
		</TooltipSimple>
	);
}
