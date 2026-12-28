import { create } from 'zustand';
import { useLayoutStore } from '@/app/layout/layout-store';
import { preferences } from '@/lib/desktop-preferences';

const STORAGE_KEY = 'husk.ssh-projects.v1';

export interface SshProject {
	address: string;
	name: string;
}
interface SshState {
	projects: SshProject[];
	pending?: SshProject;
	open: (project: SshProject) => void;
	remove: (address: string) => void;
}

// Read only the project list from the original Zustand storage format.
// A pending connection belongs solely to the window that requested it.
function load(raw: string | null): SshProject[] {
	try {
		const projects = JSON.parse(raw ?? '{}')?.state?.projects;
		if (Array.isArray(projects)) {
			return projects.filter(
				(p) => typeof p?.address === 'string' && typeof p?.name === 'string'
			);
		}
	} catch {
		// Ignore malformed snapshots.
	}
	return [];
}

function read() {
	try {
		return load(preferences.getItem(STORAGE_KEY));
	} catch {
		return [];
	}
}

function edit(address: string, project?: SshProject) {
	function apply(previous: SshProject[]) {
		const rest = previous.filter((p) => p.address !== address);
		return project ? [project, ...rest] : rest;
	}
	const serialize = (projects: SshProject[]) =>
		JSON.stringify({ state: { projects }, version: 0 });
	const projects = apply(useSshProjects.getState().projects);
	useSshProjects.setState(
		project ? { projects, pending: { ...project } } : { projects }
	);
	try {
		preferences.setItem(
			STORAGE_KEY,
			serialize(projects),
			new Map([[address, (raw) => serialize(apply(load(raw)))]])
		);
	} catch {
		// A blocked browser store must not prevent an explicit connection.
	}
}

export const useSshProjects = create<SshState>(() => ({
	projects: read(),
	open: (project) => {
		edit(project.address, project);
		useLayoutStore.getState().setTerminalOpen(true);
	},
	remove: (address) => edit(address),
}));

preferences.onRefresh(STORAGE_KEY, () =>
	useSshProjects.setState({ projects: read() })
);
