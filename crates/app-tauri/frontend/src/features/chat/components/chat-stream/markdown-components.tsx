import React from 'react';
import { ScrollShadowsX, useScrollEdges } from '@/components/ui/scroll-edges';
import { StepHistory } from './history-state';
import { useWorkspaceNavigation } from '@/lib/workspace-navigation';
import { resolveWorkspaceLink } from '@/features/workspace-files/lib/file-reference';
import { ChevronDown } from '@keyline-icons/react';
import { renderWithTwemoji } from '@/lib/twemoji';

/**
 * Props sized for a DOM element.
 *
 * Drops the hast `node` the JSX runtime hands every component (spreading it
 * paints `node="[object Object]"` into the DOM) and merges classNames with ours
 * first. Plain concatenation, not `cn()`: tailwind-merge drops a `leading-*`
 * that precedes a `text-<size>` (which sets line-height too).
 */
export function domProps<T extends { node?: unknown; className?: string }>(
	props: T,
	ours: string
): Omit<T, 'node' | 'className'> & { className: string } {
	const { node: _node, className, ...rest } = props;
	return { ...rest, className: [ours, className].filter(Boolean).join(' ') };
}

/** `<ul class="contains-task-list">` — the bullet has to step aside for the checkbox. */
function listClasses(className: string | undefined, base: string): string {
	const markers = className?.includes('contains-task-list')
		? 'pl-1 list-none'
		: 'pl-5 list-disc';
	// `contains-task-list` is the pipeline's only class here and it is not a
	// utility, so these tokens are the sole ones setting the marker and its
	// indent. Where they did compete, the order inside `class` would decide
	// nothing — Tailwind's rule order does.
	return [base, markers].filter(Boolean).join(' ');
}

/**
 * The stream fade wraps each word in `<span data-sd-animate>` — including words
 * inside an inline `code` pill (`pre` is the only element the plugin spares).
 * But the pill paints its box the moment it mounts, so fading only the inner
 * words leaves an empty shell until the first word lands.
 *
 * Instead of stripping the spans, lift the FIRST word's animation onto the
 * `<code>` itself: the whole pill blurs in with its first word, and later
 * words keep their own staggered spans inside it. Returns undefined when the
 * code isn't mid-stream (finished blocks carry no animate spans, and the
 * pill renders as plain static chrome).
 */
function firstFadeStyle(
	children: React.ReactNode
): React.CSSProperties | undefined {
	let found: React.CSSProperties | undefined;
	React.Children.forEach(children, (child) => {
		if (found || !React.isValidElement(child)) return;
		const props = child.props as {
			'data-sd-animate'?: unknown;
			style?: React.CSSProperties;
			children?: React.ReactNode;
		};
		if ('data-sd-animate' in props) {
			found = props.style;
			return;
		}
		found = firstFadeStyle(props.children);
	});
	return found;
}

/** The answer stylesheet and the default inline-code rule supply their own
 * chrome. Both surfaces share the same streaming fade. */
export function InlineCodePill({
	children,
	...props
}: React.ComponentPropsWithoutRef<'code'>) {
	const fade = firstFadeStyle(children);
	const merged = domProps(props, '');
	return (
		<code
			{...merged}
			{...(fade ? { 'data-sd-animate': true, style: fade } : {})}
		>
			{children}
		</code>
	);
}

export function MarkdownTableViewport({
	children,
}: {
	children: React.ReactNode;
}) {
	const ref = React.useRef<HTMLDivElement>(null);
	useScrollEdges(ref);
	// Keep the top gradient on the stationary frame. WebKit counts a
	// pseudo-element below a sticky thead as extra scrollable content.
	React.useLayoutEffect(() => {
		const frame = ref.current?.parentElement;
		const header = ref.current?.querySelector('thead');
		if (!frame || !header) return;
		const measure = () => {
			frame.style.setProperty(
				'--table-header-height',
				header.offsetHeight + 'px'
			);
		};
		measure();
		const resize = new ResizeObserver(measure);
		resize.observe(header);
		return () => {
			resize.disconnect();
			frame.style.removeProperty('--table-header-height');
		};
	}, []);
	return (
		<div className="markdown-table-frame relative isolate min-w-0">
			<div ref={ref} className="max-h-[400px] w-full overflow-auto select-text">
				{children}
			</div>
			<ScrollShadowsX scrollRef={ref} />
		</div>
	);
}

export const chatMarkdownComponents = {
	// Same scroll contract as the tool-output card: card shell + plain
	// overflow-x/y-auto inner + the global 6px scrollbar — no bespoke
	// scrollbar class, no wheel remapping.
	table: ({ children, ...props }: React.ComponentPropsWithoutRef<'table'>) => (
		<div
			className="my-4 w-full max-w-full overflow-hidden rounded-xl border
				border-neutral-200 bg-neutral-50 shadow-2xs"
		>
			<MarkdownTableViewport>
				{/* `w-max min-w-full`: the table is as wide as its content wants and
            never narrower than the card, so the x-scroller above can actually
            scroll. A `w-full` table is pinned to the card and auto layout then
            squeezes every column toward min-content. */}
				<table
					{...domProps(
						props,
						'w-max min-w-full text-left text-[13px] border-collapse'
					)}
				>
					{children}
				</table>
			</MarkdownTableViewport>
		</div>
	),
	thead: ({ children, ...props }: React.ComponentPropsWithoutRef<'thead'>) => (
		<thead
			{...domProps(
				props,
				'bg-neutral-50 border-b border-neutral-200 select-none'
			)}
		>
			{children}
		</thead>
	),
	th: ({ children, ...props }: React.ComponentPropsWithoutRef<'th'>) => (
		<th
			{...domProps(
				props,
				// Normal wrapping, forced: the bubble's `[overflow-wrap:anywhere]` is
				// inherited into cells and a header must not break mid-word.
				'px-4 py-2.5 text-left font-semibold text-neutral-800 text-xs tracking-wider uppercase whitespace-nowrap [overflow-wrap:normal] [word-break:normal]'
			)}
		>
			{renderWithTwemoji(children)}
		</th>
	),
	tbody: ({ children, ...props }: React.ComponentPropsWithoutRef<'tbody'>) => (
		<tbody {...domProps(props, 'divide-y divide-neutral-100')}>
			{children}
		</tbody>
	),
	tr: ({ children, ...props }: React.ComponentPropsWithoutRef<'tr'>) => (
		<tr
			{...domProps(
				props,
				'hover:bg-[color-mix(in_srgb,var(--husk-n50)_70%,transparent)] transition-colors'
			)}
		>
			{children}
		</tr>
	),
	td: ({ children, ...props }: React.ComponentPropsWithoutRef<'td'>) => (
		<td
			{...domProps(
				props,
				// Word-boundary wrapping inside a sane cap: `break-words` (inheriting
				// the bubble's `[overflow-wrap:anywhere]`) collapsed min-content to one
				// character and wrapped cells per glyph; a floor keeps short cells from
				// squeezing to nothing, the cap keeps a long one from stretching the
				// table to the viewport.
				'px-4 py-2.5 text-neutral-700 leading-relaxed border-b border-neutral-100 last:border-b-0 align-top [overflow-wrap:normal] [word-break:normal] whitespace-normal min-w-[6em] max-w-[32rem]'
			)}
		>
			{renderWithTwemoji(children)}
		</td>
	),

	img: function ChatImage({
		src,
		alt,
		onLoad,
		...props
	}: React.ComponentPropsWithoutRef<'img'>) {
		const navigation = useWorkspaceNavigation();
		const images = React.useContext(StepHistory)?.state.images;
		// Native width/height reserve the intrinsic ratio at any column width.
		// Do not retain large inline data URLs or override author dimensions.
		const key =
			src && src.length <= 2048 && !src.startsWith('data:') ? src : null;
		const size =
			key && !props.width && !props.height ? images?.get(key) : undefined;
		return (
			// A `<span>`, not a `<figure>`: the pipeline puts a lone image inside a
			// paragraph, and a block element there is invalid nesting — the browser
			// keeps it, but the paragraph's line box then shapes the caption row.
			<span className="my-4 flex max-w-full flex-col items-center">
				<img
					src={src}
					alt={alt}
					loading="lazy"
					{...size}
					onLoad={(event) => {
						const { naturalWidth: width, naturalHeight: height } =
							event.currentTarget;
						if (key && images && width && height) {
							images.set(key, { width, height });
							if (images.size > 256) images.delete(images.keys().next().value!);
						}
						onLoad?.(event);
					}}
					onClick={(event) => {
						if (!src || event.currentTarget.closest('a')) return;
						if (!navigation) return void window.open(src, '_blank');
						if (/^https?:\/\//i.test(src)) return navigation.openWeb(src);
						const file = resolveWorkspaceLink(
							src,
							navigation.root,
							navigation.linked
						);
						if (file) navigation.openFile(file);
					}}
					{...domProps(
						props,
						'max-w-full h-auto rounded-xl border border-[color-mix(in_srgb,var(--husk-n200)_90%,transparent)] shadow-xs object-contain transition-shadow hover:shadow-md cursor-zoom-in'
					)}
				/>
				{alt && (
					<span className="mt-2 block text-center text-xs text-neutral-500">
						{renderWithTwemoji(alt)}
					</span>
				)}
			</span>
		);
	},

	blockquote: ({
		children,
		...props
	}: React.ComponentPropsWithoutRef<'blockquote'>) => (
		// The quote's tone has to reach the paragraphs: every `p` in this map
		// carries its own colour and size, so the quote states neither and hands
		// both down through the child selector instead.
		<blockquote
			{...domProps(
				props,
				'my-3 border-l-2 border-neutral-300 bg-[color-mix(in_srgb,var(--husk-n50)_70%,transparent)] rounded-r-lg px-4 py-2 italic leading-relaxed [&_p]:text-neutral-600'
			)}
		>
			{renderWithTwemoji(children)}
		</blockquote>
	),

	inlineCode: InlineCodePill,

	pre: ({ children }: React.ComponentPropsWithoutRef<'pre'>) => {
		if (React.isValidElement(children)) {
			const className =
				(children.props as { className?: string }).className || '';
			const hasLang = /language-[^\s]+/.test(className);
			return React.cloneElement(children as React.ReactElement<any>, {
				'data-block': 'true',
				className: hasLang ? className : `${className} language-text`.trim(),
			});
		}
		return children;
	},

	a: ({ href, children, ...props }: React.ComponentPropsWithoutRef<'a'>) => (
		<a
			href={href}
			target="_blank"
			rel="noopener noreferrer"
			{...domProps(
				props,
				'text-blue-600 hover:text-blue-700 dark:text-blue-400 dark:hover:text-blue-300 underline underline-offset-2 font-medium transition-colors cursor-pointer'
			)}
		>
			{renderWithTwemoji(children)}
		</a>
	),

	ul: ({ children, ...props }: React.ComponentPropsWithoutRef<'ul'>) => (
		<ul
			{...domProps(
				props,
				listClasses(
					props.className,
					'my-2 space-y-1 text-neutral-800 text-[14px] leading-relaxed'
				)
			)}
		>
			{children}
		</ul>
	),
	ol: ({ children, ...props }: React.ComponentPropsWithoutRef<'ol'>) => (
		<ol
			{...domProps(
				props,
				'my-2 pl-5 list-decimal space-y-1 text-neutral-800 text-[14px] leading-relaxed'
			)}
		>
			{children}
		</ol>
	),
	li: ({ children, ...props }: React.ComponentPropsWithoutRef<'li'>) => (
		<li {...domProps(props, 'leading-relaxed')}>
			{renderWithTwemoji(children)}
		</li>
	),

	/** The pipeline injects these `disabled` checkboxes — give them an accent colour. */
	input: ({ type, ...props }: React.ComponentPropsWithoutRef<'input'>) =>
		type === 'checkbox' ? (
			<input
				type="checkbox"
				{...domProps(
					props,
					'mr-1.5 size-3.5 translate-y-[1px] accent-emerald-600 cursor-default'
				)}
			/>
		) : (
			<input type={type} {...domProps(props, '')} />
		),

	h1: ({ children, ...props }: React.ComponentPropsWithoutRef<'h1'>) => (
		<h1
			{...domProps(
				props,
				'text-xl font-bold text-neutral-900 mt-6 mb-3 tracking-tight border-b border-[color-mix(in_srgb,var(--husk-n200)_70%,transparent)] pb-2 leading-tight'
			)}
		>
			{renderWithTwemoji(children)}
		</h1>
	),
	h2: ({ children, ...props }: React.ComponentPropsWithoutRef<'h2'>) => (
		<h2
			{...domProps(
				props,
				'text-lg font-bold text-neutral-900 mt-5 mb-2.5 tracking-tight border-b border-[color-mix(in_srgb,var(--husk-n200)_50%,transparent)] pb-1.5 leading-snug'
			)}
		>
			{renderWithTwemoji(children)}
		</h2>
	),
	h3: ({ children, ...props }: React.ComponentPropsWithoutRef<'h3'>) => (
		<h3
			{...domProps(
				props,
				'text-base font-semibold text-neutral-800 mt-4 mb-2 tracking-tight leading-snug'
			)}
		>
			{renderWithTwemoji(children)}
		</h3>
	),
	h4: ({ children, ...props }: React.ComponentPropsWithoutRef<'h4'>) => (
		<h4
			{...domProps(
				props,
				'text-[14px] font-semibold text-neutral-800 mt-3 mb-1 tracking-tight'
			)}
		>
			{renderWithTwemoji(children)}
		</h4>
	),
	p: ({ children, ...props }: React.ComponentPropsWithoutRef<'p'>) => (
		<p
			{...domProps(props, 'my-2 leading-relaxed text-[14px] text-neutral-800')}
		>
			{renderWithTwemoji(children)}
		</p>
	),
	hr: (props: React.ComponentPropsWithoutRef<'hr'>) => (
		<hr
			{...domProps(
				props,
				'my-6 border-0 border-t border-[color-mix(in_srgb,var(--husk-n200)_80%,transparent)]'
			)}
		/>
	),

	details: ({
		children,
		...props
	}: React.ComponentPropsWithoutRef<'details'>) => (
		<details
			{...domProps(
				props,
				'group my-2 rounded-xl border border-[color-mix(in_srgb,var(--husk-n200)_90%,transparent)] bg-[color-mix(in_srgb,var(--husk-n50)_60%,transparent)] p-2.5 transition-colors text-sm leading-relaxed'
			)}
		>
			{renderWithTwemoji(children)}
		</details>
	),
	summary: ({
		children,
		...props
	}: React.ComponentPropsWithoutRef<'summary'>) => (
		<summary
			{...domProps(
				props,
				'flex cursor-pointer items-center gap-2 font-medium text-neutral-800 select-none list-none [&::-webkit-details-marker]:hidden'
			)}
		>
			<ChevronDown
				className="h-3.5 w-3.5 shrink-0 -rotate-90 text-neutral-500
					transition-transform duration-250 ease-out group-open:rotate-0"
			/>
			<span>{renderWithTwemoji(children)}</span>
		</summary>
	),
};

/** Reasoning-panel variant: identical block machinery (fenced code, tables,
 *  images keep their real renderers) with secondary typography — expanded
 *  thinking is a recap of how the answer was reached, so it reads smaller and
 *  dimmer than the answer itself instead of competing with it. */
export const thinkingMarkdownComponents = {
	...chatMarkdownComponents,

	p: ({ children, ...props }: React.ComponentPropsWithoutRef<'p'>) => (
		<p
			{...domProps(props, 'my-2 leading-relaxed text-[13px] text-neutral-500')}
		>
			{renderWithTwemoji(children)}
		</p>
	),

	ul: ({ children, ...props }: React.ComponentPropsWithoutRef<'ul'>) => (
		<ul
			{...domProps(
				props,
				listClasses(
					props.className,
					'my-2 space-y-0.5 text-neutral-500 text-[13px] leading-relaxed'
				)
			)}
		>
			{children}
		</ul>
	),
	ol: ({ children, ...props }: React.ComponentPropsWithoutRef<'ol'>) => (
		<ol
			{...domProps(
				props,
				'my-2 pl-5 list-decimal space-y-0.5 text-neutral-500 text-[13px] leading-relaxed'
			)}
		>
			{children}
		</ol>
	),

	h1: ({ children, ...props }: React.ComponentPropsWithoutRef<'h1'>) => (
		<h1
			{...domProps(
				props,
				'text-[15px] font-semibold text-neutral-700 mt-4 mb-2 tracking-tight'
			)}
		>
			{renderWithTwemoji(children)}
		</h1>
	),
	h2: ({ children, ...props }: React.ComponentPropsWithoutRef<'h2'>) => (
		<h2
			{...domProps(
				props,
				'text-[14px] font-semibold text-neutral-700 mt-3.5 mb-1.5 tracking-tight'
			)}
		>
			{renderWithTwemoji(children)}
		</h2>
	),
	h3: ({ children, ...props }: React.ComponentPropsWithoutRef<'h3'>) => (
		<h3
			{...domProps(
				props,
				'text-[13px] font-semibold text-neutral-700 mt-3 mb-1 tracking-tight'
			)}
		>
			{renderWithTwemoji(children)}
		</h3>
	),
	h4: ({ children, ...props }: React.ComponentPropsWithoutRef<'h4'>) => (
		<h4
			{...domProps(
				props,
				'text-[13px] font-semibold text-neutral-600 mt-2.5 mb-1 tracking-tight'
			)}
		>
			{renderWithTwemoji(children)}
		</h4>
	),

	/** Reasoning keeps the same pill, one step smaller and muted — the two knobs
	 *  `index.css` exposes, since that rule's `!important` set would otherwise
	 *  pin every inline code in the app to the answer's 12px / prose tone. */
	inlineCode: (props: React.ComponentPropsWithoutRef<'code'>) => (
		<InlineCodePill
			{...props}
			className="[--inline-code-fg:var(--husk-n600)]
				[--inline-code-size:11.5px]"
		/>
	),

	blockquote: ({
		children,
		...props
	}: React.ComponentPropsWithoutRef<'blockquote'>) => (
		<blockquote
			{...domProps(
				props,
				'my-2.5 border-l-2 border-neutral-300 bg-[color-mix(in_srgb,var(--husk-n50)_70%,transparent)] rounded-r-lg px-3.5 py-1.5 italic leading-relaxed [&_p]:text-neutral-500'
			)}
		>
			{renderWithTwemoji(children)}
		</blockquote>
	),
};
