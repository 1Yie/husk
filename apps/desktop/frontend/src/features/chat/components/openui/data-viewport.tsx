import type { ReactNode } from 'react';
import * as ScrollArea from '@radix-ui/react-scroll-area';
import { ScrollBar } from '@/components/ui/scroll-area';

// Keep the drag handles visible while the data overflows, even on macOS
// with overlay scrollbars. Both axes stay inside the card's rounded shell.
export function DataViewport({ children }: { children: ReactNode }) {
	return (
		<ScrollArea.Root type="auto" className="hui-data-frame">
			<ScrollArea.Viewport
				className="hui-data-viewport"
				tabIndex={0}
				role="region"
				aria-label="表格数据"
			>
				{children}
			</ScrollArea.Viewport>
			<ScrollBar orientation="horizontal" className="mx-3" />
			<ScrollBar orientation="vertical" className="my-2" />
			<ScrollArea.Corner />
		</ScrollArea.Root>
	);
}
