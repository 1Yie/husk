import { invoke } from './invoke';
import { listen } from '@tauri-apps/api/event';

export interface BrowserConfig {
	enabled: boolean;
	revision?: string;
	blockAgent?: boolean;
	disableCursor?: boolean;
	disableSmooth?: boolean;
	disableClickFeedback?: boolean;
}
export interface Target {
	root: string;
	id: number;
}
export type Tab = {
	key: string;
	url: string;
	title?: string;
	loading?: boolean;
	zoom?: number;
	document?: number;
	canGoBack?: boolean;
	canGoForward?: boolean;
};
export type Pages = {
	tabs: Tab[];
	active: string;
	version: number;
	activity?: { status: string; task: number };
};
/** Normalize workspace roots before comparing frontend props with backend
 *  canonical paths (trailing slashes and macOS `/private/var` or `/private/tmp`). */
export function sameWorkspaceRoot(a?: string, b?: string): boolean {
	if (!a || !b) return false;
	const norm = (p: string) =>
		p.replace(/\/+$/, '').replace(/^\/private(?=\/(?:var|tmp)(?:\/|$))/, '') ||
		'/';
	return norm(a) === norm(b);
}
export type Activity = Target & {
	tab?: string;
	title?: string;
	url?: string;
	loading?: boolean;
	request?: number;
	task?: number;
	pages?: Pages;
	open?: boolean;
	status?: string;
	settings?: boolean;
	enabled?: boolean;
};
export const browserSettings = (
	action: 'get' | 'save' | 'clearLegacy',
	config?: BrowserConfig
) =>
	invoke<{ config: BrowserConfig; legacy?: boolean }>('browser_settings', {
		action,
		config,
	});
export const control = <T = void>(
	target: Target,
	action: string,
	args: unknown = {}
) => invoke<T>('browser_control', { ...target, action, args });
export function onBrowserEvent(fn: (event: Activity) => void) {
	let stopped = false;
	const off = listen<Activity>('browser-activity', ({ payload }) => {
		if (!stopped) fn(payload);
	}).catch(() => undefined);
	return () => {
		stopped = true;
		void off.then((dispose) => dispose?.());
	};
}
