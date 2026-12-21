import {
	isValidElement,
	type ComponentPropsWithoutRef,
	type CSSProperties,
} from 'react';
import { ChevronDown } from '@keyline-icons/react';
import type { ExtraProps } from 'streamdown';
import { useAnswerToggle } from './history-state';
import { chatMarkdownComponents } from './markdown-components';
import { previewLineCount, VISIBLE_CODE_LINES } from './markdown-layout';

export function ChatCodeFence(
	props: ComponentPropsWithoutRef<'pre'> & ExtraProps
) {
	// Offsets are relative to each Streamdown block. Use both coordinates
	// so identical fences and multiple fences in a list remain independent.
	const [expanded, setExpanded] = useAnswerToggle(
		`code:${props.node?.position?.start.offset ?? 0}`
	);
	const child = props.children;
	const block = chatMarkdownComponents.pre(props);
	if (!isValidElement<{ className?: string; children?: unknown }>(child))
		return block;
	const { children: code, className } = child.props;
	if (
		typeof code !== 'string' ||
		/\blanguage-(diff|patch|mermaid|openui)\b/i.test(className ?? '')
	)
		return block;
	const foldable = previewLineCount(code) > VISIBLE_CODE_LINES;
	return (
		<div
			className="chat-code-fence"
			data-collapsed={foldable && !expanded}
			style={{ '--visible-lines': VISIBLE_CODE_LINES } as CSSProperties}
		>
			{block}
			{foldable && (
				<button
					type="button"
					aria-expanded={expanded}
					onClick={() => setExpanded(!expanded)}
				>
					{expanded ? '收起代码' : '展开全部代码'}
					<ChevronDown size={14} />
				</button>
			)}
		</div>
	);
}
