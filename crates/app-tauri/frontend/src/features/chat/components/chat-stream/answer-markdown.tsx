import { useRef, type ComponentPropsWithoutRef } from 'react';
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

function AnswerTable({
	children,
	...props
}: ComponentPropsWithoutRef<'table'>) {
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
	return (
		<div className="answer-table">
			<MarkdownTableViewport>
				<table
					ref={ref}
					{...domProps(props, 'w-max min-w-full border-collapse text-left')}
				>
					{children}
				</table>
			</MarkdownTableViewport>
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
}

export const answerMarkdownComponents = {
	...chatMarkdownComponents,
	table: AnswerTable,
};
