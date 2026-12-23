import { useEffect, useRef, useState } from 'react';

/** Detail body that mounts its children only after the row has been
 * opened once — the grid collapse is CSS-only (`0fr` + overflow-hidden),
 * so without this every collapsed row still paid a full DiffView /
 * DetailLines render at mount (hundreds of highlighted lines per
 * tool call — the actual ~50-160ms-per-turn mount cost). Once opened it
 * stays mounted so the collapse animation keeps working. */
export function RowDetail({
	open,
	children,
}: {
	open: boolean;
	children: React.ReactNode;
}) {
	const [everOpened, setEverOpened] = useState(open);
	useEffect(() => {
		if (open) setEverOpened(true);
	}, [open]);
	// Keep the row and its scroll anchor in layout. Only skip the expensive
	// output subtree after its first real measurement, never a guessed height.
	const body = useRef<HTMLDivElement>(null);
	useEffect(() => {
		const node = body.current;
		if (!everOpened || !node || typeof ResizeObserver === 'undefined') return;
		let frame = 0;
		const observer = new ResizeObserver(([entry]) => {
			const height = entry.contentRect.height;
			if (height <= 0) return;
			observer.disconnect();
			// Change containment outside ResizeObserver delivery. "auto" remembers
			// subsequent sizes when wrapping or output changes.
			frame = requestAnimationFrame(() => {
				node.style.containIntrinsicHeight = `auto ${height}px`;
				node.style.contentVisibility = 'auto';
			});
		});
		observer.observe(node);
		return () => {
			observer.disconnect();
			cancelAnimationFrame(frame);
		};
	}, [everOpened]);
	return (
		<div
			className="grid w-full transition-[grid-template-rows,opacity]
				duration-250 ease-out"
			style={{
				gridTemplateRows: open ? '1fr' : '0fr',
				opacity: open ? 1 : 0,
			}}
		>
			<div className="min-h-0 w-full overflow-hidden">
				<div ref={body} className="w-full pt-1 pb-1.5">
					{everOpened ? children : null}
				</div>
			</div>
		</div>
	);
}
