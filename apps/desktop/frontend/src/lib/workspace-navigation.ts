import { createContext, useContext } from 'react';
import type { WorkspaceFileTarget } from '@/features/workspace-files/lib/file-reference';

export interface WorkspaceNavigation {
	root: string;
	linked: string[];
	openFile: (target: WorkspaceFileTarget) => void;
	openWeb: (url: string) => void;
}

export const WorkspaceNavigationContext =
	createContext<WorkspaceNavigation | null>(null);
export const useWorkspaceNavigation = () =>
	useContext(WorkspaceNavigationContext);

// The office archive sits beside the chat page, outside its React subtree.
const officePreview = 'husk:preview-office-file';
export function previewOfficeFile(path: string) {
	window.dispatchEvent(new CustomEvent(officePreview, { detail: path }));
}
export function onOfficePreview(open: (path: string) => void) {
	const listener = (event: Event) =>
		open((event as CustomEvent<string>).detail);
	window.addEventListener(officePreview, listener);
	return () => window.removeEventListener(officePreview, listener);
}

export function webAddress(raw: string): string | undefined {
	if (!/^https?:\/\//i.test(raw)) return;
	try {
		const url = new URL(raw);
		if (!url.username && !url.password) return url.href;
	} catch {
		// Invalid links never go to the sidebar browser.
	}
}
