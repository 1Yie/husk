import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import { useLayoutStore } from '@/app/layout/layout-store';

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

// Only explicit user actions open SSH. Restoring the sidebar never starts a connection.
export const useSshProjects = create<SshState>()(
	persist(
		(set) => ({
			projects: [],
			open: (project) => {
				set(({ projects }) => ({
					projects: [
						project,
						...projects.filter((p) => p.address !== project.address),
					],
					pending: { ...project },
				}));
				useLayoutStore.getState().setTerminalOpen(true);
			},
			remove: (address) =>
				set(({ projects }) => ({
					projects: projects.filter((p) => p.address !== address),
				})),
		}),
		{
			name: 'husk.ssh-projects.v1',
			partialize: ({ projects }) => ({ projects }),
		}
	)
);
