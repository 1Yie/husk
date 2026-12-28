import type { AgentEventEnvelope, UiEvent } from '@/types';
import type { StreamStatus } from '@/lib/agent-ipc/sessions';

// Session-local sequence numbers are assigned before native delivery. Keep the
// accepted cursor separate from the snapshot cutoff for the frame batch.
export class SessionStreams {
	private cursors = new Map<
		string,
		{ instance: number; sequence: number; cutoff: number; gap: boolean }
	>();
	// Only retain events already flushed while a cold page is being folded.
	// Events still waiting in the frame queue will land on the page normally.
	private folds = new Map<
		string,
		{ status: StreamStatus; events: UiEvent[] }
	>();
	beginFold(key: string, status: StreamStatus) {
		const fold = { status, events: [] as UiEvent[] };
		this.folds.set(key, fold);
		return {
			events: fold.events,
			dispose: () => {
				if (this.folds.get(key) === fold) this.folds.delete(key);
			},
		};
	}
	recordApplied(key: string, env: AgentEventEnvelope) {
		const fold = this.folds.get(key);
		if (
			fold &&
			fold.status.instance === env.instance &&
			(env.session_seq ?? 0) > fold.status.sequence
		)
			fold.events.push(env.event);
	}
	newerInstance(key: string, status: StreamStatus) {
		return (this.cursors.get(key)?.instance ?? 0) > status.instance;
	}
	clear() {
		this.folds.clear();
		this.cursors.clear();
	}
	drop(key: string) {
		this.cursors.delete(key);
		this.folds.delete(key);
	}
	accept(key: string, env: AgentEventEnvelope) {
		const { instance, session_seq: sequence } = env;
		if (instance == null || sequence == null) return true;
		if (
			!Number.isSafeInteger(instance) ||
			!Number.isSafeInteger(sequence) ||
			instance < 1 ||
			sequence < 1
		)
			return false;
		const last = this.cursors.get(key);
		if (
			last &&
			(last.instance > instance ||
				(last.instance === instance && last.sequence >= sequence))
		)
			return false;
		const same = last?.instance === instance;
		const gap = same
			? last.gap || sequence !== last.sequence + 1
			: !!last || sequence !== 1;
		this.cursors.set(key, {
			instance,
			sequence,
			cutoff: same ? last.cutoff : 0,
			gap,
		});
		if (gap && (!same || !last.gap))
			window.dispatchEvent(new CustomEvent('husk:stream-gap', { detail: key }));
		return true;
	}
	pending(key: string, env: AgentEventEnvelope) {
		const cursor = this.cursors.get(key);
		return (
			!cursor ||
			env.instance == null ||
			(env.instance === cursor.instance &&
				(env.session_seq ?? 0) > cursor.cutoff)
		);
	}
	newer(key: string, status: StreamStatus) {
		const cursor = this.cursors.get(key);
		return (
			!!cursor &&
			(cursor.instance > status.instance ||
				(cursor.instance === status.instance &&
					cursor.sequence > status.sequence))
		);
	}
	missing(key: string, status: StreamStatus) {
		const cursor = this.cursors.get(key);
		if (!cursor) return status.sequence > 0;
		return (
			!this.newer(key, status) &&
			(cursor.gap ||
				cursor.instance !== status.instance ||
				cursor.sequence < status.sequence)
		);
	}
	// A page can supply the missing base below newer events. Mark the
	// covered prefix without moving the live cursor back or hiding a gap.
	coverPrefix(key: string, status: StreamStatus) {
		const cursor = this.cursors.get(key);
		if (cursor?.instance === status.instance)
			cursor.cutoff = Math.max(cursor.cutoff, status.sequence);
	}
	snapshot(key: string, status: StreamStatus) {
		if (this.newer(key, status)) return false;
		this.cursors.set(key, {
			instance: status.instance,
			sequence: status.sequence,
			cutoff: status.sequence,
			gap: false,
		});
		return true;
	}
}
export const streams = new SessionStreams();
