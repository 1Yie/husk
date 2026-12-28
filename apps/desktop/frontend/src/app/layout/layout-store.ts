import { preferences } from '@/lib/desktop-preferences';
import { create } from 'zustand';

const STORAGE_KEY = 'husk.layout.v1';

export type ActivityPlacement = 'composer' | 'sidebar';

interface SavedLayout {
	sidebarOpen: boolean;
	activityPlacement: ActivityPlacement;
	activityTodos: boolean;
	activityJobs: boolean;
}

const defaults: SavedLayout = {
	sidebarOpen: true,
	activityPlacement: 'sidebar',
	activityTodos: true,
	activityJobs: true,
};

function loadLayout(): SavedLayout {
	try {
		const saved = JSON.parse(preferences.getItem(STORAGE_KEY) ?? '{}');
		return {
			sidebarOpen: saved.sidebarOpen !== false,
			activityPlacement:
				saved.activityPlacement === 'composer' ? 'composer' : 'sidebar',
			activityTodos: saved.activityTodos !== false,
			activityJobs: saved.activityJobs !== false,
		};
	} catch {
		return defaults;
	}
}

function saveLayout(
	{ sidebarOpen, activityPlacement, activityTodos, activityJobs }: SavedLayout,
	fields: string[]
) {
	try {
		preferences.setFields(
			STORAGE_KEY,
			{
				sidebarOpen,
				activityPlacement,
				activityTodos,
				activityJobs,
			},
			fields
		);
	} catch {
		/* optional preference */
	}
}

interface LayoutState extends SavedLayout {
	setActivity: (patch: Partial<Omit<SavedLayout, 'sidebarOpen'>>) => void;
	terminalOpen: boolean;
	setSidebarOpen: (open: boolean) => void;
	toggleSidebar: () => void;
	setTerminalOpen: (open: boolean) => void;
	toggleTerminal: () => void;
}

export const useLayoutStore = create<LayoutState>((set, get) => ({
	...loadLayout(),
	// Opening a shell is a user action, not a persisted startup side effect.
	terminalOpen: false,
	setSidebarOpen: (sidebarOpen) => {
		set({ sidebarOpen });
		saveLayout(get(), ['sidebarOpen']);
	},
	setActivity: (patch) => {
		set(patch);
		saveLayout(get(), Object.keys(patch));
	},
	toggleSidebar: () => get().setSidebarOpen(!get().sidebarOpen),
	setTerminalOpen: (terminalOpen) => set({ terminalOpen }),
	toggleTerminal: () => set({ terminalOpen: !get().terminalOpen }),
}));

preferences.onRefresh(STORAGE_KEY, () => useLayoutStore.setState(loadLayout()));
