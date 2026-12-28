// Session-scoped inbox. Pending prompts, turn failures and background
// failures have independent lifetimes. Only the inbox holds private details.
import { useLayoutEffect, useSyncExternalStore } from 'react';
import { toast } from '@/lib/toast';
import type { AgentEventEnvelope, AgentState, UiEvent } from '@/types';
import {
	isAppInFront,
	onAppFront,
	sendDesktopNotification,
} from '@/lib/desktop-notify';
import { playCue } from '@/lib/notification-sound';
import { jobTone } from '@/lib/bg-jobs';
import type { BgJob } from '@/features/chat/hooks/stream-view';

/** `turn` — a turn ended on its own. `attention` — the agent is blocked on
 *  the user. `error` — it gave up. Drives the status icon and colour. */
export type NotificationKind = 'turn' | 'attention' | 'error';

export interface AppNotification extends NotificationInput {
	id: number;
	ts: number;
	read: boolean;
	sessionTitle?: string;
}

export interface NotificationInput {
	background?: boolean;
	kind: NotificationKind;
	title: string;
	body?: string;
	root?: string;
	session?: number;
}

const MAX_ITEMS = 50;

let items: AppNotification[] = [];
let nextId = 1;
/** Sidebar title lookup for in-app rows and transient feedback only. */
let titles: ReadonlyMap<string, string> = new Map();
const listeners = new Set<() => void>();

function emit() {
	for (const fn of listeners) fn();
}

/** Session identity — the row key, and the target of "this conversation is
 *  read now". A row with no session (none today) keys on the empty one. */
function target(n: { root?: string; session?: number }) {
	return `${n.root ?? ''}:${n.session ?? 0}`;
}

const dismissals = new Map<number, () => void>();

function replaceItems(next: AppNotification[]) {
	const live = new Set(next.filter((n) => !n.read).map((n) => n.id));
	for (const [id, dismiss] of dismissals) {
		if (live.has(id)) continue;
		dismissals.delete(id);
		dismiss();
	}
	items = next;
	emit();
}

export function removeNotification(id: number) {
	replaceItems(items.filter((n) => n.id !== id));
}

export function notify(input: NotificationInput): AppNotification {
	const key = target(input);
	const n: AppNotification = {
		id: nextId++,
		ts: Date.now(),
		read: false,
		sessionTitle: titles.get(key),
		...input,
	};
	const next = [
		n,
		...items.filter((old) => {
			if (target(old) !== key) return true;
			if (old.kind === 'turn') return false;
			if (old.kind === 'attention') return input.kind !== 'attention';
			return input.kind !== 'error' || old.background !== input.background;
		}),
	];
	// Keep outstanding requests and unread errors ahead of routine completions.
	if (next.length > MAX_ITEMS) {
		const priority = (row: AppNotification): number =>
			row.kind === 'attention'
				? 3
				: row.read
					? 0
					: row.kind === 'error'
						? 2
						: 1;
		const priorities = next.map(priority);
		next.splice(priorities.lastIndexOf(Math.min(...priorities)), 1);
	}
	replaceItems(next);
	return n;
}

export function markRead(id: number) {
	if (!items.some((n) => n.id === id && !n.read)) return;
	replaceItems(items.map((n) => (n.id === id ? { ...n, read: true } : n)));
}

export function markAllRead() {
	if (!items.some((n) => !n.read)) return;
	replaceItems(items.map((n) => ({ ...n, read: true })));
}

/** Opening a conversation reads everything it raised — the badge counts what
 *  the user has not looked at, and the conversation IS the thing. */
export function markSessionRead(root: string, session: number) {
	const key = target({ root, session });
	if (!items.some((n) => !n.read && target(n) === key)) return;
	replaceItems(
		items.map((n) => (!n.read && target(n) === key ? { ...n, read: true } : n))
	);
}

/** The session moved on from what it was blocked on — its prompt row asks
 *  for something nobody needs to give any more, so it goes, read or not. */
function dismissAttention(root: string, session: number) {
	const key = target({ root, session });
	if (!items.some((n) => n.kind === 'attention' && target(n) === key)) return;
	replaceItems(
		items.filter((n) => !(n.kind === 'attention' && target(n) === key))
	);
}

export function clearAll() {
	if (items.length === 0) return;
	replaceItems([]);
}

function subscribe(fn: () => void) {
	listeners.add(fn);
	return () => listeners.delete(fn);
}

export function useNotifications() {
	return useSyncExternalStore(
		subscribe,
		() => items,
		() => items
	);
}

export function useUnreadCount() {
	const list = useNotifications();
	return list.reduce((n, i) => n + (i.read ? 0 : 1), 0);
}

/** The list outside React — tests and callbacks that run after a render. */
export function notificationsNow(): readonly AppNotification[] {
	return items;
}

/** Feed the session names — called by the app shell whenever its project
 *  list changes. A no-op when nothing was renamed, added or removed. */
export function setSessionTitles(
	projects: readonly {
		root: string;
		sessions: readonly { id: number; title: string }[];
	}[],
	partial = false
) {
	// A sidebar page is not an exhaustive catalog. Retain names already learned
	// from other pages so a poll cannot erase a notification's known title.
	const next = partial ? new Map(titles) : new Map<string, string>();
	for (const p of projects) {
		for (const s of p.sessions)
			next.set(target({ root: p.root, session: s.id }), s.title);
	}
	if (
		next.size === titles.size &&
		[...next].every(([k, v]) => titles.get(k) === v)
	)
		return;
	titles = next;
	// Fill a late title once. A rename should not rewrite previous notifications.
	items = items.map((n) =>
		!n.sessionTitle && titles.get(target(n))
			? { ...n, sessionTitle: titles.get(target(n)) }
			: n
	);
	emit();
}

export function useSessionTitles() {
	return useSyncExternalStore(
		subscribe,
		() => titles,
		() => titles
	);
}

/** In-app feedback for a background conversation. */
export function notificationHeadline(
	n: { title: string; root?: string; session?: number },
	index: ReadonlyMap<string, string> = titles
): string {
	if (n.root === undefined || n.session === undefined) return n.title;
	return `${n.title} — ${index.get(target(n)) || `会话 #${n.session}`}`;
}

// ------------------------------------------------------------------- rules

/** Kernel's cancel sentinel — every cooperative-cancel exit path sets
 *  `Failed(CANCEL_ERR)`. Cancelling is the user's own doing, so it must not
 *  ring the bell (nor print the raw English sentinel as a body). */
const CANCEL_REASON = 'turn cancelled by user';

/** What a kernel event is worth telling the user about, or `null`. Pure: the
 *  caller owns the "can the user already see it" half. */
export function notificationFor(ev: UiEvent): NotificationInput | null {
	if (typeof ev === 'object' && 'StateChanged' in ev)
		return forState(ev.StateChanged);
	if (typeof ev === 'object' && 'QuestionAsked' in ev) {
		return {
			kind: 'attention',
			title: '等待你的回答',
			body: ev.QuestionAsked.question,
		};
	}
	return null;
}

function forState(st: AgentState): NotificationInput | null {
	if (st === 'Finished') return { kind: 'turn', title: '本轮已完成' };
	if (typeof st !== 'object') return null;
	if ('Failed' in st) {
		return st.Failed === CANCEL_REASON
			? null
			: { kind: 'error', title: '会话出错', body: st.Failed };
	}
	// Blocked on the user: nothing moves until they answer, and a parked
	// workspace's prompt is exactly what the bell exists for.
	if ('AwaitingToolConfirmation' in st) {
		return {
			kind: 'attention',
			title: '等待你的确认',
			body: st.AwaitingToolConfirmation.tool_name,
		};
	}
	if ('AwaitingPluginConsent' in st) {
		return {
			kind: 'attention',
			title: '等待插件授权',
			body: st.AwaitingPluginConsent.plugin_id,
		};
	}
	if ('AwaitingConsent' in st) {
		return {
			kind: 'attention',
			title: '等待你的确认',
			body: st.AwaitingConsent.kind,
		};
	}
	return null;
}

/** Failed background jobs already told, per session. `husk:bg_jobs` is the
 *  whole list on every change, so a failure stays in every later snapshot —
 *  remembering the ids is what makes it one notice, not one per snapshot.
 *  Jobs die with their session's actor and the feed only speaks on a change,
 *  so the live stream never replays an old failure; a reopened session's
 *  `bg_list` seed does not pass through here at all. */
const toldFailures = new Map<string, Set<string>>();

/** Only confirmed deletion or removal is authoritative, never a partial page. */
export function forgetSessionNotifications(root: string, session?: number) {
	const matches = (key: string) =>
		session === undefined
			? key.slice(0, key.lastIndexOf(':')) === root
			: key === target({ root, session });
	for (const key of toldFailures.keys())
		if (matches(key)) toldFailures.delete(key);
	titles = new Map([...titles].filter(([key]) => !matches(key)));
	replaceItems(items.filter((n) => !matches(target(n))));
}

/** A background job of this session failed since the last snapshot. */
function bgFailureFor(
	root: string,
	session: number,
	ev: UiEvent
): NotificationInput | null {
	if (
		typeof ev !== 'object' ||
		!('Custom' in ev) ||
		ev.Custom.kind !== 'husk:bg_jobs'
	)
		return null;
	const jobs = (ev.Custom.payload as { jobs?: BgJob[] } | null)?.jobs;
	if (!Array.isArray(jobs)) return null;
	const key = target({ root, session });
	const told = toldFailures.get(key) ?? new Set<string>();
	toldFailures.set(key, told);
	// A restored row is the record of an earlier run, already on the pill when
	// the session opened — it rides every snapshot now, but it is not news.
	const fresh = jobs.filter(
		(j) => !j.restored && jobTone(j) === 'failed' && !told.has(j.id)
	);
	if (fresh.length === 0) return null;
	for (const j of fresh) told.add(j.id);
	return {
		kind: 'error',
		background: true,
		title:
			fresh.length === 1 ? '后台任务失败' : `${fresh.length} 个后台任务失败`,
		body: fresh.map((j) => j.command).join('\n'),
	};
}

/** Whether the session left whatever it was blocked on: an answered question,
 *  or any state change that is not itself a wait (approved → executing,
 *  denied → finished, cancelled → failed). */
function resolvesAttention(ev: UiEvent): boolean {
	if (typeof ev !== 'object') return false;
	if ('QuestionAnswered' in ev) return true;
	if (!('StateChanged' in ev)) return false;
	const st = ev.StateChanged;
	return !(
		typeof st === 'object' &&
		('AwaitingToolConfirmation' in st ||
			'AwaitingPluginConsent' in st ||
			'AwaitingConsent' in st)
	);
}

/** Deliver transient system feedback as an app toast. Loop notifications follow
 *  the rule "the user cannot see it": a session
 *  that is not the foreground one, or a window that is not in front. Husk
 *  closes to the tray, so the window is routinely off screen — "is it the
 *  foreground session" alone under-notifies, while the foreground session's
 *  own turn end is already on screen. Resolving a prompt is not gated on
 *  visibility: the stale row goes wherever the answer came from.
 *
 *  The cue is NOT gated on that: what it announces is the agent loop stopping
 *  (finished, blocked on an approval or a question, failed), and that is worth
 *  hearing whether or not the window happens to be in front. The store's own
 *  throttle keeps a busy session from turning it into a drumbeat. */
export function notifyForEvent(
	env: AgentEventEnvelope,
	foreground: { root: string; id: number }
): AppNotification | null {
	const root = env.root ?? '';
	if (typeof env.event === 'object' && 'SystemMessage' in env.event) {
		const text = env.event.SystemMessage;
		if (text.trim()) {
			toast.info(
				root === foreground.root && env.session === foreground.id
					? text
					: notificationHeadline({ title: text, root, session: env.session })
			);
		}
		return null;
	}
	if (resolvesAttention(env.event)) dismissAttention(root, env.session);
	const input =
		notificationFor(env.event) ?? bgFailureFor(root, env.session, env.event);
	if (input && env.native_feedback !== false) playCue(input.kind);
	if (
		root === foreground.root &&
		env.session === foreground.id &&
		!covered &&
		isAppInFront()
	) {
		return null;
	}
	if (!input) return null;
	const n = notify({ ...input, root, session: env.session });
	if (env.native_feedback === false) return n;
	// Only fixed event labels and numeric ids may reach lock-screen previews.
	const dismiss = sendDesktopNotification({
		title: n.title,
		body: '会话 #' + env.session,
		target: { root, session: env.session },
	});
	if (dismiss) {
		if (items.includes(n)) dismissals.set(n.id, dismiss);
		else dismiss();
	}
	return n;
}

// A focused window may still show settings, onboarding or a loading skeleton.
let covered = false;
export function useNotificationVisibility(
	root: string,
	session: number,
	obscured: boolean
) {
	useLayoutEffect(() => {
		covered = obscured;
		let timer: number | undefined;
		const sync = () => {
			window.clearTimeout(timer);
			if (obscured || !root || !session || !isAppInFront()) return;
			timer = window.setTimeout(() => {
				if (isAppInFront()) markSessionRead(root, session);
			}, 600);
		};
		sync();
		const stop = onAppFront(sync);
		return () => {
			covered = false;
			window.clearTimeout(timer);
			stop();
		};
	}, [root, session, obscured]);
}
