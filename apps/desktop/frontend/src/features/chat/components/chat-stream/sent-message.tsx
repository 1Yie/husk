import { pluginTokenLabel, pluginUserText } from '@/features/plugins/message';
import { memo, useEffect, useMemo, useState } from 'react';
import {
	Plug,
	CursorSparkles,
	Globe,
	FileCode,
	Sparkles,
	Terminal,
} from '@keyline-icons/react';
import { ImageLightbox } from '../image-lightbox';
import { TooltipSimple } from '@/components/ui/tooltip';
import { TOKEN_CHIP_SURFACE } from '@/lib/theme';
import { cn } from '@/lib/utils';
import { readAttachment } from '@/lib/agent-ipc/sessions';
import {
	deleteCachedAttachmentImage,
	getCachedAttachmentImage,
	setCachedAttachmentImage,
} from '@/lib/attachment-cache';
import { commandDesc, commandLabel } from '../composer-bar/commands';
import { chatMarkdownComponents, InlineCodePill } from './markdown-components';
import { MemoStreamdown } from './markdown-stream';

function basename(path: string) {
	return path.split(/[\\/]/).filter(Boolean).pop() || path;
}

type Picture = { path: string; name: string };

function useAttachmentImages(pictures: Picture[]) {
	const [sources, setSources] = useState<Record<string, string | null>>(() => {
		const seeded: Record<string, string | null> = {};
		for (const p of pictures) {
			const cached = getCachedAttachmentImage(p.path);
			if (cached) seeded[p.path] = cached;
		}
		return seeded;
	});
	const setSource = (path: string, src: string | null) =>
		setSources((prev) => ({ ...prev, [path]: src }));
	useEffect(() => {
		let alive = true;
		for (const path of new Set(pictures.map((p) => p.path))) {
			const cached = getCachedAttachmentImage(path);
			if (cached) {
				setSource(path, cached);
				continue;
			}
			void readAttachment(path, { readOnly: true }).then(
				(a) => {
					if (a.data_url) setCachedAttachmentImage(path, a.data_url);
					if (alive) setSource(path, a.data_url || null);
				},
				() => {
					if (alive) setSource(path, null);
				}
			);
		}
		return () => {
			alive = false;
		};
	}, [pictures]);

	return pictures.map(({ path, name }) => ({
		path,
		name,
		src: path in sources ? sources[path] : getCachedAttachmentImage(path),
		onError: () => {
			deleteCachedAttachmentImage(path);
			setSource(path, null);
		},
	}));
}

function MentionPreview({ path }: { path: string }) {
	const pictures = useMemo(() => [{ path, name: basename(path) }], [path]);
	const [{ src, onError }] = useAttachmentImages(pictures);
	return src ? (
		<img
			src={src}
			alt={basename(path)}
			onError={onError}
			className="max-h-40 max-w-full rounded-md object-contain"
		/>
	) : null;
}

function SentImages({ pictures }: { pictures: Picture[] }) {
	const images = useAttachmentImages(pictures);
	return (
		<div className="mb-1 flex max-w-full flex-wrap justify-end gap-2">
			{images.map(({ path, name, src, onError }, index) => {
				const key = `${path}:${index}`;
				if (!src)
					return (
						<span
							key={key}
							className="flex size-20 max-w-full items-center justify-center
								rounded-[10px] border border-neutral-200 bg-neutral-50 p-2
								text-center text-xs text-neutral-500"
							title={name}
						>
							{src === null ? (
								<span className="line-clamp-3 break-all">{name}</span>
							) : (
								<span
									role="status"
									aria-label={`正在加载 ${name}`}
									className="size-3.5 rounded-full border-2 border-neutral-300
										border-t-neutral-800 motion-safe:animate-spin"
								/>
							)}
						</span>
					);
				return (
					<ImageLightbox key={key} images={images} startIndex={index}>
						<button
							type="button"
							data-sent-image=""
							aria-label={`查看图片 ${name}`}
							title={name}
							className="relative size-20 max-w-full cursor-zoom-in
								overflow-hidden rounded-[10px] bg-neutral-50 after:absolute
								after:inset-0 after:rounded-[inherit] after:ring-1
								after:ring-[var(--husk-subtle-border)] after:ring-inset
								hover:after:ring-[var(--husk-subtle-thumb)]"
						>
							<img
								src={src}
								alt={name}
								onError={onError}
								className="size-full object-cover"
							/>
						</button>
					</ImageLightbox>
				);
			})}
		</div>
	);
}

function UserTokenChip({ token }: { token: string }) {
	const plugin = pluginTokenLabel(token);
	const file = !plugin && token.startsWith('@');
	const command = token.startsWith('/');
	const value = token.slice(1);
	const Icon = plugin
		? Plug
		: file
			? FileCode
			: token === '/computer'
				? CursorSparkles
				: token === '/browser'
					? Globe
					: command
						? Terminal
						: Sparkles;
	const cmdName = command ? value.split(/\s/)[0] : '';
	const label = plugin
		? plugin
		: file
			? basename(value)
			: (command && commandLabel(cmdName)) || token;
	const desc = command ? commandDesc(cmdName) : undefined;
	return (
		<TooltipSimple
			content={
				<span
					className="flex max-w-[min(19rem,80vw)] flex-col gap-1 text-left
						[overflow-wrap:anywhere]"
				>
					{file && /\.(png|jpe?g|gif|webp|bmp)$/i.test(value) && (
						<MentionPreview path={value} />
					)}
					<span>
						{plugin
							? token
							: file
								? value
								: command
									? `${commandLabel(cmdName) ?? token}`
									: `技能 ${token}`}
					</span>
					{desc && <span>{desc}</span>}
				</span>
			}
		>
			<span
				data-plugin-token={plugin ? token : undefined}
				tabIndex={0}
				className={cn(
					`inline-flex max-w-[min(19rem,90%)] items-center gap-1 rounded-md
					px-1.5 align-[-1px] text-[13px] leading-5 font-medium
					transition-colors`,
					TOKEN_CHIP_SURFACE
				)}
			>
				<Icon className="size-3.5 shrink-0 opacity-80" />
				<span className="truncate">{label}</span>
			</span>
		</TooltipSimple>
	);
}

const userMarkdownComponents = {
	...chatMarkdownComponents,
	inlineCode: ({
		children,
		...props
	}: React.ComponentPropsWithoutRef<'code'>) => {
		const text =
			typeof children === 'string'
				? children.trim()
				: Array.isArray(children)
					? children
							.map((c) => (typeof c === 'string' ? c : ''))
							.join('')
							.trim()
					: '';
		if (pluginTokenLabel(text) || /^@.+|^[$/][\w.-]+(?:\s.*)?$/.test(text)) {
			return <UserTokenChip token={text} />;
		}
		return <InlineCodePill {...props}>{children}</InlineCodePill>;
	},
};

/** The kernel expands `@path` mentions into `` `<workspace-file …>` `` +
 * fenced-content blocks, and `/skill`/`$skill` into a skill-prompt
 * preamble — that text is for the model. The user bubble shows only the
 * compact `@path` / `/name` chip. */
const WORKSPACE_FILE_BLOCK =
	/\s*`<workspace-file path="([^"]+)">`\s*(`{3,})\n(?:[\s\S]*?\n)?\2\s*/g;
const ATTACHED_FILE_BLOCK =
	/\s*<attached-file path="([^"]+)">\s*(`{3,})\n(?:[\s\S]*?\n)?\2\s*/g;
const ATTACHMENT =
	/^\s*?(?:<attached-image path="([^"]+)"(?:\s+name="([^"]*)")?\s*\/>|\[attached (image|text|any|binary): ([^\]]+?)(?: — [^\]]+)?\])[ \t]*$/gm;
const SKILL_PROMPT_RE =
	/^The user invoked the `([/$][^\s`]+)` skill\. Follow its instructions exactly\.\n\n---\n[\s\S]*$/;
const MANAGED_DESKTOP_PREFIX =
	/^Use ui_snapshot, screenshot and computer for this desktop task\. Each action needs native confirmation\.\n(?=\/computer\s)/;
const COMPUTER_PROMPT_RE =
	/^请使用电脑控制工具（`ui_snapshot`、`screenshot`、`computer`）完成以下桌面操作任务；(?:先观察当前界面状态再操作，操作后验证结果。|先观察当前界面状态再操作。执行 `computer` 时优先传 `observe`（(?:`"screenshot"` 或 `"snapshot"`|阅读网页正文、图片或视觉布局用 `"screenshot"`，需要结构化控件索引时用 `"snapshot"`)）在同一回合里验收结果并拿到新的 `snapshot_id`；确定性的短连击（如点击输入框→输入→回车）可使用 `actions` 序列。)\n\n([\s\S]+)$/;

export function cleanCopyText(md: string, workspaceRoot?: string): string {
	md = pluginUserText(md);
	const root = workspaceRoot?.replaceAll('\\', '/').replace(/\/$/, '');
	md = md.replace(MANAGED_DESKTOP_PREFIX, '');
	const computer = COMPUTER_PROMPT_RE.exec(md);
	if (computer) {
		md = computer[1].trim();
	}
	const skill = SKILL_PROMPT_RE.exec(md);
	if (skill) {
		const args = /Skill arguments: ([\s\S]+)$/.exec(md)?.[1]?.trim();
		md = args ?? '';
	}
	const file = (_match: string, path: string) => ` @${path} `;
	const cleaned = md
		.replace(
			ATTACHMENT,
			(_match, image: string, _name: string, kind: string, ref: string) => {
				const path = image || ref;
				const normalized = path.replaceAll('\\', '/');
				if (
					(image || kind === 'image') &&
					root !== undefined &&
					root !== '' &&
					normalized.startsWith(root + '/') &&
					!normalized.split('/').includes('..')
				) {
					return '';
				}
				return ` @${path} `;
			}
		)
		.replace(WORKSPACE_FILE_BLOCK, file)
		.replace(ATTACHED_FILE_BLOCK, file)
		.trim();
	// Strip a raw leading slash command or `$skill` token when followed by user
	// task text so copying never drags command syntax along.
	const [first] = cleaned.split(/\s+/, 1);
	if (pluginTokenLabel(first)) return cleaned.slice(first.length).trim();
	const leading =
		/^(?:\/(?:computer|电脑控制|browser|compact|clear|undo|remember)|\$[A-Za-z_][\w.-]*)\s+([\s\S]+)$/.exec(
			cleaned
		);
	if (leading) return leading[1].trim();
	return cleaned;
}

export function parseSentMessage(md: string, workspaceRoot?: string) {
	const images: Picture[] = [];
	md = pluginUserText(md);
	const root = workspaceRoot?.replaceAll('\\', '/').replace(/\/$/, '');
	const skill = SKILL_PROMPT_RE.exec(md);
	if (skill) {
		const args = /Skill arguments: ([\s\S]+)$/.exec(md)?.[1]?.trim();
		md = `\`${skill[1]}\`${args ? ` ${args}` : ''}`;
	}
	md = md
		.replace(MANAGED_DESKTOP_PREFIX, '')
		.replace(/^\/电脑控制(?=\s|$)/, '/computer');
	const computer = COMPUTER_PROMPT_RE.exec(md);
	if (computer) {
		md = `\`/computer\` ${computer[1].trim()}`;
	}
	const file = (_match: string, path: string) => ` \`@${path}\` `;
	const res = md
		.replace(WORKSPACE_FILE_BLOCK, file)
		.replace(ATTACHED_FILE_BLOCK, file);
	const attachment = (
		_match: string,
		image: string,
		name: string,
		kind: string,
		ref: string
	) => {
		const path = image || ref;
		// readAttachment stages external paths. Never do that automatically for a pasted marker.
		const normalized = path.replaceAll('\\', '/');
		if (
			(image || kind === 'image') &&
			root !== undefined &&
			root !== '' &&
			normalized.startsWith(root + '/') &&
			!normalized.split('/').includes('..')
		) {
			images.push({ path, name: name || basename(path) });
			return '';
		}
		return file(_match, path);
	};
	const body = res
		.split(/(```[\s\S]*?```|`[^`\n]+`)/g)
		.map((part, i) => {
			if (i % 2) return part;
			return part
				.replace(ATTACHMENT, attachment)
				.replace(
					/(^|[\s（(，：])(@(?!@)[^\s`，。！？、；：,;）)]+?|\/[\w-]{1,64}:[\w-]{1,64}|[$/][a-zA-Z_][a-zA-Z0-9_.-]*?)(?=\s|[.:!?](?:\s|$)|[，。！？、；：）),;]|$)/g,
					'$1`$2`'
				);
		})
		.join('')
		.replace(
			/`(@[^`]+)` \((?:outside workspace|not found|binary file) — [^)]+\)/g,
			'`$1`'
		)
		.trim();
	return { body, images };
}

export const SentMessage = memo(function SentMessage({
	text,
	workspaceRoot,
}: {
	text: string;
	workspaceRoot?: string;
}) {
	const { body, images } = useMemo(
		() => parseSentMessage(text, workspaceRoot),
		[text, workspaceRoot]
	);
	return (
		<>
			{images.length > 0 && <SentImages pictures={images} />}
			{body && (
				<div
					className="w-fit max-w-full min-w-0 rounded-[22px] bg-neutral-100 px-4
						py-3 text-[14px] leading-relaxed [overflow-wrap:anywhere]
						select-text [&_p]:max-w-none [&_p:first-child]:mt-0
						[&_p:last-child]:mb-0"
				>
					<MemoStreamdown
						surface="chat"
						text={body}
						components={userMarkdownComponents}
						userMentions
					/>
				</div>
			)}
		</>
	);
});
