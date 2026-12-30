import { memo, type ReactNode } from 'react';
import { ToolChips, type ToolChipRow } from '../tool-chips';
import { useHistoryToggle } from './history-state';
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

// Group rows for layout containment in WebKit. All groups render together.
const LAYOUT_GROUP_SIZE = 32;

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
	const groups: ReactNode[][] = [];
	for (const [index, entry] of entries.entries()) {
		const group = Math.floor(index / LAYOUT_GROUP_SIZE);
		(groups[group] ??= []).push(
			'type' in entry ? (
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
	return groups.map((rows, index) => (
		<div
			key={index}
			style={{ contain: 'layout' }}
			className="flex min-w-0 flex-col gap-1"
		>
			{rows}
		</div>
	));
}
