import {
	defineComponent,
	useStateField,
	useIsStreaming,
	useIsQueryLoading,
} from '@openuidev/react-lang';
import {
	openuiLibrary,
	openuiChatLibrary,
} from '@openuidev/react-ui/genui-lib';
import { z } from 'zod/v4';
import { catalog, validateCard, type Kind } from './protocol';
import Panel, { Grid } from './visual';
import { chartFallback } from './chart-data';
import { present } from './presentation';
import { useContext } from 'react';
import { OpenUISession, wantsTable } from './session';
import { StepHistory } from '../chat-stream/history-state';
import { controls, FollowUps } from './controls';
import { CodeBlock, CodeBlockCopyButton } from 'streamdown';
import { Button } from '@/components/ui/button';

const names = { Table: 'DataTable', Steps: 'Milestones' } as Partial<
	Record<Kind, string>
>;
const panels = (Object.keys(catalog) as Kind[]).map((kind) =>
	defineComponent({
		name: names[kind] ?? kind,
		description: catalog[kind].purpose,
		props: z.object({
			title: z.string(),
			rows: z.array(z.array(z.union([z.string(), z.number()]))),
			unit: z.string().optional(),
			source: z.string().optional(),
			note: z.string().optional(),
		}),
		component: ({ props, statementId }) => {
			const streaming = useIsStreaming();
			const session = useContext(OpenUISession);
			const step = useContext(StepHistory)?.id;
			if (streaming && kind === 'Share') return null;
			const card = validateCard(
				kind,
				[
					props.title,
					props.rows,
					props.unit ?? '',
					props.source ?? '',
					props.note ?? '',
				],
				true,
				streaming
			);
			if (!streaming && !card) throw Error(kind + ' 数据格式无效');
			if (
				card &&
				!streaming &&
				kind === 'Table' &&
				!wantsTable(session, step)
			) {
				const enhanced = present(card.rows, card.title, card.unit);
				if (enhanced)
					return (
						<Panel
							card={{ ...enhanced, note: card.note, source: card.source }}
							identity={statementId ?? card.title}
							original={<Grid rows={card.rows} />}
						/>
					);
			}
			return card ? (
				<Panel card={card} identity={statementId ?? card.title} />
			) : null;
		},
	})
);
const base = openuiLibrary.components;
const chatExtras = Object.values(openuiChatLibrary.components)
	.filter((c) => !Object.hasOwn(base, c.name))
	.map((c) =>
		c.name === 'FollowUpBlock' ? { ...c, component: FollowUps } : c
	);

// Stay inside the answer even for modal content. Generated UI cannot cover
// the composer or imitate a native tool approval window.
const inlineModal = {
	...base.Modal,
	component: ({
		props,
		renderNode,
	}: Parameters<typeof base.Modal.component>[0]) => {
		const field = useStateField('open', props.open);
		if (field.value !== true) return null;
		return (
			<section className="hui-inline-dialog" aria-label={props.title}>
				<header>
					<strong>{props.title}</strong>
					<Button
						variant="ghost"
						size="sm"
						type="button"
						onClick={() => field.setValue(false)}
					>
						关闭
					</Button>
				</header>
				{renderNode(props.children)}
			</section>
		);
	},
};
const Stack = base.Stack.component;
const responsiveStack = {
	...base.Stack,
	component: (args: Parameters<typeof Stack>[0]) => {
		const row = args.props.direction === 'row';
		return (
			<div className={row ? 'hui-row' : 'hui-stack'}>
				<Stack {...args} />
			</div>
		);
	},
};
// Use the answer's highlighter and copy control. The SDK's Prism renderer
// wraps code in a div, which also picks up the inline-code background.
const answerCode = {
	...base.CodeBlock,
	component: ({ props }: Parameters<typeof base.CodeBlock.component>[0]) => {
		const streaming = useIsStreaming();
		if (typeof props.codeString !== 'string') return null;
		return (
			<CodeBlock
				code={props.codeString}
				language={props.language || 'text'}
				isIncomplete={streaming}
				lineNumbers={false}
			>
				<CodeBlockCopyButton aria-label="复制代码" />
			</CodeBlock>
		);
	},
};
const checkedCharts = [
	'AreaChart',
	'BarChart',
	'HorizontalBarChart',
	'LineChart',
	'RadarChart',
	'RadialChart',
	'PieChart',
	'SingleStackedBarChart',
].map((name) => {
	const definition = base[name];
	const Chart = definition.component;
	return {
		...definition,
		component: (args: Parameters<typeof Chart>[0]) => {
			const loading = useIsQueryLoading();
			const streaming = useIsStreaming();
			const fallback = chartFallback(args.props);
			if (fallback)
				return streaming || loading ? null : (
					<section className="husk-visual">
						<div className="text-text-muted p-3 text-xs">
							图表数据不匹配，已保留原始值
						</div>
						<Grid rows={fallback} />
					</section>
				);
			return <Chart {...args} />;
		},
	};
});
const Table = base.Table.component;
const searchableTable = {
	...base.Table,
	component: (args: Parameters<typeof Table>[0]) => {
		const columns = args.props.columns?.map(
			(col: { props?: { label: string; data: unknown[] } }) => col?.props
		);
		const count = columns?.[0]?.data?.length;
		if (
			count > 10 &&
			columns.every(
				(c: { label: string; data: unknown[] }) =>
					typeof c?.label === 'string' &&
					Array.isArray(c.data) &&
					c.data.length === count &&
					c.data.every((v) => typeof v === 'string' || typeof v === 'number')
			)
		) {
			const rows = [
				columns.map((c: { label: string }) => c.label),
				...Array.from({ length: count }, (_, i) =>
					columns.map((c: { data: unknown[] }) => c.data[i])
				),
			];
			return (
				<div className="husk-visual pt-3">
					<Grid rows={rows} />
				</div>
			);
		}
		return <Table {...args} />;
	},
};
export const library = openuiLibrary.extend({
	components: {
		add: [
			...chatExtras,
			...panels.map((component) => ({
				component,
				slots: ['Card.children', 'TabItem.content', 'AccordionItem.content'],
			})),
		],
		override: [
			...checkedCharts,
			answerCode,
			searchableTable,
			responsiveStack,
			inlineModal,
			...controls,
		],
	},
});
