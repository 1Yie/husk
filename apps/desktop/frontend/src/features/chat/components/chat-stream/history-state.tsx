import { createContext, useContext, useState } from 'react';

// Keep only layout-affecting choices and image dimensions for this chat.
// Recycled steps do not retain markdown, decoded images or DOM subtrees.
export function createHistoryState() {
	return {
		toggles: new Map<string, boolean>(),
		activityStarts: new Map<string, number>(),
		images: new Map<string, { width: number; height: number }>(),
	};
}

export const StepHistory = createContext<{
	id: string;
	state: ReturnType<typeof createHistoryState>;
} | null>(null);
export const BlockIndex = createContext<number | null>(null);

export function useHistoryToggle(control: string | null, initial = false) {
	const step = useContext(StepHistory);
	const key = step && control != null ? `${step.id}:${control}` : null;
	const [open, setOpen] = useState(() =>
		key ? (step?.state.toggles.get(key) ?? initial) : initial
	);
	return [
		open,
		(next: boolean) => {
			if (key) step?.state.toggles.set(key, next);
			setOpen(next);
		},
	] as const;
}

// A block index is unique within an answer. Generic viewers used in other
// places (e.g. several inline tool diffs) keep their own local state.
export function useAnswerToggle(control: string) {
	const index = useContext(BlockIndex);
	return useHistoryToggle(index == null ? null : `block:${index}:${control}`);
}
