// Share visibility between the dock and its controls for this session.
// Only the selected views and width survive a restart.

import { preferences } from '@/lib/desktop-preferences';
import { create } from 'zustand';

/** The dock's views. New surfaces go here — everything the session produces
 *  hangs off this one sidebar, whatever the workspace mode. */
export type DockTab =
	| 'tools'
	| 'browser'
	| 'files'
	| 'changes'
	| 'artifacts'
	| 'jobs'
	| 'subagents';

export const DOCK_MIN_WIDTH = 260;
export const DOCK_MAX_WIDTH = 720;
export const DOCK_DEFAULT_WIDTH = 300;

const STORAGE_KEY = 'husk.dock.v1';

/** The file views — what `filesTab` remembers. */
export type FilesTab = 'changes' | 'artifacts';

type DockCounts = {
	changes: number;
	artifacts: number;
	jobs: number;
	subagents: number;
};
type DockAvailability = {
	webTab?: boolean;
	browserOpen: boolean;
	officeMode?: boolean;
};

export function availableDockTabs(
	counts: DockCounts,
	{ browserOpen, officeMode = false, webTab = false }: DockAvailability
): DockTab[] {
	const tabs: DockTab[] = [];
	if (browserOpen) tabs.push('files');
	if (!officeMode && counts.changes > 0) tabs.push('changes');
	if (counts.artifacts > 0) tabs.push('artifacts');
	if (counts.jobs > 0) tabs.push('jobs');
	if (counts.subagents > 0) tabs.push('subagents');
	if (webTab) tabs.push('browser');
	return tabs;
}

/** "tools" is the dock's launcher, never a visible tab: the home of an empty
 *  dock, and reachable from the tab bar's own button once any list has content —
 *  so a chosen "tools" stays put instead of yielding to the first list. */
export function resolveDockTab(
	tab: DockTab,
	counts: DockCounts,
	availability: DockAvailability = { browserOpen: tab === 'files' }
): DockTab {
	if (tab === 'tools') return tab;
	const tabs = availableDockTabs(counts, availability);
	return tabs.includes(tab)
		? tab
		: (tabs.find((t) => t !== 'browser') ?? 'tools');
}

interface Persisted {
	tab: DockTab;
	/** The file view to come back to when a detour (后台 / 子代理) is on screen.
	 *  Without it, leaving 后台 always landed on 改动, even for a reader who was
	 *  on 产物, and the dock pill's label jumped while 后台 was up. */
	filesTab: FilesTab;
	browserOpen: boolean;
	width: number;
}

interface DockState extends Persisted {
	// Only kept until the mounted browser claims the click. Never persist URLs.
	webRequest?: { root: string; id: number; url: string };
	openWeb: (root: string, id: number, url: string) => void;
	open: boolean;
	setOpen: (open: boolean) => void;
	toggle: () => void;
	setTab: (tab: DockTab) => void;
	closeBrowser: () => void;
	setWidth: (width: number) => void;
}

export function clampDockWidth(width: number): number {
	if (!Number.isFinite(width)) return DOCK_DEFAULT_WIDTH;
	return Math.min(DOCK_MAX_WIDTH, Math.max(DOCK_MIN_WIDTH, Math.round(width)));
}

function load(): Persisted {
	const fallback: Persisted = {
		tab: 'changes',
		filesTab: 'changes',
		browserOpen: false,
		width: DOCK_DEFAULT_WIDTH,
	};
	try {
		const raw = preferences.getItem(STORAGE_KEY);
		if (!raw) return fallback;
		const p = JSON.parse(raw) as Partial<Persisted>;
		const filesTab: FilesTab =
			p.filesTab === 'artifacts' ? 'artifacts' : 'changes';
		return {
			browserOpen:
				p.browserOpen === true || (p.browserOpen == null && p.tab === 'files'),
			tab:
				p.tab === 'tools' ||
				p.tab === 'files' ||
				p.tab === 'artifacts' ||
				p.tab === 'jobs' ||
				p.tab === 'subagents'
					? p.tab
					: 'changes',
			// A snapshot written before `filesTab` existed: the stored tab was the
			// file view whenever it still is one.
			filesTab:
				p.filesTab == null && (p.tab === 'artifacts' || p.tab === 'changes')
					? (p.tab as FilesTab)
					: filesTab,
			width: clampDockWidth(Number(p.width ?? DOCK_DEFAULT_WIDTH)),
		};
	} catch {
		return fallback;
	}
}

function save(s: Persisted, fields: (keyof Persisted)[]) {
	try {
		// Only the persisted slice — the setters must never leak into storage.
		preferences.setFields(
			STORAGE_KEY,
			{
				tab: s.tab === 'browser' ? s.filesTab : s.tab,
				filesTab: s.filesTab,
				browserOpen: s.browserOpen,
				width: s.width,
			},
			fields
		);
	} catch {
		// A blocked/full quota must not break the toggle.
	}
}

export const useDockStore = create<DockState>((set, get) => ({
	...load(),
	open: false,
	openWeb: (root, id, url) =>
		set({ webRequest: { root, id, url }, tab: 'browser', open: true }),
	setOpen: (open) => set(open ? { open } : { open, webRequest: undefined }),
	toggle: () => get().setOpen(!get().open),
	setTab: (tab) => {
		// 后台 and 子代理 are detours, not file views: neither ever becomes the one
		// the dock pill names or falls back to.
		const filesTab =
			tab === 'changes' || tab === 'artifacts' ? tab : get().filesTab;
		set({
			tab,
			filesTab,
			webRequest: tab === 'browser' ? get().webRequest : undefined,
			browserOpen: tab === 'files' || get().browserOpen,
		});
		const fields: (keyof Persisted)[] = ['tab'];
		if (tab === 'changes' || tab === 'artifacts') fields.push('filesTab');
		if (tab === 'files') fields.push('browserOpen');
		save(get(), fields);
	},
	closeBrowser: () => {
		const wasFiles = get().tab === 'files';
		set({
			browserOpen: false,
			tab: get().tab === 'files' ? 'tools' : get().tab,
		});
		save(get(), wasFiles ? ['browserOpen', 'tab'] : ['browserOpen']);
	},
	setWidth: (width) => {
		const w = clampDockWidth(width);
		set({ width: w });
		save(get(), ['width']);
	},
}));

preferences.onRefresh(STORAGE_KEY, () => {
	const saved = load();
	const { open, webRequest } = useDockStore.getState();
	useDockStore.setState(open || webRequest ? { width: saved.width } : saved);
});
