import { memo, useContext, useState, type ReactNode } from 'react';
import { ToolChips, type ToolChipRow } from '../tool-chips';
import { StepHistory, useHistoryToggle } from './history-state';
import { MemoStreamdown } from './markdown-stream';
import { ThinkingBlock } from './turn-blocks';

type Thought = {
	type: 'thinking';
	text: string;
	done: boolean;
	startedAt?: number;
	/** Persisted block span (ms) for the settled row on replay. */
	elapsedMs?: number;
};

export type ActivityPhase =
	| Thought
	| {
			type: 'tools';
			rows: ToolChipRow[];
			startedAt?: number;
			/** Latest result, used if the turn ended right on the tools. */
			endedAt?: number;
			/** The first following non-tool item ends the phase, including
			 * model wait time after the last dispatch. */
			phaseEnd?: number;
	  };

// Keep a whole nested call tree with its top-level row. Pending actions
// must remain reachable even when an old page has never been revealed.
function active(row: ToolChipRow): boolean {
	return (
		row.status === 'running' ||
		row.status === 'queued' ||
		row.waiting != null ||
		!!(row.approval && !row.approval.resolved) ||
		!!row.children?.some(active)
	);
}

const ActivityThought = memo(function ActivityThought({
	thought,
	index,
}: {
	thought: Thought;
	index: number;
}) {
	const [open, setOpen] = useHistoryToggle(`thought:${index}`);
	return (
		<ThinkingBlock {...thought} nested open={open} onOpenChange={setOpen} />
	);
});

// Each row owns its disclosure state and prose renderer. A changed sibling
// in the same tools phase must not invalidate the completed rows.
const ActivityTool = memo(function ActivityTool({
	row,
	scope,
	workspaceRoot,
	animating,
}: {
	row: ToolChipRow;
	scope: string;
	workspaceRoot?: string;
	animating: boolean;
}) {
	return (
		<ToolChips
			sessionKey={scope}
			workspaceRoot={workspaceRoot}
			rows={[row]}
			renderProse={(text) => (
				<MemoStreamdown surface="tool" text={text} animating={animating} />
			)}
		/>
	);
});

const PAGE_SIZE = 32;

/** Mounted by the disclosure, so closing it keeps Radix's exit animation.
 * Count individual tools, since a single uninterrupted phase can be huge.
 * Freeze the first visible index while reading: incoming calls append below
 * the reader instead of displacing an expanded row at the top. */
export function ActivityList({
	phases,
	scope,
	workspaceRoot,
	animating,
}: {
	phases: ActivityPhase[];
	scope: string;
	workspaceRoot?: string;
	animating: boolean;
}) {
	const entries: (Thought | ToolChipRow)[] = [];
	for (const phase of phases) {
		if (phase.type === 'thinking') entries.push(phase);
		else for (const row of phase.rows) entries.push(row);
	}
	const tail = phases.at(-1);
	const liveFrom =
		animating && tail?.type === 'tools'
			? entries.length - tail.rows.length
			: entries.length;
	const history = useContext(StepHistory);
	const latest = Math.max(0, entries.length - PAGE_SIZE);
	const [start, setStart] = useState(
		() => (history && history.state.activityStarts.get(history.id)) ?? latest
	);
	const first = Math.min(start, latest);
	const hidden: number[] = [];
	const pages: ReactNode[][] = [];
	for (const [index, entry] of entries.entries()) {
		const thought = 'type' in entry;
		if (index < first && (thought ? entry.done : !active(entry))) {
			hidden.push(index);
			continue;
		}
		// Absolute page boundaries keep existing rows mounted on both
		// prepend and append. Contain layout within each page so growing
		// text doesn't force WebKit to size every disclosed row again.
		const page = Math.floor(index / PAGE_SIZE);
		(pages[page] ??= []).push(
			thought ? (
				<ActivityThought key={index} thought={entry} index={index} />
			) : (
				<ActivityTool
					key={entry.id}
					row={entry}
					scope={scope}
					workspaceRoot={workspaceRoot}
					animating={index >= liveFrom}
				/>
			)
		);
	}
	const showEarlier = () => {
		const next = hidden.at(-PAGE_SIZE) ?? 0;
		if (history) history.state.activityStarts.set(history.id, next);
		setStart(next);
	};
	return (
		<>
			{hidden.length > 0 && (
				<button
					type="button"
					className="w-fit cursor-pointer rounded-md px-2 py-1 text-xs
						text-neutral-600 hover:bg-neutral-100 hover:text-neutral-800"
					onClick={showEarlier}
				>
					查看更早的记录（剩余 {hidden.length} 条）
				</button>
			)}
			{pages.map((rows, index) => (
				<div
					key={index}
					style={{ contain: 'layout' }}
					className="flex min-w-0 flex-col gap-1"
				>
					{rows}
				</div>
			))}
		</>
	);
}
