import type { Element } from 'hast';
import { CardBoundary, Visual, subscribeDisplay } from '../openui/fence';
import { DataViewport } from '../openui/data-viewport';
import { presentations, textRows } from '../openui/presentation';
import { OpenUISession, wantsTable } from '../openui/session';
import { StepHistory } from './history-state';
import {
	createContext,
	useContext,
	useSyncExternalStore,
	Suspense,
	useRef,
	type ComponentPropsWithoutRef,
} from 'react';
import { Copy } from '@keyline-icons/react';
import {
	extractTableDataFromElement,
	tableDataToMarkdown,
	tableDataToTSV,
} from 'streamdown';
import {
	DropdownMenu,
	DropdownMenuTrigger,
	DropdownMenuContent,
	DropdownMenuItem,
} from '@/components/ui/dropdown-menu';
import { toast } from '@/lib/toast';
import {
	chatMarkdownComponents,
	domProps,
	MarkdownTableViewport,
} from './markdown-components';

export const AdaptiveTables = createContext(false);

function AnswerTable({
	children,
	...props
}: ComponentPropsWithoutRef<'table'> & { node?: Element }) {
	const ref = useRef<HTMLTableElement>(null);
	const copy = async (format: 'markdown' | 'tsv') => {
		if (!ref.current) return;
		try {
			const data = extractTableDataFromElement(ref.current);
			await navigator.clipboard.writeText(
				format === 'markdown' ? tableDataToMarkdown(data) : tableDataToTSV(data)
			);
			toast.success('已复制表格');
		} catch {
			toast.error('复制失败');
		}
	};
	const enabled = useContext(AdaptiveTables);
	const session = useContext(OpenUISession);
	const step = useContext(StepHistory)?.id;
	const plain = useSyncExternalStore(
		subscribeDisplay,
		() => document.documentElement.dataset.replyDisplay === 'markdown',
		() => false
	);
	const cards =
		enabled && !plain && !wantsTable(session, step)
			? presentations(textRows(props.node))
			: undefined;
	const original = (Viewport: typeof MarkdownTableViewport) => (
		<div className="answer-table">
			<Viewport>
				<table
					ref={ref}
					{...domProps(props, 'w-max min-w-full border-collapse text-left')}
				>
					{children}
				</table>
			</Viewport>
			<DropdownMenu>
				<DropdownMenuTrigger
					aria-label="复制表格"
					title="复制表格"
					className="answer-copy-table"
				>
					<Copy size={14} />
				</DropdownMenuTrigger>
				<DropdownMenuContent align="end">
					<DropdownMenuItem onSelect={() => void copy('markdown')}>
						复制为 Markdown
					</DropdownMenuItem>
					<DropdownMenuItem onSelect={() => void copy('tsv')}>
						复制为 TSV
					</DropdownMenuItem>
				</DropdownMenuContent>
			</DropdownMenu>
		</div>
	);
	const fallback = original(MarkdownTableViewport);
	if (!cards) return fallback;
	return (
		<CardBoundary fallback={fallback}>
			<Suspense fallback={fallback}>
				<Visual
					card={cards[0]}
					alternatives={cards}
					original={original(DataViewport)}
				/>
			</Suspense>
		</CardBoundary>
	);
}

export const answerMarkdownComponents = {
	...chatMarkdownComponents,
	table: AnswerTable,
};
