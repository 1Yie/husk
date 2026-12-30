import { pluginTokenLabel } from '@/features/plugins/message';
import { pluginMentions, type PluginMention } from '@/lib/agent-ipc/plugins';
import { toolIconFor } from '../tool-chips/tool-activity';
import { displayToolLabel } from '../tool-chips/display-label';
// Composer — floating input bar with config.toml-based model selection & Orb-driven send button.

import {
	memo,
	useCallback,
	useEffect,
	useId,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from 'react';
import { createPortal } from 'react-dom';
import { shallow } from 'zustand/vanilla/shallow';
import { listen } from '@tauri-apps/api/event';
import { setCachedAttachmentImage } from '@/lib/attachment-cache';
import {
	Plug,
	Plus,
	ChevronDown,
	ArrowUp,
	Square,
	FileText,
	Terminal,
	CursorSparkles,
	Globe,
	Sparkles,
	ListCheck,
	Image,
	Image as ImageIcon,
	Paperclip,
	X,
	Map as MapIcon,
	GripVertical,
	ListOrdered,
	PenLine,
	ListPlus,
	MessagesSquare,
	Monitor,
	ClipboardPaste,
	Copy,
	CornerDownRight,
	Scissors,
	TextSelect,
} from '@keyline-icons/react';
import {
	MentionPopup,
	type MentionRow,
} from '@/features/chat/components/composer-bar/mention-popup';
import {
	BUILTIN_COMMANDS,
	canSteer,
	commandError,
	localCommandOf,
} from '@/features/chat/components/composer-bar/commands';
import { ConfirmDialog } from '@/components/ui/confirm-dialog';
import {
	effectiveFastTier,
	ModelPicker,
} from '@/features/chat/components/composer-bar/model-picker';
import {
	toolbarDensity,
	type ToolbarDensity,
} from '@/features/chat/components/composer-bar/toolbar-density';
import {
	buildPayload,
	insertAt,
	queuedPreview,
	splitQueuedPayload,
} from '@/features/chat/components/composer-bar/queued-payload';
import { approvalReason } from '@/lib/permission-modes';
import { useDockStore } from '@/features/chat/components/dock/state';
import { openSettings } from '@/lib/settings-bus';
import { AttachmentChips } from '@/features/chat/components/composer-bar/attachment-chips';
import { isMentionQuery, TokenMirror } from './token-mirror';
import { splitLeadingToken, type KnownLeadingTokens } from './leading-token';
import {
	ModePicker,
	PERMISSION_MODES,
	AGENT_MODES,
} from '@/features/chat/components/composer-bar/mode-picker';
import { THINKING_LEVELS, normalizeThinkingLevel } from '@/lib/thinking';
import { Orb } from '@/features/chat/components/agent-orb/index';
import {
	extractLatestTodos,
	TodoProgress,
	TodoStatusMark,
} from '@/features/chat/components/todo-view';
import * as agent from '@/lib/agent-ipc/index';
import type { Attachment, FileItem, SkillItem } from '@/lib/agent-ipc/index';
import type { SessionView } from '@/features/chat/hooks/stream-view';
import type { PlanPayload } from '@/types';
import { hasRunningChildren } from '@/features/chat/hooks/running-children';
import { pendingApprovalOf } from '@/features/chat/hooks/stream-view';
import { sameComposerView } from './composer-state';
import { planToMarkdown } from '@/features/chat/components/chat-stream/plan-card';
import { onComposerPrefill, onQuoteRequest } from '@/lib/selection-bus';
import { isLinux } from '@/lib/platform';
import { useAgentStore, refreshAgentChips } from '@/stores/agent-store';
import { toast } from '@/lib/toast';
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from '@/components/ui/dialog';

import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuTrigger,
	DropdownMenuSeparator,
	DropdownMenuItem,
} from '@/components/ui/dropdown-menu';
import {
	FOCUS_RING,
	INK_MUTED,
	SUBTLE_BORDER,
	SURFACE_OVERLAY,
	TOKEN_CHIP_SURFACE,
} from '@/lib/theme';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import {
	Tooltip,
	TooltipContent,
	TooltipProvider,
	TooltipTrigger,
	TooltipSimple,
} from '@/components/ui/tooltip';
import { TruncatedText } from '@/components/ui/truncated-text';
import { cn } from '@/lib/utils';

function isImeKeyDown(event: KeyboardEvent): boolean {
	// WebKit may deliver compositionend before the final keydown, so checking
	// isComposing alone can still turn an IME confirmation into a submission.
	return event.isComposing || event.keyCode === 229;
}

function toolIcon(name: string) {
	const Icon = toolIconFor(name);
	return <Icon className="h-3.5 w-3.5" />;
}

// A rejection or failed queue rollback can arrive after navigation. Keep
// the draft, including attachment chips, with its original recipient.
type Draft = {
	text: string;
	attachments: Attachment[];
	settings?: DraftSessionSettings;
};
const detachedDrafts = new Map<string, Draft[]>();
function preserveDraft(key: string, draft: Draft) {
	detachedDrafts.set(key, [...(detachedDrafts.get(key) ?? []), draft]);
	window.dispatchEvent(new CustomEvent('husk:detached-draft', { detail: key }));
}

function composerPlaceholder(streaming: boolean, officeMode?: boolean): string {
	if (streaming) return '补充指示以调整生成…';
	if (officeMode) return '说说你想做什么…';
	return '说说你想做什么，输入 / 使用快捷指令、@ 引用文件或 $ 调用技能';
}

export interface DraftSessionSettings {
	provider?: string;
	model?: string;
	thinkingLevel?: string;
	permissionMode?: string;
	agentMode?: string;
	fastMode?: agent.FastTier;
	orch?: agent.OrchMode;
}

export type EnsureDraftSession = (
	settings: DraftSessionSettings,
	stillSelected: () => boolean
) => Promise<number | null>;

export const ComposerBar = memo(
	ComposerBarContent,
	(previous, next) =>
		previous.workspaceRoot === next.workspaceRoot &&
		previous.sessionKey === next.sessionKey &&
		previous.viewLoading === next.viewLoading &&
		previous.onSendBlocked === next.onSendBlocked &&
		previous.view.queueRevision === next.view.queueRevision &&
		previous.hasChanges === next.hasChanges &&
		previous.officeMode === next.officeMode &&
		previous.showTodos === next.showTodos &&
		previous.onEnsureSession === next.onEnsureSession &&
		sameComposerView(previous.view, next.view)
);

function ComposerBarContent({
	view,
	viewLoading = false,
	onSendBlocked,
	hasChanges = view.changes.length > 0,
	showTodos = true,
	workspaceRoot,
	sessionKey,
	officeMode = false,
	onMentionOpenChange,
	onEnsureSession,
}: {
	view: SessionView;
	viewLoading?: boolean;
	onSendBlocked?: () => void;
	hasChanges?: boolean;
	showTodos?: boolean;
	workspaceRoot?: string;
	/** `root:id` — queued drafts belong to a session; switching drops them. */
	sessionKey?: string;
	/** True when the active workspace IS the office pseudo-workspace — the
	 *  only place where「工作」appears in the mode dropdown (elsewhere it's a
	 *  sidebar-level switch into office mode). */
	officeMode?: boolean;
	/** The `/@/$` panel opened/closed — the page hides the floating pills
	 *  while it is up, and the panel paints above them. */
	onMentionOpenChange?: (open: boolean) => void;
	/** Present when composing an unsent draft (`sessionId === 0`): creates the
	 *  real session on first send, applying any local setting overrides. */
	onEnsureSession?: EnsureDraftSession;
}) {
	const [text, setText] = useState('');
	const [mode, setMode] = useState<string>('default');
	const [permissionModes, setPermissionModes] = useState<string[]>();
	const sessionId = useMemo(() => {
		const tail = sessionKey?.split(':').pop();
		const id = tail ? Number(tail) : NaN;
		return Number.isFinite(id) ? id : undefined;
	}, [sessionKey]);
	const draftMode = (sessionId ?? 0) === 0 && !!onEnsureSession;
	const draftModeRef = useRef(draftMode);
	draftModeRef.current = draftMode;
	const draftSettingsRef = useRef<DraftSessionSettings>({});
	const creatingRef = useRef(false);
	// Agent mode (build/plan/goal) — orthogonal to the permission mode: the
	// gate decides HOW calls get approved, the mode decides WHAT the session
	// may do at all (plan = readonly registry, goal = completion contract).
	const [agentMode, setAgentMode] = useState<string>('build');
	// Queued follow-ups — the KERNEL owns the list (SessionActor + persisted
	// `SessionMeta.queued_prompts`), so it survives session switches and app
	// restarts; the view's copy arrives via `QueuedPrompts` events. Submitting
	// mid-turn parks the payload; each drains as a fresh prompt the moment the
	// turn ends. "立即发送" on a row promotes it to a live Steer.
	const queued = useMemo(() => view.queuedPrompts ?? [], [view.queuedPrompts]);
	// Steers already sent but not yet echoed — the host answers with `UserSteer`
	// (injected mid-turn) or a late `UserPrompt`, so the row is client-owned.
	const pendingSteers = view.pendingSteers ?? [];
	// Capture the rendered recipient: the active store pointer can change during IPC.
	const steerSession = useMemo(
		() => ({
			root:
				workspaceRoot ||
				sessionKey?.slice(0, sessionKey.lastIndexOf(':')) ||
				'',
			id: sessionId ?? 0,
		}),
		[workspaceRoot, sessionKey, sessionId]
	);
	const pushQueued = useCallback(
		(expected: string[], items: string[], revision = view.queueRevision) => {
			if (onSendBlocked) {
				onSendBlocked();
				return Promise.resolve(false);
			}
			return agent
				.setQueued(expected, items, steerSession, revision)
				.then(() => true)
				.catch((e) => {
					toast.error(`更新队列失败：${e}`);
					return false;
				});
		},
		[steerSession, view.queueRevision, onSendBlocked]
	);
	// Editing a queued row pulls it OUT of the kernel queue and into the composer
	// (see `beginEditQueued`). `index` is where it sat, so a cancel or a steered
	// resubmit puts it back in place; `stash` is the draft the composer held
	// before the edit began, restored once the edit is over.
	const [editing, setEditing] = useState<{
		index: number;
		payload: string;
		remaining: string[];
		stash: Draft;
	} | null>(null);
	// Bumped whenever an edit ends, so attachment reads still in flight for it
	// are dropped instead of landing in the composer afterwards.
	const editSeq = useRef(0);
	useEffect(() => {
		// The edited payload left this session's queue, so it stays in the
		// composer as an ordinary draft rather than going back to a foreign queue.
		editSeq.current++;
		setEditing(null);
		setDrag(null);
	}, [sessionKey]);
	// Hide the strip while the matching QuestionAnswered echo is in flight.
	const [answeredId, setAnsweredId] = useState<number | null>(null);
	const [questionInput, setQuestionInput] = useState('');
	useEffect(() => {
		setAnsweredId(null);
		setQuestionInput('');
	}, [sessionKey]);
	const [todoCollapsed, setTodoCollapsed] = useState(false);
	// Files attached via the `+` button — chips above the textarea; their
	// content rides inside the prompt text as fenced blocks (same channel
	// `@` mention expansion uses, so the kernel needs no new IPC).
	const [attachments, setAttachments] = useState<Attachment[]>([]);
	const [dragOverlay, setDragOverlay] = useState<DragOverlayState | null>(null);
	const dragDepthRef = useRef(0);
	const draftRef = useRef({ text, attachments });
	draftRef.current = { text, attachments };
	useEffect(() => {
		setAttachments([]);
		setDragOverlay(null);
		dragDepthRef.current = 0;
	}, [workspaceRoot, sessionKey]);

	useEffect(() => {
		draftSettingsRef.current = {};
		if (!sessionKey) return;
		const restore = (event?: Event) => {
			if (sessionKeyRef.current !== sessionKey) return;
			const pending = detachedDrafts.get(sessionKey);
			if (!pending?.length) return;
			const settings = pending.at(-1)?.settings;
			// Navigation can leave draft mode before replacing the old root:0 key.
			if (settings && !draftModeRef.current) return;
			detachedDrafts.delete(sessionKey);
			if (settings) {
				// Keep any more recent choices made while the first send was pending.
				const restored = { ...settings, ...draftSettingsRef.current };
				draftSettingsRef.current = restored;
				if (restored.permissionMode) setMode(restored.permissionMode);
				if (restored.agentMode) setAgentMode(restored.agentMode);
				// Initial restoration precedes the session's model read below.
				if (event) void fetchModels(sessionKey);
			}
			setText((current) =>
				[...pending.map((draft) => draft.text), current]
					.filter(Boolean)
					.join('\n')
			);
			setAttachments((current) => [
				...pending.flatMap((draft) => draft.attachments),
				...current,
			]);
			toast.info('未发送的消息已保留在草稿里');
		};
		restore();
		window.addEventListener('husk:detached-draft', restore);
		return () => window.removeEventListener('husk:detached-draft', restore);
	}, [workspaceRoot, sessionKey, draftMode]);

	const [activeModel, setActiveModel] = useState<string>('');
	// Unknown until the first `model_info` lands — assumed configured so a slow
	// read never flashes "设置模型" over a working model.
	const [modelConfigured, setModelConfigured] = useState(true);
	const [modelInfoLoaded, setModelInfoLoaded] = useState(false);
	const [activeProvider, setActiveProvider] = useState<string>('');
	const [models, setModels] = useState<agent.ModelItem[]>([]);
	const [activeThinkingLevel, setActiveThinkingLevel] = useState<string>('off');
	const [orchMode, setOrchMode] = useState<agent.OrchMode>('off');
	const [orchConfigured, setOrchConfigured] = useState(false);
	const [orchPending, setOrchPending] = useState(false);
	const [animateOrch, setAnimateOrch] = useState(false);
	const orchSeq = useRef(0);
	const [activeFastMode, setActiveFastMode] = useState<agent.FastTier>('off');
	const [animateFastMode, setAnimateFastMode] = useState(false);
	const [fastModePending, setFastModePending] = useState(false);
	const fastModeSeq = useRef(0);

	// Right-click in the chat stream ("就选中内容提问" / "粘贴到输入框")
	// lands here via the selection bus. A passage arrives as a quoted
	// blockquote so the model reads it as referenced context, then the
	// textarea takes focus so the question can be typed underneath.
	useEffect(() => {
		return onQuoteRequest((text) => {
			const quote = `> ${text.trim().replace(/\n/g, '\n> ')}\n\n`;
			setText((prev) => (prev ? `${quote}${prev}` : quote));
			requestAnimationFrame(() => {
				const el = document.querySelector<HTMLTextAreaElement>(
					'textarea[data-composer]'
				);
				el?.focus();
				el?.setSelectionRange(el.value.length, el.value.length);
			});
		});
	}, []);
	useEffect(() => {
		return onComposerPrefill((next) => {
			setText(next);
			requestAnimationFrame(() => {
				const el = document.querySelector<HTMLTextAreaElement>(
					'textarea[data-composer]'
				);
				el?.focus();
				el?.setSelectionRange(el.value.length, el.value.length);
			});
		});
	}, []);

	// Agent mode, permission gate and thinking level live on the SESSION actor,
	// so the composer's copies are re-read whenever the visible session changes.
	// `forSession` guards the race: a response that lost to a session switch must
	// not write the previous session's mode back into the pickers (that stale
	// mode is what made plan mode look workspace-wide).
	const sessionKeyRef = useRef(sessionKey);
	sessionKeyRef.current = sessionKey;
	const blockedRef = useRef(onSendBlocked);
	blockedRef.current = onSendBlocked;
	useLayoutEffect(() => {
		sessionKeyRef.current = sessionKey;
		return () => {
			sessionKeyRef.current = undefined;
		};
	}, [sessionKey]);

	// Model reads come from three unsynchronized triggers — mount/session
	// change, `CONFIG_CHANGED_EVENT` (a settings save), and window focus —
	// and each `getModelInfo` resolves in IPC order, not issue order. Two
	// overlapping fetches around one settings write return different values
	// for the same `active_model`; the SLOWER response lands last and wins,
	// so the picker flips A→B→A. A monotonically increasing stamp makes only
	// the newest issued fetch able to write state.
	const fetchSeq = useRef(0);

	const fetchModels = async (
		forSession?: string,
		opts?: { preserveOrchAnim?: boolean }
	) => {
		const seq = ++fetchSeq.current;
		const isDraft = draftModeRef.current;
		try {
			const info = await agent.getModelInfo(
				isDraft ? { defaults: true } : undefined
			);
			// Stale: a newer fetch was issued after this one — its response is
			// the authoritative config, this one would roll the picker back.
			if (seq !== fetchSeq.current) return;
			if (forSession !== undefined && forSession !== sessionKeyRef.current)
				return;
			setModelInfoLoaded(true);
			if (info) {
				const draft = isDraft ? draftSettingsRef.current : {};
				if (!opts?.preserveOrchAnim) setAnimateOrch(false);
				const nextOrch = info.orch_configured
					? (draft.orch ?? info.active_orch ?? 'off')
					: 'off';
				setOrchMode(nextOrch);
				setOrchConfigured(!!info.orch_configured);
				if (info.configured === false) setModelConfigured(false);
				else setModelConfigured(true);
				const nextModel = draft.model ?? info.active_model;
				const nextProvider = draft.provider ?? info.active_provider;
				if (nextModel) setActiveModel(nextModel);
				if (nextProvider) setActiveProvider(nextProvider);
				const active = info.models?.find(
					(model) =>
						model.model === nextModel && model.provider === nextProvider
				);
				const nextLevel = normalizeThinkingLevel(
					draft.thinkingLevel ?? info.active_thinking_level,
					active?.available_levels
				);
				const nextFast = effectiveFastTier(
					active,
					draft.fastMode ?? info.active_fast_mode
				);
				setActiveThinkingLevel(nextLevel);
				setAnimateFastMode(false);
				setActiveFastMode(nextFast);
				// Explicit overrides must track the picker after a config refresh.
				// Leave inherited defaults implicit and keep the selected deployment.
				if (isDraft) {
					const next = { ...draft };
					if (draft.orch !== undefined) next.orch = nextOrch;
					if (draft.thinkingLevel !== undefined) next.thinkingLevel = nextLevel;
					if (draft.fastMode !== undefined) next.fastMode = nextFast;
					draftSettingsRef.current = next;
				}
				setPermissionModes(info.permission_modes);
				if (draft.permissionMode ?? info.active_permission_mode)
					setMode((draft.permissionMode ?? info.active_permission_mode)!);
				if (draft.agentMode ?? info.active_agent_mode)
					setAgentMode((draft.agentMode ?? info.active_agent_mode)!);
				if (info.models && Array.isArray(info.models)) {
					setModels(info.models);
				}
			}
		} catch (err) {
			if (
				forSession === undefined ||
				(seq === fetchSeq.current && forSession === sessionKeyRef.current)
			) {
				setModelInfoLoaded(true);
			}
			if (
				forSession !== undefined &&
				seq === fetchSeq.current &&
				forSession === sessionKeyRef.current
			) {
				setOrchConfigured(false);
				setOrchMode('off');
				setAnimateOrch(false);
				setAnimateFastMode(false);
				setActiveFastMode('off');
			}
			console.warn('Could not load model_info from config:', err);
		}
	};

	useEffect(() => {
		++fastModeSeq.current;
		++orchSeq.current;
		// Keep the displayed model/orchestrator state steady until the new session
		// resolves, avoiding a flash of the outgoing model before `编排器`.
		setOrchPending(false);
		setAnimateOrch(false);
		setAnimateFastMode(false);
		setFastModePending(false);
		void fetchModels(sessionKey);
	}, [workspaceRoot, sessionKey, draftMode]);

	// Settings saves broadcast CONFIG_CHANGED_EVENT — re-fetch so a
	// newly added/edited model appears in the picker without remount.
	useEffect(() => {
		const onChange = () => void fetchModels();
		window.addEventListener(agent.CONFIG_CHANGED_EVENT, onChange);
		// Window focus covers the other edit path — a config.toml saved from
		// an external editor while the app was unfocused.
		window.addEventListener('focus', onChange);
		return () => {
			window.removeEventListener(agent.CONFIG_CHANGED_EVENT, onChange);
			window.removeEventListener('focus', onChange);
		};
	}, []);

	const currentModelObj = models.find(
		(model) => model.model === activeModel && model.provider === activeProvider
	);

	const hasReasoning = Boolean(
		currentModelObj?.reasoning ||
		(currentModelObj?.available_levels &&
			currentModelObj.available_levels.length > 0)
	);

	// Strictly model-driven: no thinking_level_map → no selectable levels
	// → the picker stays hidden even for `reasoning: true` models.
	const availableLevelValues = currentModelObj?.available_levels ?? [];

	const effectiveThinkingLevels = THINKING_LEVELS.filter((lvl) =>
		availableLevelValues.includes(lvl.value)
	);

	const selectOrch = async (mode: agent.OrchMode) => {
		if (draftMode) {
			draftSettingsRef.current = { ...draftSettingsRef.current, orch: mode };
			setAnimateOrch(true);
			setOrchMode(mode);
			return;
		}
		const seq = ++orchSeq.current;
		const key = sessionKeyRef.current;
		++fetchSeq.current;
		setOrchPending(true);
		try {
			const result = await agent.setOrch(
				mode,
				steerSession.id,
				steerSession.root
			);
			if (key === sessionKeyRef.current && seq === orchSeq.current) {
				++fetchSeq.current;
				setAnimateOrch(true);
				setOrchMode(result.mode);
				void fetchModels(key, { preserveOrchAnim: true });
				refreshAgentChips();
			}
		} catch (error) {
			if (key === sessionKeyRef.current && seq === orchSeq.current)
				toast.error(`切换编排器失败：${String(error)}`);
		} finally {
			if (key === sessionKeyRef.current && seq === orchSeq.current)
				setOrchPending(false);
		}
	};
	const handleSelectModel = async (provider: string, model: string) => {
		if (draftMode) {
			const nextObj = models.find(
				(candidate) =>
					candidate.model === model && candidate.provider === provider
			);
			const nextLevel = normalizeThinkingLevel(
				draftSettingsRef.current.thinkingLevel ?? activeThinkingLevel,
				nextObj?.available_levels
			);
			const nextFast = effectiveFastTier(
				nextObj,
				draftSettingsRef.current.fastMode ?? activeFastMode
			);
			draftSettingsRef.current = {
				...draftSettingsRef.current,
				provider,
				model,
				thinkingLevel: nextLevel,
				fastMode: nextFast,
				orch: 'off',
			};
			setOrchMode('off');
			setActiveProvider(provider);
			setActiveModel(model);
			setActiveThinkingLevel(nextLevel);
			setAnimateFastMode(false);
			setActiveFastMode(nextFast);
			return;
		}
		// The actor confirms the applied deployment via husk:model_changed.
		// Keep the last confirmed chip while an earlier turn is running.
		++fetchSeq.current;
		try {
			await agent.setModel(steerSession, provider, model);
		} catch (err) {
			toast.error(`切换模型失败：${String(err)}`);
			void fetchModels(sessionKeyRef.current);
		}
	};

	const handleSelectThinkingLevel = async (level: string) => {
		if (!effectiveThinkingLevels.some((candidate) => candidate.value === level))
			return;
		if (draftMode) {
			draftSettingsRef.current = {
				...draftSettingsRef.current,
				thinkingLevel: level,
			};
			setActiveThinkingLevel(level);
			return;
		}
		++fetchSeq.current;
		setActiveThinkingLevel(level);
		try {
			await agent.setThinkingLevel(steerSession, level);
		} catch (err) {
			console.error('setThinkingLevel failed:', err);
			toast.error(String(err));
			void fetchModels(sessionKeyRef.current);
		}
	};

	const handleSelectFastMode = async (tier: agent.FastTier) => {
		if (
			fastModePending ||
			!currentModelObj ||
			effectiveFastTier(currentModelObj, tier) !== tier
		)
			return;
		if (draftMode) {
			draftSettingsRef.current = {
				...draftSettingsRef.current,
				fastMode: tier,
			};
			setAnimateFastMode(true);
			setActiveFastMode(tier);
			return;
		}
		const seq = ++fastModeSeq.current;
		const forSession = sessionKeyRef.current;
		++fetchSeq.current;
		setFastModePending(true);
		try {
			const result = await agent.setFastMode(
				tier,
				steerSession.id,
				steerSession.root
			);
			if (seq !== fastModeSeq.current || forSession !== sessionKeyRef.current)
				return;
			++fetchSeq.current;
			setAnimateFastMode(true);
			setActiveFastMode(result.fast_mode);
		} catch (err) {
			if (seq === fastModeSeq.current && forSession === sessionKeyRef.current) {
				toast.error(`切换加速模式失败：${String(err)}`);
			}
		} finally {
			if (seq === fastModeSeq.current && forSession === sessionKeyRef.current) {
				setFastModePending(false);
			}
		}
	};

	// ---- @file / /command / $skill mention popup --------------------------
	//
	// The textarea stays a plain controlled input — the popup reads the token
	// under the caret (whitespace-bounded) and rewrites it on accept. `/@/$`
	// are interchangeable triggers; what they search differs.

	type Mention = {
		trigger: '@' | '/' | '$';
		query: string;
		start: number;
		end: number;
		leading: boolean;
	};
	const [mention, setMention] = useState<Mention | null>(null);
	const [selectedKey, setSelectedKey] = useState<string>();
	const [fileResult, setFileResult] = useState<{
		query: string;
		items: FileItem[] | null;
	}>();
	const [loadingPlugins, setLoadingPlugins] = useState(false);
	const [knownFileMentions, setKnownFileMentions] = useState<string[]>([]);
	const [skills, setSkills] = useState<SkillItem[]>([]);
	const [references, setReferences] = useState<PluginMention[]>([]);
	const [pluginCmds, setPluginCmds] = useState<agent.PluginCommand[]>([]);

	// Recompute the active mention token from the current text + caret.
	// Returns null when the caret isn't inside a `/@/$` token.
	const detectMention = (value: string, caret: number): Mention | null => {
		// 工作 mode: no coding pickers — `@` file mentions, `/` commands and
		// `$` skills all stay plain text (the model reaches the same files
		// and skills through its office tools anyway).
		if (officeMode) return null;
		const upto = value.slice(0, caret);
		// Token = last whitespace-delimited word before the caret. The query may
		// itself contain `/`/`@`/`$` — file paths like `@src/main` or `@pkg/@scope`
		// must keep the popup open while filtering.
		const m = /(?:^|\s)([@/$])(\S*)$/.exec(upto);
		if (!m) return null;
		const trigger = m[1] as Mention['trigger'];
		const query = m[2];
		const start = caret - query.length - 1;
		if (!isMentionQuery(trigger, query)) return null;
		const leading = !value.slice(0, start).trim();
		if (trigger === '/' && !leading && value.trimStart().startsWith('/'))
			return null;
		const tail =
			value.slice(caret).match(/^[^\s`，。！？、；：,;）)]*/)?.[0] ?? '';
		if (!isMentionQuery(trigger, query + tail)) return null;
		return { trigger, query, start, end: caret + tail.length, leading };
	};

	const refreshMention = (value: string, caret: number) => {
		setMention(detectMention(value, caret));
		setSelectedKey(undefined);
	};

	useEffect(() => {
		setMention(null);
		setFileResult(undefined);
		setKnownFileMentions([]);
		setReferences([]);
		setSkills([]);
		setPluginCmds([]);
	}, [sessionKey, officeMode]);

	const mentionTrigger = mention?.trigger;
	const mentionQuery = mentionTrigger === '@' ? mention?.query : undefined;
	const searchPlugins = !!mentionQuery;
	useEffect(() => {
		if (!searchPlugins) return;
		setLoadingPlugins(true);
		let active = true;
		void pluginMentions()
			.then((rows) => {
				if (active) setReferences(rows);
			})
			.catch(() => {
				if (active) setReferences([]);
			})
			.finally(() => {
				if (active) setLoadingPlugins(false);
			});
		return () => {
			active = false;
		};
	}, [searchPlugins, sessionKey]);
	const showCommands = mentionTrigger === '/' && !!mention?.leading;
	useEffect(() => {
		setFileResult(undefined);
		if (mentionTrigger === undefined) return;
		let dead = false;
		if (mentionQuery !== undefined) {
			const finish = (items: FileItem[] | null) => {
				if (!dead) setFileResult({ query: mentionQuery, items });
			};
			void agent.listFiles(mentionQuery).then(finish, () => finish(null));
		} else {
			setSkills([]);
			agent
				.listSkills()
				.then((r) => {
					if (!dead) setSkills(r);
				})
				.catch(() => {
					if (!dead) setSkills([]);
				});
			// `/` also surfaces plugin-declared commands (`capabilities.commands`
			// in manifests) — `$` stays skill-only by contract.
			if (showCommands) {
				setPluginCmds([]);
				agent
					.listPluginCommands()
					.then((r) => {
						if (!dead) setPluginCmds(r);
					})
					.catch(() => {
						if (!dead) setPluginCmds([]);
					});
			}
		}
		return () => {
			dead = true;
		};
	}, [mentionTrigger, mentionQuery, showCommands, sessionKey]);

	// The rendered rows — what arrow keys + Enter act on.
	const mentionRows = useMemo((): MentionRow[] => {
		if (!mention) return [];
		const q = mention.query.toLowerCase();
		if (mention.trigger === '@') {
			// Never let an early plugin response take the file selection.
			if (fileResult?.query !== mention.query || !fileResult.items) return [];
			const rows: MentionRow[] = fileResult.items.map((f) => ({
				key: `@${f.path}`,
				label: f.name,
				hint: f.path.slice(
					0,
					Math.max(0, f.path.lastIndexOf('/'), f.path.lastIndexOf('\\'))
				),
				icon: 'file' as const,
				group: 'file' as const,
				insert: `@${f.path}`,
			}));
			if (!q || loadingPlugins) return rows;
			for (const plugin of references) {
				const matches = (plugin.name + ' ' + plugin.id)
					.toLowerCase()
					.includes(q);
				if (plugin.tools && matches)
					rows.push({
						key: 'plugin:' + plugin.id,
						label: plugin.name,
						hint: '工具插件',
						icon: 'plugin',
						group: 'plugin',
						insert: '@plugin:' + plugin.id,
					});
				if (mention.leading)
					for (const command of plugin.commands) {
						if (matches || command.toLowerCase().includes(q))
							rows.push({
								key: 'command:' + command,
								label: plugin.name,
								hint: plugin.descriptions?.[command] || '/' + command,
								icon: 'plugin',
								group: 'plugin',
								insert: '/' + command,
							});
					}
			}
			return rows;
		}
		const rows: MentionRow[] = [];
		if (showCommands) {
			// Only explicitly listed builtin shortcuts (e.g. `/computer`) and
			// user-facing plugin commands appear in the desktop `/` popup; other
			// builtins stay hand-typable via `commandError` / `localCommandOf`.
			for (const c of BUILTIN_COMMANDS) {
				if (!c.listed) continue;
				if (q && !c.name.startsWith(q) && !c.label?.includes(q)) continue;
				rows.push({
					key: `/${c.name}`,
					label: c.label ?? `/${c.name}`,
					hint: c.desc,
					icon: c.name === 'computer' || c.name === 'browser' ? c.name : 'cmd',
					group: 'command',
					args: c.args,
					local: c.kind === 'local',
					command: c.name,
					insert: c.kind === 'local' ? undefined : `/${c.name}`,
				});
			}
			const userCmds = pluginCmds.filter(
				(pc) => !pc.action.startsWith('tool:')
			);
			for (const pc of userCmds) {
				const spelling = pc.qualified;
				const token = '/' + spelling;
				const label = pluginTokenLabel(token, pc.pluginName) ?? token;
				if (
					q &&
					!spelling.toLowerCase().startsWith(q) &&
					!pc.name.toLowerCase().startsWith(q) &&
					!label.toLowerCase().includes(q)
				)
					continue;
				rows.push({
					key: token,
					label,
					hint: pc.description || token,
					icon: 'plugin' as const,
					group: 'plugin' as const,
					insert: token,
				});
			}
		}
		for (const s of skills) {
			if (q && !s.name.toLowerCase().includes(q)) continue;
			rows.push({
				key: `$${s.name}`,
				label: `$${s.name}`,
				hint: s.description || s.path,
				icon: 'skill',
				group: 'skill',
				insert: `$${s.name}`,
			});
		}
		return rows;
	}, [
		mention,
		fileResult,
		loadingPlugins,
		skills,
		pluginCmds,
		showCommands,
		references,
	]);
	const knownLeadingTokens = useMemo<KnownLeadingTokens>(
		() => ({
			pluginLabels: new Map<string, string>([
				...references.flatMap((p) =>
					['@plugin:' + p.id, ...p.commands.map((c) => '/' + c)].map(
						(token) => [token, p.name] as const
					)
				),
				...pluginCmds.flatMap((pc) =>
					pc.pluginName ? [['/' + pc.qualified, pc.pluginName] as const] : []
				),
			]),
			pluginCommands: [
				...references.flatMap((p) => p.commands),
				...pluginCmds
					.filter((pc) => !pc.action.startsWith('tool:'))
					.flatMap((pc) => [pc.qualified, pc.name]),
			],
			skills: skills.map((s) => s.name),
		}),
		[pluginCmds, skills, references]
	);
	const mentionStatus =
		mentionQuery === undefined || mentionRows.length
			? undefined
			: fileResult?.query !== mentionQuery
				? 'loading'
				: fileResult.items === null
					? 'error'
					: searchPlugins && loadingPlugins
						? 'loading'
						: undefined;
	const mentionIndex = Math.max(
		0,
		mentionRows.findIndex((row) => row.key === selectedKey)
	);
	const setMentionIndex = (index: number) =>
		setSelectedKey(mentionRows[index]?.key);

	// ---- local commands ---------------------------------------------------
	// `model` / `diff` / `skills` / `memory` are UI actions: they open the
	// composer's model picker, the 改动 dock or the matching settings page, and
	// never reach the kernel as text.
	const [modelPickerOpen, setModelPickerOpen] = useState(false);
	const runLocalCommand = (name: string) => {
		if (name === 'model') {
			setModelPickerOpen(true);
			return;
		}
		if (name === 'diff') {
			if (!hasChanges || officeMode) {
				toast.info('当前没有可查看的改动');
				return;
			}
			const dock = useDockStore.getState();
			dock.setTab('changes');
			dock.setOpen(true);
			return;
		}
		if (name === 'skills' || name === 'memory') openSettings(name);
	};

	const acceptMention = (row: MentionRow) => {
		if (!mention) return;
		if (row.local) {
			setMention(null);
			if (attachments.length || text.slice(mention.end).trim()) {
				toast.error('请单独使用本地命令');
				return;
			}
			setText('');
			if (row.command) runLocalCommand(row.command);
			return;
		}
		const insert = row.insert;
		if (insert === undefined) return;
		if (row.group === 'file' && insert.includes(' ')) {
			setKnownFileMentions((prev) =>
				prev.includes(insert) ? prev : [...prev, insert]
			);
		}
		const el = document.querySelector<HTMLTextAreaElement>(
			'textarea[data-composer]'
		);
		const rest = text.slice(mention.end);
		const next = `${text.slice(0, mention.start)}${insert}${/^\s/.test(rest) ? '' : ' '}${rest}`;
		setText(next);
		setMention(null);
		requestAnimationFrame(() => {
			// Fast typing after Tab can already have started the next command.
			if (!el || el.value !== next || el !== document.activeElement) return;
			const pos = mention.start + insert.length + 1;
			el.setSelectionRange(pos, pos);
		});
	};

	// The page raises the composer above the floating pills while the panel is
	// up — the pills themselves stand down (see `suppressPills` in ChatStream).
	const mentionOpen = mention !== null;
	useEffect(() => {
		onMentionOpenChange?.(mentionOpen);
	}, [mentionOpen, onMentionOpenChange]);
	useEffect(() => () => onMentionOpenChange?.(false), [onMentionOpenChange]);

	const streaming = view.streaming;
	const stopChildren =
		!viewLoading && !streaming && hasRunningChildren(view)
			? () =>
					void agent
						.stopChildren(steerSession)
						.catch((e) => toast.error(String(e)))
			: undefined;

	const formatAttachmentError = (err: unknown) => {
		const raw = err instanceof Error ? err.message : String(err ?? '未知错误');
		const cleaned = raw.replace(/^Error:\s*/i, '').trim();
		if (!cleaned) return '添加附件失败';
		return /[\u4e00-\u9fff]/.test(cleaned)
			? cleaned
			: `添加附件失败：${cleaned}`;
	};

	const appendAttachment = useCallback(
		(a: Attachment, forSession: string | undefined) => {
			if (sessionKeyRef.current !== forSession) return;
			if (a.kind === 'image' && a.data_url) {
				setCachedAttachmentImage(a.path, a.data_url);
			}
			setAttachments((prev) =>
				prev.some((x) => x.path === a.path) ? prev : [...prev, a]
			);
		},
		[]
	);

	const attachPaths = useCallback(
		async (paths: string[]) => {
			const forSession = sessionKeyRef.current;
			for (const p of paths) {
				if (sessionKeyRef.current !== forSession) return;
				try {
					const a = await agent.readAttachment(p);
					appendAttachment(a, forSession);
				} catch (e) {
					console.error('read attachment failed:', e);
					if (sessionKeyRef.current === forSession) {
						toast.error(formatAttachmentError(e));
					}
				}
			}
		},
		[appendAttachment]
	);

	const pick = async (kind: 'image' | 'text' | 'any') => {
		const forSession = sessionKeyRef.current;
		try {
			const paths = await agent.pickAttachments(kind);
			if (sessionKeyRef.current !== forSession) return;
			await attachPaths(paths);
		} catch (e) {
			console.error('pick attachment failed:', e);
			if (sessionKeyRef.current === forSession) {
				toast.error(formatAttachmentError(e));
			}
		}
	};

	/** Clipboard paste / HTML5 drop — a copied image/screenshot arrives as a
	 * `File` with no path, so the bytes go to the kernel, which stages them
	 * next to picked files. Same chip list, same `<attached-image>` marker at
	 * send time. */
	const attachPastedFiles = useCallback(
		(files: File[]) => {
			const forSession = sessionKeyRef.current;
			for (const file of files) {
				if (file.size > MAX_ATTACHMENT_BYTES) {
					const mb = Math.ceil(file.size / (1024 * 1024));
					if (sessionKeyRef.current === forSession) {
						toast.error(`文件过大（${mb} MB，上限 20 MB）`);
					}
					continue;
				}
				void fileToBase64(file)
					.then((data) =>
						agent.attachBytes(file.name || 'clipboard', file.type, data)
					)
					.then((a) => appendAttachment(a, forSession))
					.catch((e) => {
						console.error('paste attachment failed:', e);
						if (sessionKeyRef.current === forSession) {
							toast.error(formatAttachmentError(e));
						}
					});
			}
		},
		[appendAttachment]
	);

	/** A pasted *path* to a real file (pi's `/tmp/pi-clipboard-*.png`, or a
	 * `file://` URI from a file manager) attaches the file instead of typing
	 * its path. Returns false when it isn't readable, so the caller can fall
	 * back to a plain text paste. */
	const attachPastedPath = async (path: string): Promise<boolean> => {
		const forSession = sessionKeyRef.current;
		try {
			const a = await agent.readAttachment(path);
			appendAttachment(a, forSession);
			return true;
		} catch {
			return false;
		}
	};

	/** Read a system-clipboard image for GTK shortcuts or explicit menu requests.
	 * Empty or failed reads stay quiet unless the menu requested feedback. */
	const attachClipboardImage = async (announce: boolean) => {
		const forSession = sessionKeyRef.current;
		try {
			const a = await agent.pasteClipboardImage();
			if (!a) {
				if (import.meta.env.DEV)
					console.debug('[paste] system clipboard has no image');
				if (announce && sessionKeyRef.current === forSession)
					toast.error('剪贴板里没有图片');
				return;
			}
			appendAttachment(a, forSession);
		} catch (e) {
			console.error('clipboard image paste failed:', e);
			if (announce && sessionKeyRef.current === forSession) {
				toast.error(formatAttachmentError(e));
			}
		}
	};

	// Native OS file/image drag-and-drop + window-wide HTML5 fallback.
	// - macOS uses Husk's native AppKit NSDraggingDestination hook
	//   (`husk://file-drag-*`) so `draggingUpdated:` stays O(1) with zero lag,
	//   WebKit's `prepareForDragOperation:` never hangs on unentered drags, and
	//   Finder files, Screenshot/Photos NSFilePromises, and raw image drags from
	//   browsers/WeChat all work cleanly across the entire chat surface.
	// - Linux/Windows use Tauri's `tauri://drag-*` on the Webview target
	//   (Husk enables Tauri's `unstable` feature -> `WebviewKind::WindowChild`).
	// - Window-level HTML5 listeners provide browser/dev fallback anywhere on
	//   the main chat surface (not only on the composer bar).
	useEffect(() => {
		let active = true;
		const unlisteners: Array<() => void> = [];
		const currentLabel =
			(
				window as unknown as {
					__TAURI_INTERNALS__?: {
						metadata?: { currentWebview?: { label?: string } };
					};
				}
			).__TAURI_INTERNALS__?.metadata?.currentWebview?.label ?? 'main';
		const options = {
			target: { kind: 'Webview' as const, label: currentLabel },
		};
		const focusComposer = () => {
			document
				.querySelector<HTMLTextAreaElement>('textarea[data-composer]')
				?.focus();
		};
		const clearOverlay = () => {
			dragDepthRef.current = 0;
			setDragOverlay(null);
		};
		const overlayFromPaths = (paths: string[]): DragOverlayState => {
			const names = paths
				.map((p) => p.split(/[\\/]/).filter(Boolean).pop() || p)
				.filter(Boolean);
			return {
				names,
				count: paths.length,
				allImages:
					paths.length > 0 && paths.every((p) => DROP_IMAGE_EXT.test(p)),
			};
		};
		const hasFiles = (dt: DataTransfer | null) =>
			Array.from(dt?.types ?? []).includes('Files');
		const overlayFromDataTransfer = (
			dt: DataTransfer | null
		): DragOverlayState => {
			const fileItems = Array.from(dt?.items ?? []).filter(
				(i) => i.kind === 'file'
			);
			const allImages =
				fileItems.length > 0 &&
				fileItems.every((i) => i.type.startsWith('image/'));
			return {
				names: [],
				count: fileItems.length,
				allImages,
			};
		};
		const onKey = (e: KeyboardEvent) => {
			if (e.key === 'Escape') clearOverlay();
		};
		const onDragEnter = (e: DragEvent) => {
			if (!hasFiles(e.dataTransfer)) return;
			e.preventDefault();
			dragDepthRef.current += 1;
			setDragOverlay((prev) => prev ?? overlayFromDataTransfer(e.dataTransfer));
		};
		const onDragOver = (e: DragEvent) => {
			if (!hasFiles(e.dataTransfer)) return;
			e.preventDefault();
			if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
		};
		const onDragLeave = (e: DragEvent) => {
			if (!hasFiles(e.dataTransfer)) return;
			e.preventDefault();
			dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
			if (dragDepthRef.current === 0) setDragOverlay(null);
		};
		const onDrop = (e: DragEvent) => {
			if (!hasFiles(e.dataTransfer)) return;
			e.preventDefault();
			clearOverlay();
			const files = Array.from(e.dataTransfer?.files ?? []);
			if (files.length > 0) {
				attachPastedFiles(files);
				focusComposer();
			}
		};
		window.addEventListener('blur', clearOverlay);
		window.addEventListener('keydown', onKey);
		window.addEventListener('dragenter', onDragEnter);
		window.addEventListener('dragover', onDragOver);
		window.addEventListener('dragleave', onDragLeave);
		window.addEventListener('drop', onDrop);
		void Promise.all([
			listen<{ count?: number; names?: string[]; allImages?: boolean }>(
				'husk://file-drag-enter',
				({ payload }) => {
					if (!active) return;
					const names = Array.isArray(payload?.names)
						? payload.names.filter(
								(n): n is string => typeof n === 'string' && n.length > 0
							)
						: [];
					const count =
						typeof payload?.count === 'number' && payload.count > 0
							? payload.count
							: Math.max(names.length, 1);
					setDragOverlay({
						names,
						count,
						allImages: Boolean(payload?.allImages),
					});
				}
			),
			listen('husk://file-drag-leave', () => {
				if (!active) return;
				clearOverlay();
			}),
			listen<{ paths?: string[] }>('husk://file-drag-drop', ({ payload }) => {
				if (!active) return;
				clearOverlay();
				const paths = Array.isArray(payload?.paths) ? payload.paths : [];
				if (paths.length > 0) {
					void attachPaths(paths);
					focusComposer();
				}
			}),
			listen<{ attachment?: Attachment }>(
				'husk://file-drag-attached',
				({ payload }) => {
					if (!active) return;
					clearOverlay();
					if (payload?.attachment) {
						appendAttachment(payload.attachment, sessionKeyRef.current);
						focusComposer();
					}
				}
			),
			listen<{ error?: string }>('husk://file-drag-error', ({ payload }) => {
				if (!active) return;
				clearOverlay();
				if (payload?.error) toast.error(formatAttachmentError(payload.error));
			}),
			listen<{ paths?: string[] }>(
				'tauri://drag-enter',
				({ payload }) => {
					if (!active) return;
					const paths = Array.isArray(payload?.paths) ? payload.paths : [];
					if (paths.length > 0) setDragOverlay(overlayFromPaths(paths));
				},
				options
			),
			listen<{ paths?: string[] }>(
				'tauri://drag-drop',
				({ payload }) => {
					if (!active) return;
					clearOverlay();
					const paths = Array.isArray(payload?.paths) ? payload.paths : [];
					if (paths.length > 0) {
						void attachPaths(paths);
						focusComposer();
					}
				},
				options
			),
			listen(
				'tauri://drag-leave',
				() => {
					if (!active) return;
					clearOverlay();
				},
				options
			),
		])
			.then((fns) => {
				if (active) unlisteners.push(...fns);
				else fns.forEach((fn) => fn());
			})
			.catch((err) => {
				console.error('[drag-drop] listen failed:', err);
			});
		return () => {
			active = false;
			window.removeEventListener('blur', clearOverlay);
			window.removeEventListener('keydown', onKey);
			window.removeEventListener('dragenter', onDragEnter);
			window.removeEventListener('dragover', onDragOver);
			window.removeEventListener('dragleave', onDragLeave);
			window.removeEventListener('drop', onDrop);
			unlisteners.forEach((fn) => fn());
		};
	}, [appendAttachment, attachPaths, attachPastedFiles]);

	const [confirmation, setConfirmation] = useState<'/clear' | '/undo' | null>(
		null
	);
	useEffect(() => {
		setConfirmation(null);
	}, [sessionKey, streaming, officeMode, onSendBlocked]);

	const submit = async (confirmed?: string) => {
		const trimmed = text.trim();
		setMention(null);
		if (!trimmed && attachments.length === 0) return;
		const problem = commandError(trimmed, attachments.length > 0);
		if (problem) {
			toast.error(problem);
			return;
		}
		if (confirmed && confirmed !== trimmed) return;
		if (trimmed === '/clear' || trimmed === '/undo') {
			if (draftMode) {
				toast.info('当前是新草稿，尚无对话记录');
				return;
			}
			if (trimmed === '/undo' && officeMode) {
				setText('');
				toast.info('工作模式的文档修改暂不支持 /undo 撤销');
				return;
			}
			if (streaming) {
				toast.error('请在当前回合结束后再清空或撤销');
				return;
			}
			if (!confirmed) {
				setConfirmation(trimmed);
				return;
			}
		}
		// A bare local command is a UI action, not a prompt — Enter runs it
		// instead of sending the word to the kernel.
		const localCommand = localCommandOf(trimmed);
		if (localCommand) {
			setText('');
			runLocalCommand(localCommand.name);
			return;
		}
		if (onSendBlocked) return onSendBlocked();
		if (creatingRef.current) return;
		// Attachments ride inside the prompt text — see `buildPayload` for the markers.
		const payload = buildPayload(text, attachments);
		const edit = editing;
		const restoreDraft = (key = sessionKey) => {
			if (edit) return;
			if (
				sessionKeyRef.current !== sessionKey &&
				sessionKeyRef.current !== key
			) {
				if (key) preserveDraft(key, { text, attachments });
				return;
			}
			setText((current) => (current ? `${text}\n${current}` : text));
			setAttachments((current) => [...attachments, ...current]);
		};
		if (!edit) {
			setText('');
			setAttachments([]);
		}
		let targetSession = steerSession;
		const startedInDraft = draftMode;
		if (startedInDraft && onEnsureSession) {
			const settings = draftSettingsRef.current;
			// A model refresh can replace the object without changing any
			// choice. Only a changed selection invalidates its confirmation.
			const stillSelected = () =>
				sessionKeyRef.current === sessionKey &&
				draftModeRef.current &&
				shallow(draftSettingsRef.current, settings);
			creatingRef.current = true;
			let createdId: number | null = null;
			try {
				createdId = await onEnsureSession(settings, stillSelected);
			} catch (e) {
				console.error('ensureSession failed:', e);
				toast.error(`创建会话失败：${String(e)}`);
			} finally {
				creatingRef.current = false;
			}
			if (!createdId) {
				if (sessionKey && !stillSelected()) {
					return preserveDraft(sessionKey, { text, attachments, settings });
				}
				return restoreDraft();
			}
			if (draftSettingsRef.current === settings) draftSettingsRef.current = {};
			targetSession = { root: steerSession.root, id: createdId };
			const createdKey = `${targetSession.root}:${targetSession.id}`;
			if (
				blockedRef.current ||
				(sessionKeyRef.current !== sessionKey &&
					sessionKeyRef.current !== createdKey)
			) {
				restoreDraft(createdKey);
				return;
			}
		}
		try {
			if (streaming && edit) {
				const items = insertAt(edit.remaining, edit.index, payload);
				if (!(await pushQueued(edit.remaining, items))) return;
			} else if (streaming) {
				await agent.enqueue(payload, targetSession);
			} else {
				await agent.sendPrompt(payload, targetSession);
			}
		} catch (e) {
			console.error('agent_cmd failed:', e);
			toast.error(
				e instanceof agent.UnconfirmedRequest
					? e.message
					: (streaming ? '入队失败：' : '发送失败：') +
							(e instanceof Error ? e.message : String(e))
			);
			restoreDraft(
				startedInDraft
					? `${targetSession.root}:${targetSession.id}`
					: sessionKey
			);
			return;
		}
		if (edit && sessionKeyRef.current === sessionKey) {
			editSeq.current++;
			setEditing(null);
			setText(edit.stash.text);
			setAttachments(edit.stash.attachments);
		}
	};

	/** Promote a queued draft to a live Steer — delivered mid-turn. */
	const steerNow = async (i: number) => {
		const item = shown[i];
		if (!canSteer(item)) return;
		if (onSendBlocked) return onSendBlocked();
		const store = useAgentStore.getState();
		store.addPendingSteer(steerSession.root, steerSession.id, item);
		try {
			await agent.promoteQueued(shown, i, steerSession, view.queueRevision);
		} catch (e) {
			store.dropPendingSteer(steerSession.root, steerSession.id, item);
			toast.error(
				e instanceof agent.UnconfirmedRequest
					? e.message
					: '插话失败：' + String(e)
			);
		}
	};

	const removeQueued = (i: number) =>
		pushQueued(
			shown,
			shown.filter((_, j) => j !== i)
		);

	const clearQueued = () => pushQueued(shown, []);

	// Drag-to-reorder — pointer-based, NOT HTML5 DnD: WebKitGTK (Linux
	// webview) never fires dragstart/drop reliably. pointerdown on the grip
	// arms the drag; a window listener converts pointer Y into an insertion
	// index via row midpoints and reorders LIVE — the list is its own preview.
	const [drag, setDrag] = useState<{
		index: number;
		pointerId: number;
		expected: string[];
		order: string[];
		target: typeof steerSession;
	} | null>(null);
	const activeDrag = drag?.target === steerSession ? drag : null;
	const dragIdx = activeDrag?.index;
	const shown = activeDrag?.order ?? queued;
	const rowRefs = useRef<Map<number, HTMLDivElement>>(new Map());

	useEffect(() => {
		if (!activeDrag) return;
		const { index: dragIdx, pointerId, expected, order: list } = activeDrag;
		const onMove = (e: PointerEvent) => {
			if (e.pointerId !== pointerId) return;
			// Insertion index = number of row midpoints above the pointer; after
			// removing the dragged row the index shifts down by one if it was
			// below the drag origin.
			let target = list.length;
			for (let idx = 0; idx < list.length; idx++) {
				const el = rowRefs.current.get(idx);
				if (!el) continue;
				const r = el.getBoundingClientRect();
				if (e.clientY < r.top + r.height / 2) {
					target = idx;
					break;
				}
			}
			const to = target > dragIdx ? target - 1 : target;
			if (to !== dragIdx && to >= 0 && to < list.length) {
				const next = [...list];
				const [m] = next.splice(dragIdx, 1);
				next.splice(to, 0, m);
				setDrag({ ...activeDrag, order: next, index: to });
			}
		};
		const onEnd = (e: PointerEvent) => {
			if (e.pointerId !== pointerId) return;
			setDrag(null);
			if (e.type === 'pointerup' && list.some((q, i) => q !== expected[i])) {
				void pushQueued(expected, list);
			}
		};
		window.addEventListener('pointermove', onMove);
		window.addEventListener('pointerup', onEnd);
		window.addEventListener('pointercancel', onEnd);
		return () => {
			window.removeEventListener('pointermove', onMove);
			window.removeEventListener('pointerup', onEnd);
			window.removeEventListener('pointercancel', onEnd);
		};
	}, [activeDrag, pushQueued]);

	/** 编辑 — the row leaves the kernel queue at once (a copy left behind would
	 *  drain as its own turn while the user is still editing it), and its text
	 *  and files load into the composer. Files are re-read so the chips show
	 *  current content; one that can no longer be read drops out. */
	const beginEditQueued = async (i: number) => {
		const payload = shown[i];
		if (editing || payload === undefined) return;
		const remaining = shown.filter((_, j) => j !== i);
		const generation = editSeq.current;
		if (!(await pushQueued(shown, remaining))) return;
		if (
			generation !== editSeq.current ||
			sessionKeyRef.current !== sessionKey
		) {
			// This removal consumed exactly one revision. Never undo a later
			// edit from another window, even when the list now looks identical.
			const next =
				view.queueRevision == null ? undefined : view.queueRevision + 1;
			if (!(await pushQueued(remaining, shown, next)) && sessionKey) {
				preserveDraft(sessionKey, { text: payload, attachments: [] });
			}
			return;
		}
		const draft = draftRef.current;
		const seq = ++editSeq.current;
		setEditing({
			index: i,
			payload,
			remaining,
			stash: draft,
		});
		const parts = splitQueuedPayload(payload);
		setText(parts.text);
		setAttachments([]);
		void Promise.all(
			parts.paths.map((p) => agent.readAttachment(p.path).catch(() => null))
		).then((loaded) => {
			if (editSeq.current !== seq) return;
			const found = loaded.filter((a): a is Attachment => a != null);
			setAttachments((prev) => [
				...found,
				...prev.filter((a) => !found.some((f) => f.path === a.path)),
			]);
		});
	};

	/** 取消编辑 — the original payload goes back to its old slot (clamped by
	 *  `insertAt`), and the composer returns to the pre-edit draft. */
	const cancelEdit = async () => {
		if (!editing) return;
		const seq = editSeq.current;
		const items = insertAt(editing.remaining, editing.index, editing.payload);
		if (!(await pushQueued(editing.remaining, items))) return;
		if (seq !== editSeq.current) return;
		editSeq.current++;
		setEditing(null);
		setText(editing.stash.text);
		setAttachments(editing.stash.attachments);
	};

	/** Alt+↑ — the keyboard path for "edit what I just queued": the LAST parked
	 *  prompt takes the same route as its 编辑 button. */
	const popQueuedToDraft = (): boolean => {
		if (editing || shown.length === 0) return false;
		// Only from an empty draft — pulling a parked prompt over text the user is
		// typing would bury that text under it.
		if (text.trim() !== '' || attachments.length > 0) return false;
		beginEditQueued(shown.length - 1);
		return true;
	};

	const cancel = async () => {
		try {
			await agent.cancelTurn(steerSession);
		} catch (error) {
			toast.error(String(error));
		}
	};

	// Several engines can be parked at once. Hide each answered request
	// immediately, even before the corresponding tool finishes.
	const decidedRef = useRef(new Set<number>());
	const [answered, setAnswered] = useState(decidedRef.current);
	const remember = useCallback((id: number, accepted = true) => {
		const next = new Set(decidedRef.current);
		if (accepted) next.add(id);
		else next.delete(id);
		decidedRef.current = next;
		setAnswered(next);
	}, []);
	const pending = pendingApprovalOf(view, answered);
	const hasRequests =
		pending != null || (answered.size > 0 && pendingApprovalOf(view) !== null);
	useEffect(() => {
		if (!hasRequests && decidedRef.current.size) {
			decidedRef.current = new Set();
			setAnswered(decidedRef.current);
		}
	}, [hasRequests]);
	useEffect(() => {
		decidedRef.current = new Set();
		setAnswered(decidedRef.current);
	}, [sessionKey]);
	const question =
		view.pendingQuestion && view.pendingQuestion.requestId !== answeredId
			? view.pendingQuestion
			: null;

	const answerQuestion = async (text: string) => {
		const q = question;
		const t = text.trim();
		if (!q || !t) return;
		setAnsweredId(q.requestId);
		try {
			await agent.answerQuestion(steerSession, q.requestId, t);
		} catch (e) {
			console.error('answerQuestion failed:', e);
			toast.error(typeof e === 'string' ? e : '回答未送达，请重试');
			setAnsweredId(null);
		}
	};

	const latestTodos = useMemo(
		() => (showTodos ? extractLatestTodos(view.items) : null),
		[showTodos, view.items]
	);
	const hasActiveTodos =
		latestTodos && latestTodos.doneCount < latestTodos.totalCount;

	const decide = async (approved: boolean, action?: string) => {
		const req = pending;
		// The ref guards re-entry from a stale closure (the dialog's own close
		// handler); `pending` alone would let a deny overwrite the click's verdict.
		if (!req || decidedRef.current.has(req.requestId)) return;
		remember(req.requestId);
		try {
			if (req.childId != null)
				await agent.decideChildTool(
					steerSession,
					req.childId,
					req.requestId,
					approved,
					action
				);
			else
				await agent.decideTool(steerSession, req.requestId, approved, action);
		} catch (e) {
			console.error('decideTool failed:', e);
			remember(req.requestId, false);
			// A verdict that never reached the kernel leaves the turn parked until
			// its 300 s timeout — say so instead of looking like a dead button. The
			// shell names the real cause when it has one (the request was already
			// answered, or another session is the one waiting), so relay it.
			toast.error(typeof e === 'string' && e ? e : '审批未送达，请重试');
		}
	};

	// Computer-use approvals live in a modal — not the input strip — because
	// the grant is scoped differently: "本轮允许" whitelists the tool for the
	// rest of the current task (computer calls are inherently multi-action, so
	// re-prompting on every click/type would defeat the flow), then resolves
	// THIS pending call in one motion. The kernel ends the grant when the turn
	// does, and `launch` is never covered by it.
	const isComputerApproval =
		pending?.childId == null && pending?.toolName === 'computer';
	const decideComputerSession = async () => {
		const req = pending;
		if (!req || decidedRef.current.has(req.requestId)) return;
		remember(req.requestId);
		try {
			await agent.approveSessionTool(steerSession, req.requestId, 'computer');
		} catch (e) {
			console.error('approveSessionTool/decideTool failed:', e);
			remember(req.requestId, false);
			toast.error('审批未送达，请重试');
		}
	};

	const modeSeq = useRef(0);
	const switchMode = async (m: string) => {
		if (draftMode) {
			draftSettingsRef.current = {
				...draftSettingsRef.current,
				permissionMode: m,
			};
			setMode(m);
			return;
		}
		const key = sessionKeyRef.current;
		const seq = ++modeSeq.current;
		try {
			await agent.setPermissionMode(steerSession, m);
			if (key !== sessionKeyRef.current || seq !== modeSeq.current) return;
			setMode(m);
			void fetchModels(key);
		} catch (e) {
			if (key !== sessionKeyRef.current || seq !== modeSeq.current) return;
			console.error('setPermissionMode failed:', e);
			toast.error(String(e));
			void fetchModels(sessionKeyRef.current);
		}
	};

	const switchAgentMode = async (m: string) => {
		setAgentMode(m);
		if (draftMode) {
			draftSettingsRef.current = {
				...draftSettingsRef.current,
				agentMode: m,
			};
			return;
		}
		try {
			await agent.setAgentMode(steerSession, m);
		} catch (e) {
			console.error('setAgentMode failed:', e);
			toast.error(String(e));
			void fetchModels(sessionKeyRef.current);
		}
	};

	const modeLabel =
		PERMISSION_MODES.find((m) => m.value === mode)?.label ?? '默认';
	const agentModeLabel =
		AGENT_MODES.find((m) => m.value === agentMode)?.label ?? '构建';

	// Plan → build handoff: a finished plan-mode turn ends on an assistant
	// block (the plan). Approving flips to build and feeds the plan back as
	// the execution instruction — Claude Code's exit-plan-mode flow. `agentMode`
	// is the ACTIVE session's mode (refreshed per session above), so the strip
	// only exists in the session that actually ran the plan — and only when the
	// turn ended on a `submit_plan` card, not on any assistant message.
	// The strip keys off the last DECISION item — system notices (model
	// switch, thinking level, permission mode) and compaction statuses land
	// after the plan without deciding anything, so a naive last-item check
	// kills the approval strip the moment the user swaps models to execute.
	// Only a new prompt or a fresh assistant answer supersedes a pending plan.
	let lastPlan: PlanPayload | undefined;
	for (let i = view.items.length - 1; i >= 0; i--) {
		const it = view.items[i];
		if (it.kind === 'user' || it.kind === 'assistant') break;
		if (it.kind === 'plan') {
			lastPlan = it.plan;
			break;
		}
	}
	const planReady =
		agentMode === 'plan' && !streaming && lastPlan !== undefined;
	const approvePlan = async () => {
		if (!lastPlan) return;
		if (onSendBlocked) return onSendBlocked();
		await switchAgentMode('build');
		if (sessionKeyRef.current !== sessionKey || blockedRef.current) return;
		try {
			// The serialized plan rides the approval prompt — the build turn gets
			// the exact steps, not a pointer at scrollback.
			await agent.sendPrompt(
				`计划已批准 — 按以下方案执行：\n\n${planToMarkdown(lastPlan)}`,
				steerSession
			);
		} catch (e) {
			toast.error(e instanceof Error ? e.message : String(e));
		}
	};
	const discardPlan = async () => {
		// Drop the plan and leave plan mode — no execution instruction follows.
		await switchAgentMode('build');
	};
	const copyPlan = async () => {
		if (!lastPlan) return;
		try {
			await navigator.clipboard.writeText(planToMarkdown(lastPlan));
			toast.success('计划已复制');
		} catch {
			toast.error('复制失败');
		}
	};
	const revisePlan = () => {
		const el = document.querySelector<HTMLTextAreaElement>(
			'textarea[data-composer]'
		);
		el?.focus();
	};

	const hasTray =
		planReady ||
		(pending && !isComputerApproval) ||
		question ||
		hasActiveTodos ||
		queued.length > 0 ||
		pendingSteers.length > 0;

	const editingBanner = editing ? (
		/* The edited prompt lives inside the composer card itself rather than
       staying attached to the queue list above. */
		<div
			data-editing-banner=""
			className={cn(
				`border-hairline text-text-secondary -mx-3 -mt-3 mb-0.5 flex
					items-center gap-2 border-b
					bg-[color-mix(in_srgb,var(--husk-panel)_60%,transparent)] px-3 py-1.5
					text-[11.5px] select-none`,
				hasTray ? 'rounded-t-[17px]' : 'rounded-t-[21px]'
			)}
		>
			<PenLine
				aria-hidden="true"
				className="text-text-muted size-3.5 shrink-0"
			/>
			<span className="min-w-0 flex-1 truncate">
				正在编辑第 {editing.index + 1} 条排队消息
			</span>
			<Button
				type="button"
				variant="ghost"
				size="sm"
				className="text-text-secondary hover:text-text-primary h-6 shrink-0
					cursor-pointer px-2 text-[11px]"
				onClick={cancelEdit}
			>
				取消编辑
			</Button>
		</div>
	) : null;

	return (
		<TooltipProvider delayDuration={300}>
			<ConfirmDialog
				open={confirmation !== null}
				onOpenChange={(open) => !open && setConfirmation(null)}
				title={
					confirmation === '/clear'
						? '清空当前会话？'
						: '撤销上一轮的文件修改？'
				}
				description={
					confirmation === '/clear'
						? '这会删除当前会话的全部消息，无法恢复。'
						: '将恢复上一轮修改前的文件，删除该轮新建的文件。已被外部修改的文件会跳过。'
				}
				confirmLabel={confirmation === '/clear' ? '清空' : '撤销'}
				onConfirm={() => confirmation && void submit(confirmation)}
			/>
			{/* pl-11 mirrors the stream's rail lane once the rail exists;
          an empty session keeps symmetric padding. */}
			<div
				data-draft-session={draftMode || undefined}
				className={cn(
					'pointer-events-none w-full pr-4 pb-6 select-none',
					view.items.length > 0 || view.streaming ? 'pl-11' : 'pl-4'
				)}
			>
				<div
					className="pointer-events-auto mx-auto flex w-full max-w-3xl flex-col
						gap-2"
				>
					{hasTray ? (
						/* Keep session controls and queued messages attached to the prompt. */
						<div
							className="bg-panel flex w-full flex-col gap-2 rounded-[24px]
								pt-2.5 shadow-[0_2px_12px_rgba(0,0,0,0.025)]"
						>
							{planReady ? (
								/* Plan → build handoff — approval-strip row grammar
                   (icon · label · detail · primary action). It leads the
                   panel: it is the finished turn's only outstanding decision. */
								<div
									className="flex items-center gap-2 px-3 pt-0.5 text-xs
										font-medium text-neutral-600 select-none"
								>
									<MapIcon className="h-3.5 w-3.5 shrink-0 text-neutral-500" />
									<span className="shrink-0 font-medium text-neutral-800">
										计划已就绪
									</span>
									<span
										className="min-w-0 flex-1 truncate font-normal
											text-neutral-500"
									>
										审核方案，批准后切到构建模式执行
									</span>
									<TooltipSimple content="复制计划">
										<Button
											type="button"
											variant="ghost"
											size="icon-sm"
											className="text-neutral-500 hover:text-neutral-700"
											onClick={() => void copyPlan()}
										>
											<Copy className="h-3 w-3" />
										</Button>
									</TooltipSimple>
									<Button
										size="sm"
										variant="ghost"
										className="h-6 shrink-0 cursor-pointer px-2 text-[11px]
											text-neutral-600 hover:text-neutral-800"
										onClick={() => void discardPlan()}
									>
										放弃
									</Button>
									<Button
										size="sm"
										variant="ghost"
										className="h-6 shrink-0 cursor-pointer px-2 text-[11px]
											text-neutral-600 hover:text-neutral-800"
										onClick={revisePlan}
									>
										修改意见
									</Button>
									<Button
										size="sm"
										className="h-6 shrink-0 cursor-pointer bg-emerald-600 px-2.5
											text-[11px] text-zinc-50 hover:bg-emerald-700"
										onClick={() => void approvePlan()}
									>
										批准并执行
									</Button>
								</div>
							) : null}
							{question ? (
								/* ask_question card — option chips + free-text answer. */
								<div className="flex flex-col gap-2 px-3.5 pt-0.5">
									<div
										className="flex items-start gap-2 text-xs font-medium
											text-neutral-600 select-none"
									>
										<MessagesSquare
											className="mt-0.5 h-3.5 w-3.5 shrink-0 text-neutral-500"
										/>
										<span className="min-w-0 leading-snug text-neutral-800">
											{question.question}
										</span>
									</div>
									{question.options.length > 0 && (
										<div className="flex flex-wrap gap-1.5 pl-5">
											{question.options.map((o) => (
												<TooltipSimple
													key={o.label}
													content={o.description || o.label}
													side="top"
													sideOffset={6}
												>
													<Button
														type="button"
														variant="outline"
														size="sm"
														className="h-7 cursor-pointer px-2.5 text-[12px]
															text-neutral-800"
														onClick={() => void answerQuestion(o.label)}
													>
														{o.label}
													</Button>
												</TooltipSimple>
											))}
										</div>
									)}
									<div className="flex items-center gap-2 pl-5">
										<Input
											value={questionInput}
											onChange={(e) => setQuestionInput(e.target.value)}
											onKeyDown={(e) => {
												if (isImeKeyDown(e.nativeEvent)) return;
												if (e.key === 'Enter') {
													void answerQuestion(questionInput);
												}
											}}
											placeholder="自定义回答…"
											className="h-7 min-w-0 flex-1 rounded-lg px-2.5 py-0
												text-[12px]"
										/>
										<Button
											size="sm"
											disabled={!questionInput.trim()}
											className="h-7 shrink-0 cursor-pointer bg-neutral-900
												px-2.5 text-[11px] text-white hover:bg-neutral-800
												disabled:opacity-40"
											onClick={() => void answerQuestion(questionInput)}
										>
											回复
										</Button>
									</div>
								</div>
							) : null}

							{pending && !isComputerApproval ? (
								/* Priority 1: Permission approval strip — computer-use
                   approvals route to the modal dialog (different grant
                   semantics, doesn't belong in the input accessory row). */
								<div
									className="flex items-center gap-2 px-3 pt-0.5 text-xs
										font-medium text-neutral-600 select-none"
								>
									<span className="flex shrink-0 items-center text-neutral-500">
										{toolIcon(pending.toolName)}
									</span>
									<span className="shrink-0 font-medium text-neutral-800">
										{pending.childId != null
											? '子代理 #' + pending.childId + ' · '
											: null}
										{approvalReason(pending.reason) ??
											(pending.actions?.length ? '需要访问' : '允许执行')}
									</span>
									<TooltipSimple
										content={
											<div
												className="max-h-64 max-w-xl overflow-y-auto font-mono
													text-xs leading-relaxed break-all whitespace-pre-wrap
													select-text"
											>
												{pending.diff || pending.args || pending.toolName}
											</div>
										}
										side="top"
										sideOffset={8}
										className="max-w-xl p-2.5 shadow-xl select-text"
									>
										<span
											className="min-w-0 flex-1 cursor-pointer truncate rounded
												border
												border-[color-mix(in_srgb,var(--husk-black)_6%,transparent)]
												bg-[color-mix(in_srgb,var(--husk-black)_4%,transparent)]
												px-2 py-0.5 font-mono text-[11px] text-neutral-600
												transition-colors
												hover:bg-[color-mix(in_srgb,var(--husk-black)_7%,transparent)]"
										>
											{pending.args ||
												pending.diff ||
												displayToolLabel(pending.toolName)}
										</span>
									</TooltipSimple>
									{/* A refusal the host can turn into a grant offers that
                      grant here. One click associates the directory AND lets
                      the same call run again — the kernel retries the tool, so
                      the model doesn't spend a round trip on it. A card with no
                      actions keeps the plain 允许/拒绝 pair. */}
									{pending.actions?.length ? (
										pending.actions.map((a) => (
											<TooltipSimple
												key={a.id}
												content={a.description || a.label}
												side="top"
												sideOffset={8}
											>
												<Button
													size="sm"
													className="h-6 shrink-0 cursor-pointer bg-emerald-600
														px-2.5 text-[11px] text-zinc-50
														hover:bg-emerald-700"
													onClick={() => void decide(true, a.id)}
												>
													{a.label}
												</Button>
											</TooltipSimple>
										))
									) : (
										<Button
											size="sm"
											className="h-6 shrink-0 cursor-pointer bg-emerald-600
												px-2.5 text-[11px] text-zinc-50 hover:bg-emerald-700"
											onClick={() => void decide(true)}
										>
											允许
										</Button>
									)}
									<Button
										size="sm"
										variant="outline"
										className="h-6 shrink-0 cursor-pointer border-neutral-300
											px-2.5 text-[11px] text-neutral-600 hover:bg-neutral-200"
										onClick={() => void decide(false)}
									>
										拒绝
									</Button>
								</div>
							) : null}

							{!pending && hasActiveTodos ? (
								/* Attached Todo List Strip */
								<div className="flex flex-col gap-1.5 px-3 pt-0.5">
									<div
										className="flex items-center justify-between text-xs
											font-medium text-neutral-600 select-none"
									>
										<div className="flex min-w-0 items-center gap-2">
											<ListCheck
												className="h-3.5 w-3.5 shrink-0 text-emerald-600
													dark:text-emerald-400"
											/>
											<span
												className="shrink-0 text-xs font-medium
													text-neutral-800"
											>
												任务清单
											</span>
											<TodoProgress
												done={latestTodos.doneCount}
												total={latestTodos.totalCount}
											/>
											<span
												className="shrink-0 font-mono text-[11px]
													text-neutral-500"
											>
												{latestTodos.doneCount}/{latestTodos.totalCount} (
												{Math.round(
													(latestTodos.doneCount / latestTodos.totalCount) * 100
												)}
												%)
											</span>
										</div>

										<TooltipSimple
											content={todoCollapsed ? '展开任务列表' : '折叠任务列表'}
											side="top"
										>
											<Button
												variant="ghost"
												size="icon-sm"
												onClick={() => setTodoCollapsed((prev) => !prev)}
												className="h-6 w-6 cursor-pointer text-neutral-500
													hover:text-neutral-700"
											>
												<ChevronDown
													className={cn(
														`h-3.5 w-3.5 transition-transform duration-250
															ease-out`,
														todoCollapsed ? '-rotate-90' : 'rotate-0'
													)}
												/>
											</Button>
										</TooltipSimple>
									</div>

									<div
										className="grid w-full
											transition-[grid-template-rows,opacity] duration-250
											ease-out"
										style={{
											gridTemplateRows: todoCollapsed ? '0fr' : '1fr',
											opacity: todoCollapsed ? 0 : 1,
										}}
									>
										<div className="min-h-0 w-full overflow-hidden">
											<div
												className="flex max-h-[140px] flex-col gap-1
													overflow-y-auto pt-1 pb-1"
											>
												{latestTodos.items.map((item) => (
													<div
														key={item.label}
														className={cn(
															'flex items-center gap-2 px-1 py-0.5 text-xs',
															item.depth > 0 && 'ml-4',
															item.status === 'completed'
																? 'text-neutral-500'
																: 'text-neutral-700'
														)}
													>
														<span
															className="flex h-4 w-3.5 shrink-0 items-center
																justify-center"
														>
															<TodoStatusMark status={item.status} />
														</span>
														<span
															className="shrink-0 font-mono text-[10.5px]
																text-neutral-500 select-none"
														>
															#{item.label}
														</span>
														<span
															className="flex min-w-0 flex-1 items-baseline
																gap-1.5"
														>
															<TruncatedText
																wrapTooltip
																text={item.text}
																side="top"
																className={cn(
																	'min-w-0 truncate',
																	item.status === 'completed' &&
																		'line-through opacity-75'
																)}
															/>
															{item.note && (
																<TruncatedText
																	wrapTooltip
																	text={item.note}
																	side="top"
																	className="min-w-0 truncate text-[10.5px]
																		text-neutral-500"
																/>
															)}
														</span>
													</div>
												))}
											</div>
										</div>
									</div>
								</div>
							) : null}

							{pendingSteers.length > 0 || shown.length > 0 ? (
								/* Steers in flight and the queued follow-ups — one stack of
                   small rows. The list scrolls past a few items so a long queue
                   cannot push the composer off screen. */
								<div className="flex flex-col gap-1.5 px-3 pt-0.5">
									{shown.length > 0 ? (
										<div className="flex items-center gap-2 select-none">
											<ListOrdered
												aria-hidden="true"
												className="text-text-muted size-3.5 shrink-0"
											/>
											<span className="text-text-primary text-xs font-medium">
												排队消息
											</span>
											<span
												className="border-hairline bg-card text-text-secondary
													rounded-full border px-1.5 font-mono text-[10.5px]
													leading-4 tabular-nums"
											>
												{shown.length}
											</span>
											<span
												className="text-text-muted min-w-0 truncate text-[11px]"
											>
												回合结束后依次发送
											</span>
											{shown.length >= 2 ? (
												<Button
													type="button"
													variant="ghost"
													size="sm"
													className="text-text-secondary hover:text-text-primary
														ml-auto h-6 cursor-pointer px-2 text-[11px]"
													onClick={clearQueued}
												>
													全部清空
												</Button>
											) : null}
										</div>
									) : null}
									{pendingSteers.map((q, i) => (
										/* Sent, waiting for the host to find it a home — a status
                       row only: no edit, no drag, no send, no delete. */
										<div
											key={`pending-steer-${i}`}
											className="border-hairline bg-card text-text-secondary
												flex items-center gap-2 rounded-md border px-2.5 py-1.5
												text-[12px] select-none"
										>
											<span
												aria-hidden="true"
												className="bg-text-muted h-1.5 w-1.5 shrink-0
													animate-pulse rounded-full motion-reduce:animate-none"
											/>
											<span title={q} className="min-w-0 flex-1 truncate">
												{q.split('\n')[0]}
											</span>
											<span className="text-text-muted shrink-0 text-[11px]">
												等待插入
											</span>
										</div>
									))}
									{shown.length > 0 ? (
										<div
											className="flex max-h-40 flex-col gap-1 overflow-y-auto"
										>
											{shown.map((q, i) => {
												const preview = queuedPreview(q);
												return (
													<div
														key={i}
														ref={(el) => {
															if (el) rowRefs.current.set(i, el);
															else rowRefs.current.delete(i);
														}}
														className={cn(
															`group border-hairline bg-card
																shadow-sidebar-active relative flex min-h-9
																items-center gap-2 rounded-md border py-1.5 pr-2
																pl-2 text-[12px]
																transition-[opacity,border-color]
																hover:border-neutral-300
																motion-reduce:transition-none`,
															dragIdx === i && 'opacity-40'
														)}
													>
														{/* The order number holds the slot; the grip takes it over
                                on hover, when the row can be dragged. */}
														<span
															className="relative flex h-5 w-5 shrink-0
																items-center justify-center"
														>
															<span
																className={cn(
																	`text-text-muted font-mono text-[11px]
																		tabular-nums group-hover:hidden`,
																	dragIdx === i && 'hidden'
																)}
															>
																{i + 1}
															</span>
															<GripVertical
																aria-hidden="true"
																onPointerDown={(e) => {
																	if (activeDrag || e.button !== 0) return;
																	e.preventDefault();
																	setDrag({
																		index: i,
																		pointerId: e.pointerId,
																		expected: queued,
																		order: queued,
																		target: steerSession,
																	});
																}}
																className={cn(
																	`text-text-muted hover:text-text-primary
																		absolute inset-0 m-auto hidden size-3.5
																		cursor-grab touch-none group-hover:block
																		active:cursor-grabbing`,
																	dragIdx === i && 'block'
																)}
															/>
														</span>
														<span
															title={q}
															className="text-text-primary min-w-0 flex-1
																truncate"
														>
															{preview.head || '仅附件'}
														</span>
														{preview.moreLines > 0 ? (
															<span
																className="text-text-muted shrink-0 font-mono
																	text-[10.5px] tabular-nums"
															>
																+{preview.moreLines} 行
															</span>
														) : null}
														{preview.paths.length > 0 ? (
															<span
																className="text-text-secondary flex shrink-0
																	items-center gap-1 text-[10.5px]"
															>
																{preview.paths.slice(0, 2).map((p) => (
																	<span
																		key={p.path}
																		title={p.path}
																		className="border-hairline bg-panel
																			inline-flex max-w-[104px] items-center
																			gap-1 rounded-sm border px-1.5 py-0.5"
																	>
																		{p.kind === 'image' ? (
																			<Image
																				aria-hidden="true"
																				className="size-3 shrink-0"
																			/>
																		) : (
																			<Paperclip
																				aria-hidden="true"
																				className="size-3 shrink-0"
																			/>
																		)}
																		<span className="truncate">{p.name}</span>
																	</span>
																))}
																{preview.paths.length > 2 ? (
																	<span className="text-text-muted tabular-nums">
																		+{preview.paths.length - 2}
																	</span>
																) : null}
															</span>
														) : null}
														{/* Floating action capsule matching ArtifactsList so
                                text keeps full width at rest and buttons never
                                paint a mismatched gradient across the row. */}
														<div
															className="border-hairline shadow-sidebar-active
																pointer-events-none absolute top-1/2 right-1
																flex -translate-y-1/2 items-center gap-0.5
																rounded-lg border p-0.5 opacity-0
																transition-opacity
																group-focus-within:pointer-events-auto
																group-focus-within:opacity-100
																group-hover:pointer-events-auto
																group-hover:opacity-100
																motion-reduce:transition-none"
															style={{
																background:
																	'color-mix(in srgb, var(--husk-card) 96%, transparent)',
															}}
														>
															<TooltipSimple
																content={
																	canSteer(q)
																		? '立即发送（插入当前回合）'
																		: '指令将按队列顺序执行'
																}
															>
																<Button
																	type="button"
																	variant="ghost"
																	size="icon-sm"
																	aria-label="立即发送"
																	disabled={!canSteer(q)}
																	className="text-text-secondary
																		hover:text-text-primary size-6
																		cursor-pointer"
																	onClick={() => void steerNow(i)}
																>
																	<CornerDownRight
																		aria-hidden="true"
																		className="size-3.5"
																	/>
																</Button>
															</TooltipSimple>
															<TooltipSimple
																content={
																	editing
																		? '先完成当前编辑'
																		: '编辑（取回到输入框）'
																}
															>
																<span className="inline-flex">
																	<Button
																		type="button"
																		variant="ghost"
																		size="icon-sm"
																		aria-label="编辑"
																		disabled={editing !== null}
																		className="text-text-secondary
																			hover:text-text-primary size-6
																			cursor-pointer"
																		onClick={() => beginEditQueued(i)}
																	>
																		<PenLine
																			aria-hidden="true"
																			className="size-3.5"
																		/>
																	</Button>
																</span>
															</TooltipSimple>
															<TooltipSimple content="移除">
																<Button
																	type="button"
																	variant="ghost"
																	size="icon-sm"
																	aria-label="移除"
																	className="text-text-secondary
																		hover:text-text-primary size-6
																		cursor-pointer"
																	onClick={() => removeQueued(i)}
																>
																	<X aria-hidden="true" className="size-3.5" />
																</Button>
															</TooltipSimple>
														</div>
													</div>
												);
											})}
										</div>
									) : null}
								</div>
							) : null}

							<div
								className="border-hairline relative flex flex-col gap-2
									rounded-[18px] border bg-white p-3
									shadow-[0_2px_8px_rgba(0,0,0,0.02)]"
							>
								{editingBanner}
								<AttachmentChips
									items={attachments}
									onRemove={(path) =>
										setAttachments((prev) =>
											prev.filter((a) => a.path !== path)
										)
									}
								/>
								<ComposerTextarea
									value={text}
									onChange={setText}
									onSubmit={() => void submit()}
									streaming={streaming}
									onAttachFiles={attachPastedFiles}
									onAttachPath={attachPastedPath}
									onAttachClipboardImage={attachClipboardImage}
									mention={mention}
									mentionIndex={mentionIndex}
									setMentionIndex={setMentionIndex}
									mentionRows={mentionRows}
									mentionStatus={mentionStatus}
									knownMentions={knownFileMentions}
									knownLeadingTokens={knownLeadingTokens}
									onRefreshMention={refreshMention}
									onAcceptMention={acceptMention}
									onDismissMention={() => setMention(null)}
									onPopQueued={popQueuedToDraft}
									onCancelEdit={cancelEdit}
									editing={editing !== null}
									officeMode={officeMode}
								/>

								<ComposerToolbar
									agentMode={agentMode}
									agentModeLabel={agentModeLabel}
									switchAgentMode={switchAgentMode}
									officeMode={officeMode}
									permissionModes={permissionModes}
									modeLabel={modeLabel}
									mode={mode}
									switchMode={switchMode}
									activeModel={activeModel}
									activeProvider={activeProvider}
									models={models}
									onSelectModel={handleSelectModel}
									modelPickerOpen={modelPickerOpen}
									onModelPickerOpenChange={setModelPickerOpen}
									hasReasoning={hasReasoning}
									activeThinkingLevel={activeThinkingLevel}
									activeFastMode={activeFastMode}
									animateFastMode={animateFastMode}
									fastModePending={fastModePending}
									orch={{
										mode: orchMode,
										configured: orchConfigured,
										pending: orchPending,
										animate: animateOrch,
										select: selectOrch,
									}}
									onSelectFastMode={handleSelectFastMode}
									thinkingMap={currentModelObj?.thinking_level_map ?? undefined}
									effectiveThinkingLevels={effectiveThinkingLevels}
									onSelectThinkingLevel={handleSelectThinkingLevel}
									modelConfigured={modelConfigured}
									modelInfoLoading={!modelInfoLoaded}
									streaming={streaming}
									text={text}
									hasAttachments={attachments.length > 0}
									onPick={(kind) => void pick(kind)}
									submit={submit}
									stopChildren={stopChildren}
									cancel={cancel}
								/>
							</div>
						</div>
					) : (
						<div
							className="border-hairline relative flex w-full flex-col gap-2
								rounded-[22px] border bg-white p-3
								shadow-[0_2px_12px_rgba(0,0,0,0.025)] hover:border-neutral-300"
						>
							{editingBanner}
							<AttachmentChips
								items={attachments}
								onRemove={(path) =>
									setAttachments((prev) => prev.filter((a) => a.path !== path))
								}
							/>
							<ComposerTextarea
								value={text}
								onChange={setText}
								onSubmit={() => void submit()}
								streaming={streaming}
								onAttachFiles={attachPastedFiles}
								onAttachPath={attachPastedPath}
								onAttachClipboardImage={attachClipboardImage}
								mention={mention}
								mentionIndex={mentionIndex}
								setMentionIndex={setMentionIndex}
								mentionRows={mentionRows}
								mentionStatus={mentionStatus}
								knownMentions={knownFileMentions}
								knownLeadingTokens={knownLeadingTokens}
								onRefreshMention={refreshMention}
								onAcceptMention={acceptMention}
								onDismissMention={() => setMention(null)}
								onPopQueued={popQueuedToDraft}
								onCancelEdit={cancelEdit}
								editing={editing !== null}
								officeMode={officeMode}
							/>

							<ComposerToolbar
								agentMode={agentMode}
								agentModeLabel={agentModeLabel}
								switchAgentMode={switchAgentMode}
								officeMode={officeMode}
								permissionModes={permissionModes}
								modeLabel={modeLabel}
								mode={mode}
								switchMode={switchMode}
								activeModel={activeModel}
								activeProvider={activeProvider}
								models={models}
								onSelectModel={handleSelectModel}
								modelPickerOpen={modelPickerOpen}
								onModelPickerOpenChange={setModelPickerOpen}
								hasReasoning={hasReasoning}
								activeThinkingLevel={activeThinkingLevel}
								activeFastMode={activeFastMode}
								animateFastMode={animateFastMode}
								fastModePending={fastModePending}
								orch={{
									mode: orchMode,
									configured: orchConfigured,
									pending: orchPending,
									animate: animateOrch,
									select: selectOrch,
								}}
								onSelectFastMode={handleSelectFastMode}
								thinkingMap={currentModelObj?.thinking_level_map ?? undefined}
								effectiveThinkingLevels={effectiveThinkingLevels}
								onSelectThinkingLevel={handleSelectThinkingLevel}
								modelConfigured={modelConfigured}
								modelInfoLoading={!modelInfoLoaded}
								streaming={streaming}
								text={text}
								hasAttachments={attachments.length > 0}
								onPick={(kind) => void pick(kind)}
								submit={submit}
								stopChildren={stopChildren}
								cancel={cancel}
							/>
						</div>
					)}
				</div>
			</div>

			{dragOverlay &&
				typeof document !== 'undefined' &&
				(() => {
					const host = document.querySelector<HTMLElement>(
						'[data-chat-drop-surface]'
					);
					return createPortal(
						<FileDropGuide overlay={dragOverlay} contained={Boolean(host)} />,
						host ?? document.body
					);
				})()}

			{/* Desktop control offers one-call and current-turn grants. */}
			<Dialog
				open={isComputerApproval}
				onOpenChange={(open) => {
					// Click-outside / Esc counts as "deny for now" — the pending
					// approval can't be left hanging or the turn stalls forever.
					if (!open && isComputerApproval) void decide(false);
				}}
			>
				<DialogContent className="max-w-sm">
					<DialogHeader>
						<DialogTitle className="flex items-center gap-2 text-base">
							<Monitor className="h-4 w-4 text-neutral-600" />
							允许使用计算机控制?
						</DialogTitle>
						<DialogDescription>
							Agent 将在你的真实桌面上移动鼠标、点击、打字和截图。
							选择“本轮允许”后，点击与输入不再逐次询问。任务结束、切换权限或点击“停止”时授权失效。
							启动应用仍需单独确认。
						</DialogDescription>
					</DialogHeader>
					{approvalReason(pending?.reason) && (
						<p className="text-xs text-neutral-600">
							{approvalReason(pending?.reason)}
						</p>
					)}
					{(pending?.args || pending?.diff) && (
						<div
							className="rounded-lg border border-neutral-200 bg-neutral-50 px-3
								py-2"
						>
							<div
								className="max-h-32 overflow-y-auto font-mono text-[11px]
									break-all whitespace-pre-wrap text-neutral-600"
							>
								{pending.diff || pending.args}
							</div>
						</div>
					)}
					<DialogFooter className="gap-2">
						<Button
							variant="outline"
							size="sm"
							onClick={() => void decide(false)}
						>
							拒绝
						</Button>
						<Button
							variant="outline"
							size="sm"
							onClick={() => void decide(true)}
						>
							仅本次允许
						</Button>
						<Button
							size="sm"
							onClick={() => void decideComputerSession()}
							className="bg-emerald-600 text-zinc-50 hover:bg-emerald-700"
						>
							本轮允许
						</Button>
					</DialogFooter>
				</DialogContent>
			</Dialog>
		</TooltipProvider>
	);
}

const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;
const DROP_IMAGE_EXT = /\.(png|jpe?g|gif|webp|bmp|tiff?|heic|heif)$/i;

type DragOverlayState = {
	names: string[];
	count: number;
	allImages: boolean;
};

function FileDropGuide({
	overlay,
	contained = false,
}: {
	overlay: DragOverlayState;
	contained?: boolean;
}) {
	const { names, count, allImages } = overlay;
	const itemCount = count || names.length;
	const title = allImages
		? itemCount > 1
			? `松开以添加 ${itemCount} 张图片`
			: '松开以添加图片'
		: itemCount > 1
			? `松开以添加 ${itemCount} 个附件`
			: '松开以添加附件';
	const subtitle =
		names.length === 1
			? names[0]
			: names.length > 1
				? `${names.slice(0, 2).join('、')}${names.length > 2 ? ` 等 ${names.length} 项` : ''}`
				: null;
	return (
		<div
			role="status"
			aria-live="polite"
			data-file-drop-guide=""
			className={cn(
				`animate-in fade-in-0 pointer-events-none z-50 flex items-center
				justify-center bg-[color-mix(in_srgb,var(--husk-bg)_60%,transparent)]
				duration-150 motion-reduce:animate-none`,
				contained ? 'absolute inset-0 pb-14' : 'fixed inset-0'
			)}
		>
			<div
				aria-hidden="true"
				className="pointer-events-none absolute inset-3 rounded-[20px] border
					border-dashed
					border-[color-mix(in_srgb,var(--husk-fg)_16%,transparent)]"
			/>
			<div
				className={cn(
					SURFACE_OVERLAY,
					`shadow-popup animate-in zoom-in-95 relative flex max-w-xs
					items-center gap-3 rounded-[18px] px-4 duration-150 ease-out
					motion-reduce:animate-none`,
					subtitle ? 'py-3' : 'py-2.5'
				)}
			>
				<span
					className={cn(
						SUBTLE_BORDER,
						`flex size-8 shrink-0 items-center justify-center rounded-[10px]
						border bg-[var(--husk-subtle-surface-hover)] text-neutral-700`
					)}
				>
					{allImages ? (
						<ImageIcon className="size-4" aria-hidden="true" />
					) : (
						<Paperclip className="size-4" aria-hidden="true" />
					)}
				</span>
				<div className="min-w-0">
					<div className="text-[13px] leading-5 font-medium text-neutral-900">
						{title}
					</div>
					{subtitle && (
						<div className="text-text-muted truncate text-[11.5px] leading-4">
							{subtitle}
						</div>
					)}
				</div>
			</div>
		</div>
	);
}

/** Textarea + mention popup — owns the `@`/`/`/`$` detection and keyboard
 * nav, reports the final text upward. Extracted so both composer layouts
 * (plain + with-banner) share one implementation. */
/** Files carried by a paste. WebKit hands a clipboard image over as an
 * `items` entry with `kind: "file"`; a file copied in a file manager may
 * arrive as `files` instead. Anything else (plain text, `text/uri-list`)
 * goes through the path fallback below. */
function pastedFiles(dt: DataTransfer): File[] {
	const out: File[] = [];
	for (const item of Array.from(dt.items ?? [])) {
		if (item.kind !== 'file') continue;
		const file = item.getAsFile();
		if (file) out.push(file);
	}
	if (out.length === 0) {
		for (const file of Array.from(dt.files ?? [])) out.push(file);
	}
	return out;
}

/** Extensions worth intercepting — mirrors the `+` picker's filter lists so
 * paste and pick accept the same kinds of file. */
const ATTACHABLE_EXT =
	/\.(png|jpe?g|gif|webp|bmp|svg|pdf|txt|md|markdown|json|ya?ml|toml|csv|log|rs|ts|tsx|js|jsx|py|go|c|cc|cpp|h|hpp|css|html|sh|sql|ini|conf)$/i;

/** A pasted string that is *only* a path to an attachable file — not prose
 * that happens to mention one, and not multi-line text. Absolute POSIX and
 * Windows paths (including `file://` URIs) only: the kernel cannot expand `~`. */
function loneAttachablePath(raw: string): string | null {
	const text = raw.trim();
	if (!text || text.length > 512 || /[\r\n]/.test(text)) return null;
	let path = text;
	if (text.startsWith('file://')) {
		let stripped = text.slice('file://'.length);
		// Strip localhost host prefix if present (`file://localhost/...`).
		if (stripped.startsWith('localhost/')) {
			stripped = stripped.slice('localhost'.length);
		}
		try {
			path = decodeURIComponent(stripped);
		} catch {
			return null;
		}
		// Windows file URI: `file:///C:/foo.png` → `C:/foo.png`
		if (/^\/[A-Za-z]:[\\/]/.test(path)) {
			path = path.slice(1);
		}
	} else if (/\s/.test(text)) {
		return null;
	}
	const isAbsolute = path.startsWith('/') || /^[A-Za-z]:[\\/]/.test(path);
	if (!isAbsolute) return null;
	return ATTACHABLE_EXT.test(path) ? path : null;
}

/** File → base64 without the `data:` prefix. `readAsDataURL` lets the
 * webview do the encoding — no chunked `String.fromCharCode` and no
 * argument-limit risk on a multi-MB screenshot. */
function fileToBase64(file: File): Promise<string> {
	return new Promise((resolve, reject) => {
		const reader = new FileReader();
		reader.onerror = () =>
			reject(reader.error ?? new Error('clipboard read failed'));
		reader.onload = () => {
			const url = String(reader.result ?? '');
			const comma = url.indexOf(',');
			if (comma < 0) reject(new Error('clipboard read failed'));
			else resolve(url.slice(comma + 1));
		};
		reader.readAsDataURL(file);
	});
}

/** Last-resort clipboard read for the paste path where the event advertises
 * `Files` but exposes none — the async clipboard API is the only way to reach
 * the bytes then. Quiet on failure: a denied/absent API is not a user-facing
 * error, it just means this paste can't be attached. */
async function clipboardImages(): Promise<File[]> {
	if (!navigator.clipboard?.read) return [];
	try {
		const items = await navigator.clipboard.read();
		const out: File[] = [];
		for (const item of items) {
			const type = item.types.find((t) => t.startsWith('image/'));
			if (!type) continue;
			const blob = await item.getType(type);
			const ext = type.split('/')[1] || 'png';
			// `window.File` — the bare name is the keyline icon imported at the top.
			out.push(new window.File([blob], `clipboard.${ext}`, { type }));
		}
		return out;
	} catch {
		return [];
	}
}

function ComposerTextarea({
	value,
	onChange,
	onSubmit,
	streaming,
	onAttachFiles,
	onAttachPath,
	onAttachClipboardImage,
	mention,
	mentionIndex,
	setMentionIndex,
	mentionRows,
	mentionStatus,
	knownMentions,
	knownLeadingTokens,
	onRefreshMention,
	onAcceptMention,
	onDismissMention,
	onPopQueued,
	onCancelEdit,
	editing,
	officeMode,
}: {
	value: string;
	onChange: (v: string) => void;
	onSubmit: () => void;
	streaming: boolean;
	/** Clipboard blobs (images, screenshots, copied files) — no path exists,
	 * so the parent stages the bytes. */
	onAttachFiles: (files: File[]) => void;
	/** A pasted path that may point at an attachable file; resolves false when
	 * it doesn't, and the paste is then inserted as plain text. */
	onAttachPath: (path: string) => Promise<boolean>;
	/** Read the system clipboard's image (Ctrl+V, menu) — `true` when invoked
	 * from the menu, where an empty clipboard deserves a hint. */
	onAttachClipboardImage: (announce: boolean) => void;
	mention: { trigger: '@' | '/' | '$'; query: string; start: number } | null;
	mentionIndex: number;
	setMentionIndex: (i: number) => void;
	mentionRows: MentionRow[];
	mentionStatus?: 'loading' | 'error';
	knownMentions?: readonly string[];
	knownLeadingTokens?: KnownLeadingTokens;
	onRefreshMention: (value: string, caret: number) => void;
	onAcceptMention: (row: MentionRow) => void;
	onDismissMention: () => void;
	/** Alt+↑ on an empty composer pulls the newest parked prompt back into the
	 *  composer for editing — false when there is nothing to pull. */
	onPopQueued: () => boolean;
	/** Esc while editing a queued prompt cancels the edit (only consumed when
	 *  no mention popup is open). */
	onCancelEdit: () => void;
	editing: boolean;
	/** 工作 mode — mention triggers are off, so the placeholder drops the
	 *  `@`/`/`/`$` grammar hints. */
	officeMode?: boolean;
}) {
	const mirrorRef = useRef<HTMLDivElement>(null);
	const taRef = useRef<HTMLTextAreaElement | null>(null);
	const valueRef = useRef(value);
	valueRef.current = value;
	const linuxPasteTimerRef = useRef<number | null>(null);
	useEffect(
		() => () => {
			if (linuxPasteTimerRef.current !== null) {
				window.clearTimeout(linuxPasteTimerRef.current);
			}
		},
		[]
	);
	// Drives the menu's 剪切/复制 enabled state — the textarea has no other
	// reason to re-render on a selection change.
	const [hasSelection, setHasSelection] = useState(false);
	// Viewport point of the right-click that opened the composer menu.
	const [menuPoint, setMenuPoint] = useState<{ x: number; y: number } | null>(
		null
	);
	const open = mention !== null;
	const listId = useId();
	const hasOptions = open && mentionRows.length > 0;
	const leading = officeMode
		? null
		: splitLeadingToken(value, knownLeadingTokens);
	const rawPrefix = leading?.raw ?? '';
	const prefixLen = rawPrefix.length;
	const displayValue = leading ? leading.rest : value;

	/** Replace the current selection with `snippet` and put the caret after it —
	 * the textarea is controlled, so this is the only way to insert. */
	const insertAtCaret = (snippet: string) => {
		const el = taRef.current;
		const start = prefixLen + (el?.selectionStart ?? displayValue.length);
		const end = prefixLen + (el?.selectionEnd ?? start - prefixLen);
		onChange(value.slice(0, start) + snippet + value.slice(end));
		requestAnimationFrame(() => {
			el?.focus();
			const pos = start - prefixLen + snippet.length;
			el?.setSelectionRange(pos, pos);
		});
	};

	const cutSelection = async () => {
		const el = taRef.current;
		if (!el) return;
		const start = el.selectionStart ?? 0;
		const end = el.selectionEnd ?? start;
		if (start === end) return;
		try {
			await navigator.clipboard.writeText(displayValue.slice(start, end));
		} catch {
			// Clipboard unavailable — still cut, so the menu item isn't a no-op.
		}
		onChange(
			rawPrefix + displayValue.slice(0, start) + displayValue.slice(end)
		);
		requestAnimationFrame(() => {
			el.focus();
			el.setSelectionRange(start, start);
		});
	};

	const copySelection = async () => {
		const el = taRef.current;
		if (!el) return;
		const start = el.selectionStart ?? 0;
		const end = el.selectionEnd ?? start;
		if (start === end) return;
		try {
			await navigator.clipboard.writeText(displayValue.slice(start, end));
		} catch (e) {
			console.error('copy failed:', e);
		}
	};

	const pasteText = async () => {
		const clip = await agent.pasteClipboardText().catch(() => null);
		if (clip?.text) insertAtCaret(clip.text);
	};

	// Auto-grow — the textarea starts one line tall and stretches with
	// content up to 180px, then scrolls. The mirror is `absolute inset-0`
	// on the same relative wrapper, so it follows the height for free;
	// scroll sync still rides `onScroll` below.
	const MAX_HEIGHT = 180;
	useLayoutEffect(() => {
		const el = taRef.current;
		if (!el) return;
		el.style.height = '0px';
		const next = Math.min(el.scrollHeight, MAX_HEIGHT);
		el.style.height = `${Math.max(next, 42)}px`;
		el.style.overflowY = el.scrollHeight > MAX_HEIGHT ? 'auto' : 'hidden';
		// Mirror must track the new top scroll position after the resize.
		if (mirrorRef.current) mirrorRef.current.scrollTop = el.scrollTop;
	}, [displayValue]);

	const LeadingIcon =
		leading?.kind === 'plugin'
			? Plug
			: leading?.kind === 'computer'
				? CursorSparkles
				: leading?.kind === 'browser'
					? Globe
					: leading?.kind === 'skill'
						? Sparkles
						: Terminal;

	return (
		<div>
			{open && (
				<MentionPopup
					id={listId}
					rows={mentionRows}
					status={mentionStatus}
					active={mentionIndex}
					onHighlight={setMentionIndex}
					onPick={onAcceptMention}
				/>
			)}
			{leading && (
				<div className="flex flex-wrap items-center gap-1.5 px-2 pt-1.5 pb-0.5">
					<span
						data-composer-token={leading.token}
						className={cn(
							`inline-flex h-6 max-w-[min(19rem,100%)] items-center gap-1
							rounded-md px-1.5 text-[13px] leading-5 font-medium
							transition-colors select-none`,
							TOKEN_CHIP_SURFACE
						)}
					>
						<LeadingIcon className="size-3.5 shrink-0 opacity-80" />
						<span className="truncate">{leading.label}</span>
						<button
							type="button"
							aria-label={`移除 ${leading.label}`}
							onClick={() => {
								onChange(leading.rest);
								requestAnimationFrame(() => taRef.current?.focus());
							}}
							className="-mr-0.5 ml-0.5 inline-flex size-4 cursor-pointer
								items-center justify-center rounded-sm opacity-60
								transition-opacity hover:opacity-100"
						>
							<X className="size-3" aria-hidden="true" />
						</button>
					</span>
				</div>
			)}
			<div className="relative">
				{/* Mirror layer — see TokenMirror; its box metrics must track the
            Textarea's exactly or the chips drift off the glyphs. */}
				<TokenMirror
					value={displayValue}
					mirrorRef={mirrorRef}
					plain={officeMode}
					knownMentions={knownMentions}
				/>
				<Textarea
					ref={taRef}
					data-composer
					aria-autocomplete="list"
					aria-controls={hasOptions ? listId : undefined}
					aria-activedescendant={
						hasOptions ? `${listId}-${mentionIndex}` : undefined
					}
					onBlur={onDismissMention}
					value={displayValue}
					onContextMenu={(e) => {
						// Owning the right-click here means suppressing the native menu
						// ourselves: the app-wide guard skips editable surfaces, because the
						// other menus' triggers do this inside Radix.
						e.preventDefault();
						setMenuPoint({ x: e.clientX, y: e.clientY });
					}}
					onChange={(e) => {
						const raw = e.target.value;
						const caret = e.target.selectionStart ?? raw.length;
						// Strip leaked ASCII arrow control chars (U+001C..U+001F) that
						// macOS WKWebView can insert for numpad/arrow keys.
						const cleaned = raw.replace(/[\u001c-\u001f]/g, '');
						const strippedBefore =
							cleaned === raw
								? 0
								: raw.slice(0, caret).length -
									raw.slice(0, caret).replace(/[\u001c-\u001f]/g, '').length;
						const next = rawPrefix + cleaned;
						onChange(next);
						onRefreshMention(next, prefixLen + caret - strippedBefore);
					}}
					onScroll={(e) => {
						if (mirrorRef.current) {
							mirrorRef.current.scrollTop = e.currentTarget.scrollTop;
						}
					}}
					onSelect={(e) => {
						const el = e.currentTarget;
						if (el.selectionStart !== el.selectionEnd) onDismissMention();
						else if (el === document.activeElement)
							onRefreshMention(
								rawPrefix + el.value,
								prefixLen + (el.selectionStart ?? el.value.length)
							);
						setHasSelection(
							(el.selectionStart ?? 0) !== (el.selectionEnd ?? 0)
						);
					}}
					onPaste={(e) => {
						if (linuxPasteTimerRef.current !== null) {
							window.clearTimeout(linuxPasteTimerRef.current);
							linuxPasteTimerRef.current = null;
						}
						const dt = e.clipboardData;
						if (import.meta.env.DEV) {
							console.debug('[paste] types:', Array.from(dt?.types ?? []));
						}
						if (!dt) {
							if (isLinux) onAttachClipboardImage(false);
							return;
						}
						const files = pastedFiles(dt);
						if (files.length > 0) {
							// The browser would otherwise drop the blob (or paste a stray
							// filename) — the chip list is the destination.
							e.preventDefault();
							onAttachFiles(files);
							return;
						}
						const text = dt.getData('text/plain');
						const types = Array.from(dt.types ?? []);
						// Some WebKit paths advertise `Files` yet expose nothing on the
						// event (and no text either) — that paste would otherwise do
						// nothing at all.
						if (!text && types.includes('Files')) {
							e.preventDefault();
							void clipboardImages().then((imgs) => {
								if (imgs.length > 0) onAttachFiles(imgs);
								else if (isLinux) onAttachClipboardImage(false);
							});
							return;
						}
						if (!text && isLinux && types.length === 0) {
							onAttachClipboardImage(false);
							return;
						}
						const path = loneAttachablePath(text);
						if (!path) return; // ordinary text paste — leave it to the browser
						// A pasted path is usually a *reference* to a file the user just
						// copied (screenshot tools, pi's `/tmp/pi-clipboard-*.png`). Attach
						// it; if it turns out to be unreadable, type it as the user meant.
						e.preventDefault();
						const snapshot = valueRef.current;
						const start =
							prefixLen +
							(e.currentTarget.selectionStart ?? displayValue.length);
						const end =
							prefixLen + (e.currentTarget.selectionEnd ?? start - prefixLen);
						void onAttachPath(path).then((attached) => {
							if (attached) return;
							const current = valueRef.current;
							if (current === snapshot) {
								onChange(
									`${current.slice(0, start)}${text}${current.slice(end)}`
								);
							} else {
								insertAtCaret(text);
							}
						});
					}}
					onKeyDown={(e) => {
						if (isImeKeyDown(e.nativeEvent)) return;
						if (
							e.key === 'Backspace' &&
							leading &&
							e.currentTarget.selectionStart === 0 &&
							e.currentTarget.selectionEnd === 0
						) {
							e.preventDefault();
							onChange(leading.rest);
							return;
						}
						if (
							isLinux &&
							(e.ctrlKey || e.metaKey) &&
							(e.key === 'v' || e.key === 'V')
						) {
							// WebKitGTK can omit paste events or deliver empty clipboardData
							// for images. Defer the native fallback by one short tick so a
							// real `onPaste` with `files` cancels it instead of attaching the
							// same screenshot twice.
							if (linuxPasteTimerRef.current !== null) {
								window.clearTimeout(linuxPasteTimerRef.current);
							}
							linuxPasteTimerRef.current = window.setTimeout(() => {
								linuxPasteTimerRef.current = null;
								onAttachClipboardImage(false);
							}, 50);
						}
						if (e.altKey && e.key === 'ArrowUp' && !value.trim()) {
							// Codex parity — Alt+↑ on an empty composer pops the newest
							// queued prompt back into the draft for editing.
							const popped = onPopQueued();
							if (popped) {
								e.preventDefault();
								return;
							}
						}
						if (
							open &&
							mentionStatus &&
							!e.shiftKey &&
							(e.key === 'Enter' || e.key === 'Tab')
						) {
							e.preventDefault();
							return;
						}
						if (open && e.key === 'Escape') {
							e.preventDefault();
							onDismissMention();
							return;
						}
						if (
							hasOptions &&
							!e.shiftKey &&
							!e.altKey &&
							!e.metaKey &&
							!e.ctrlKey
						) {
							if (e.key === 'ArrowDown') {
								e.preventDefault();
								setMentionIndex(
									Math.min(mentionIndex + 1, mentionRows.length - 1)
								);
								return;
							}
							if (e.key === 'ArrowUp') {
								e.preventDefault();
								setMentionIndex(Math.max(mentionIndex - 1, 0));
								return;
							}
							if (e.key === 'Enter' || e.key === 'Tab') {
								e.preventDefault();
								const row =
									mentionRows[Math.min(mentionIndex, mentionRows.length - 1)];
								if (row) onAcceptMention(row);
								return;
							}
						}
						if (editing && e.key === 'Escape') {
							e.preventDefault();
							onCancelEdit();
							return;
						}
						if (e.key === 'Enter' && !e.shiftKey) {
							e.preventDefault();
							onSubmit();
						}
					}}
					placeholder={
						leading?.kind === 'computer'
							? '输入要执行的桌面任务…'
							: leading?.kind === 'browser'
								? '输入要执行的网页任务…'
								: leading?.kind === 'skill'
									? '补充说明（可选）…'
									: composerPlaceholder(streaming, officeMode)
					}
					rows={1}
					// `dark:bg-transparent` is load-bearing: the base Textarea carries an opaque
					// dark surface, and a plain `bg-transparent` cannot cancel a `dark:` variant.
					chrome="none"
					className="relative max-h-[180px] min-h-[42px] resize-none
						bg-transparent px-2 pt-1 text-[14px] leading-relaxed
						text-transparent caret-neutral-800 placeholder:truncate
						selection:bg-[color-mix(in_srgb,var(--husk-n300)_70%,transparent)]
						dark:bg-transparent"
				/>
			</div>
			{menuPoint && (
				<ComposerMenu
					point={menuPoint}
					onClose={() => setMenuPoint(null)}
					taRef={taRef}
					hasSelection={hasSelection}
					onCut={cutSelection}
					onCopy={copySelection}
					onPaste={pasteText}
					onSelectAll={() => taRef.current?.select()}
					onPasteImage={() => onAttachClipboardImage(true)}
				/>
			)}
		</div>
	);
}

/** Composer right-click menu, anchored at the click point.
 *
 * Not a Radix ContextMenu: its content hard-codes the submenu placement
 * (`side="right"`, `align="start"`) after the caller's props, so it cannot flip up —
 * in this bottom-anchored input the menu was clamped flush against the window's
 * bottom edge. An anchored DropdownMenu keeps "below the pointer, flip when cramped",
 * with `collisionPadding` off the window edges.
 */
function ComposerMenu({
	point,
	onClose,
	taRef,
	hasSelection,
	onCut,
	onCopy,
	onPaste,
	onSelectAll,
	onPasteImage,
}: {
	point: { x: number; y: number };
	onClose: () => void;
	taRef: React.RefObject<HTMLTextAreaElement | null>;
	hasSelection: boolean;
	onCut: () => void;
	onCopy: () => void;
	onPaste: () => void;
	onSelectAll: () => void;
	onPasteImage: () => void;
}) {
	return (
		<DropdownMenu open onOpenChange={(next) => !next && onClose()}>
			<DropdownMenuTrigger asChild>
				<span
					className="fixed h-0 w-0"
					style={{ left: point.x, top: point.y }}
				/>
			</DropdownMenuTrigger>
			<DropdownMenuContent
				align="start"
				side="bottom"
				sideOffset={6}
				collisionPadding={8}
				className="min-w-[160px]"
				onCloseAutoFocus={(e) => {
					// Radix would focus the 0x0 anchor; the caret belongs in the input.
					e.preventDefault();
					taRef.current?.focus();
				}}
			>
				<DropdownMenuItem
					className="cursor-pointer gap-2 text-xs"
					disabled={!hasSelection}
					onSelect={onCut}
				>
					<Scissors className="h-3.5 w-3.5" />
					剪切
				</DropdownMenuItem>
				<DropdownMenuItem
					className="cursor-pointer gap-2 text-xs"
					disabled={!hasSelection}
					onSelect={onCopy}
				>
					<Copy className="h-3.5 w-3.5" />
					复制
				</DropdownMenuItem>
				<DropdownMenuItem
					className="cursor-pointer gap-2 text-xs"
					onSelect={onPaste}
				>
					<ClipboardPaste className="h-3.5 w-3.5" />
					粘贴
				</DropdownMenuItem>
				<DropdownMenuItem
					className="cursor-pointer gap-2 text-xs"
					onSelect={onSelectAll}
				>
					<TextSelect className="h-3.5 w-3.5" />
					全选
				</DropdownMenuItem>
				<DropdownMenuSeparator />
				<DropdownMenuItem
					className="cursor-pointer gap-2 text-xs"
					onSelect={onPasteImage}
				>
					<ImageIcon className="h-3.5 w-3.5" />
					粘贴图片
				</DropdownMenuItem>
			</DropdownMenuContent>
		</DropdownMenu>
	);
}

function ComposerSendControl({
	streaming,
	canSubmit,
	submit,
	cancel,
}: {
	streaming: boolean;
	canSubmit: boolean;
	submit: () => Promise<void>;
	cancel: () => Promise<void>;
}) {
	if (streaming) {
		return (
			<>
				{canSubmit && (
					<Tooltip>
						<TooltipTrigger asChild>
							<button
								type="button"
								className={cn(
									`flex h-8 w-8 shrink-0 cursor-pointer items-center
									justify-center rounded-full border
									border-[color-mix(in_srgb,var(--husk-n200)_80%,transparent)]
									bg-neutral-100 text-neutral-700 shadow-xs
									transition-[background-color,color,border-color,transform]
									hover:bg-neutral-200 active:scale-95
									motion-reduce:transition-none dark:border-[var(--husk-n300)]
									dark:bg-[var(--husk-hover)]
									dark:hover:bg-[var(--husk-border)]`,
									FOCUS_RING
								)}
								onClick={() => void submit()}
								aria-label="排队发送"
							>
								<ListPlus className="h-4 w-4" />
							</button>
						</TooltipTrigger>
						<TooltipContent side="top">
							排队发送 — 回合结束后自动发出 (Enter)
						</TooltipContent>
					</Tooltip>
				)}
				<Tooltip>
					<TooltipTrigger asChild>
						<button
							type="button"
							className={cn(
								`group relative flex h-8 w-8 shrink-0 cursor-pointer
								items-center justify-center rounded-full border
								border-[color-mix(in_srgb,var(--husk-n200)_80%,transparent)]
								bg-neutral-100 shadow-xs
								transition-[background-color,border-color] hover:bg-neutral-200
								motion-reduce:transition-none dark:border-[var(--husk-n300)]
								dark:bg-[var(--husk-hover)] dark:hover:bg-[var(--husk-border)]`,
								FOCUS_RING
							)}
							onClick={() => void cancel()}
							aria-label="中断回复"
						>
							<Orb
								variant="B5"
								size={16}
								className="text-neutral-800 transition-opacity duration-150
									group-hover:opacity-0"
							/>
							<Square
								className="absolute h-2.5 w-2.5 fill-neutral-800
									text-neutral-800 opacity-0 transition-opacity duration-150
									group-hover:opacity-100"
							/>
						</button>
					</TooltipTrigger>
					<TooltipContent side="top">中断当前回复</TooltipContent>
				</Tooltip>
			</>
		);
	}
	if (canSubmit) {
		return (
			<Tooltip>
				<TooltipTrigger asChild>
					<button
						type="button"
						className={cn(
							`flex h-8 w-8 shrink-0 cursor-pointer items-center justify-center
							rounded-full bg-neutral-900 text-white shadow-xs
							transition-[background-color,transform] hover:bg-black
							active:scale-95 motion-reduce:transition-none`,
							FOCUS_RING
						)}
						onClick={() => void submit()}
						aria-label="发送"
					>
						<ArrowUp className="h-4 w-4" />
					</button>
				</TooltipTrigger>
				<TooltipContent side="top">发送 (Enter)</TooltipContent>
			</Tooltip>
		);
	}
	return (
		<button
			type="button"
			disabled
			className="flex h-8 w-8 shrink-0 cursor-not-allowed items-center
				justify-center rounded-full border
				border-[color-mix(in_srgb,var(--husk-n200)_50%,transparent)]
				bg-neutral-100 text-neutral-300 transition-colors select-none
				dark:border-[var(--husk-border)] dark:bg-[var(--husk-active)]
				dark:text-[var(--husk-focus)]"
			aria-label="无法发送 (请输入内容)"
		>
			<ArrowUp className="h-4 w-4" />
		</button>
	);
}

function ComposerToolbar({
	agentMode,
	agentModeLabel,
	switchAgentMode,
	officeMode,
	permissionModes,
	modeLabel,
	mode,
	switchMode,
	activeModel,
	activeProvider,
	models,
	onSelectModel,
	modelPickerOpen,
	onModelPickerOpenChange,
	hasReasoning,
	activeThinkingLevel,
	activeFastMode,
	animateFastMode,
	fastModePending,
	orch,
	onSelectFastMode,
	thinkingMap,
	effectiveThinkingLevels,
	onSelectThinkingLevel,
	modelConfigured,
	modelInfoLoading,
	stopChildren,
	streaming,
	text,
	hasAttachments,
	onPick,
	submit,
	cancel,
}: {
	agentMode: string;
	agentModeLabel: string;
	switchAgentMode: (m: string) => Promise<void>;
	/** Office workspace —「工作」only appears in the mode dropdown there. */
	officeMode?: boolean;
	modeLabel: string;
	permissionModes?: string[];
	mode: string;
	switchMode: (m: string) => Promise<void>;
	activeModel: string;
	activeProvider: string;
	models: agent.ModelItem[];
	onSelectModel: (provider: string, model: string) => Promise<void>;
	/** The `/model` command opens this picker from outside its own trigger. */
	modelPickerOpen: boolean;
	onModelPickerOpenChange: (open: boolean) => void;
	hasReasoning: boolean;
	activeThinkingLevel: string;
	activeFastMode: agent.FastTier;
	animateFastMode: boolean;
	fastModePending: boolean;
	orch: React.ComponentProps<typeof ModelPicker>['orch'];
	onSelectFastMode: (tier: agent.FastTier) => Promise<void>;
	thinkingMap?: Record<string, string | null>;
	effectiveThinkingLevels: readonly { value: string; token: string }[];
	onSelectThinkingLevel: (level: string) => Promise<void>;
	/** False when no provider is configured — the picker asks for one instead. */
	modelConfigured: boolean;
	modelInfoLoading?: boolean;
	stopChildren?: () => void;
	streaming: boolean;
	text: string;
	hasAttachments: boolean;
	onPick: (kind: 'image' | 'text' | 'any') => void;
	submit: () => Promise<void>;
	cancel: () => Promise<void>;
}) {
	const canSubmit = text.trim().length > 0 || hasAttachments;

	// The row's own width decides the density — never the window's: the main
	// column narrows when the sidebar or the dock widens, and nothing resizes the
	// window when it does. Starts at `full` so the first paint is the labelled
	// one, then settles after a single measurement.
	const [density, setDensity] = useState<ToolbarDensity>('full');
	const rowRef = useRef<HTMLDivElement | null>(null);
	useEffect(() => {
		const row = rowRef.current;
		if (!row) return;
		const observer = new ResizeObserver((entries) => {
			const entry = entries[entries.length - 1];
			const next = toolbarDensity(
				entry ? entry.contentRect.width : row.clientWidth
			);
			// An unchanged tier bails out of the render.
			setDensity((prev) => (prev === next ? prev : next));
		});
		observer.observe(row);
		return () => observer.disconnect();
	}, []);

	return (
		// The left group holds its size — every control inside it is `shrink-0` —
		// and the right group is the one that gives way: only the model's name may
		// truncate, so a narrow column never slides a label under a chevron.
		<div
			ref={rowRef}
			data-density={density}
			className="flex items-center justify-between gap-2 pt-1"
		>
			<div
				className={cn(
					'flex min-w-0 items-center gap-1.5',
					density !== 'full' && 'shrink-0'
				)}
			>
				<DropdownMenu>
					<DropdownMenuTrigger asChild>
						<Button
							variant="ghost"
							size="icon-sm"
							aria-label="添加附件"
							className={cn(
								`h-7 w-7 shrink-0 rounded-full border
								border-[color-mix(in_srgb,var(--husk-n200)_80%,transparent)]
								bg-neutral-100 hover:bg-neutral-200 hover:text-neutral-800
								dark:bg-[var(--husk-hover)] dark:hover:bg-[var(--husk-border)]`,
								INK_MUTED
							)}
						>
							<Plus className="h-4 w-4" />
						</Button>
					</DropdownMenuTrigger>
					<DropdownMenuContent align="start" side="top" className="w-44">
						<DropdownMenuItem
							onClick={() => onPick('image')}
							className="flex cursor-pointer items-center gap-2 py-2 text-xs"
						>
							<Image className="h-3.5 w-3.5 text-neutral-500" />
							图片
						</DropdownMenuItem>
						<DropdownMenuItem
							onClick={() => onPick('text')}
							className="flex cursor-pointer items-center gap-2 py-2 text-xs"
						>
							<FileText className="h-3.5 w-3.5 text-neutral-500" />
							文本文件
						</DropdownMenuItem>
						<DropdownMenuItem
							onClick={() => onPick('any')}
							className="flex cursor-pointer items-center gap-2 py-2 text-xs"
						>
							<Paperclip className="h-3.5 w-3.5 text-neutral-500" />
							其他文件
						</DropdownMenuItem>
					</DropdownMenuContent>
				</DropdownMenu>

				<ModePicker
					agentMode={agentMode}
					agentModeLabel={agentModeLabel}
					switchAgentMode={switchAgentMode}
					officeMode={officeMode}
					mode={mode}
					permissionModes={permissionModes}
					modeLabel={modeLabel}
					switchMode={switchMode}
					density={density}
				/>
			</div>

			<div className="flex min-w-0 flex-1 items-center justify-end gap-2">
				<ModelPicker
					activeModel={activeModel}
					activeProvider={activeProvider}
					models={models}
					onSelectModel={onSelectModel}
					open={modelPickerOpen}
					onOpenChange={onModelPickerOpenChange}
					hasReasoning={hasReasoning}
					activeThinkingLevel={activeThinkingLevel}
					activeFastMode={activeFastMode}
					animateFastMode={animateFastMode}
					fastModePending={fastModePending}
					orch={orch}
					onSelectFastMode={onSelectFastMode}
					thinkingMap={thinkingMap}
					effectiveThinkingLevels={effectiveThinkingLevels}
					onSelectThinkingLevel={onSelectThinkingLevel}
					density={density}
					configured={modelConfigured}
					loading={modelInfoLoading}
					onConfigureModel={openSettings}
				/>

				{stopChildren && (
					<Tooltip>
						<TooltipTrigger asChild>
							<button
								type="button"
								aria-label="停止全部子代理"
								onClick={stopChildren}
								className="flex h-8 w-8 shrink-0 cursor-pointer items-center
									justify-center rounded-full bg-neutral-100 text-neutral-600
									hover:bg-neutral-200 dark:bg-[var(--husk-hover)]"
							>
								<Square className="h-3 w-3 fill-current" />
							</button>
						</TooltipTrigger>
						<TooltipContent side="top">停止全部子代理</TooltipContent>
					</Tooltip>
				)}
				<ComposerSendControl
					streaming={streaming}
					canSubmit={canSubmit}
					submit={submit}
					cancel={cancel}
				/>
			</div>
		</div>
	);
}
