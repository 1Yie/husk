import { useMemo, useState } from 'react';
import { Check, RotateCcw } from '@keyline-icons/react';
import {
	type ComponentRenderProps,
	useGetFieldValue,
	useIsStreaming,
	useSetFieldValue,
	useTriggerAction,
} from '@openuidev/react-lang';
import {
	EditableTable as Grid,
	type EditableTableColumn,
	type EditableTableRow,
} from '@openuidev/react-ui/EditableTable';
import { Button } from '@/components/ui/button';

type Row = { id: string; values: (string | number)[] };
type Props = { name: string; columns: EditableTableColumn[]; data: Row[] };

export function EditableTable({ props }: ComponentRenderProps<Props>) {
	const { name, data = [] } = props;
	const getValue = useGetFieldValue();
	const setValue = useSetFieldValue();
	const trigger = useTriggerAction();
	const streaming = useIsStreaming();
	const [draft, setDraft] = useState<EditableTableRow[]>();
	// OpenUI stores cells by position. Keep model-supplied keys separate from the grid's row id.
	const columns = useMemo(
		() =>
			(props.columns ?? []).map((column, i) => ({
				...column,
				key: 'cell_' + i,
			})),
		[props.columns]
	);
	const saved = getValue(name, name);
	const baseline: Row[] = Array.isArray(saved) ? saved : data;
	const rows = useMemo<EditableTableRow[]>(
		() =>
			baseline.map((row) => ({
				id: row.id,
				...Object.fromEntries(
					columns.map(({ key }, i) => [key, row.values?.[i]])
				),
			})),
		[baseline, columns]
	);
	let count = 0;
	if (draft) {
		for (const [i, row] of draft.entries()) {
			for (const { key } of columns) if (row[key] !== rows[i]?.[key]) count++;
		}
	}
	function save() {
		if (!draft || streaming) return;
		const value = draft.map((row) => ({
			id: row.id,
			values: columns.map(({ key }) => row[key]),
		}));
		setValue(name, 'EditableTable', name, value);
		setDraft(undefined);
		void trigger('保存表格更改', name);
	}
	return (
		<div className="min-w-0" inert={streaming}>
			<Grid columns={columns} data={draft ?? rows} onDataChange={setDraft} />
			{count > 0 && (
				<div
					role="group"
					aria-label="表格更改"
					className="mt-2 flex flex-wrap items-center gap-2"
				>
					<span
						role="status"
						className="text-xs text-[var(--husk-fg-secondary)]"
					>
						已修改 {count} 处
					</span>
					<div className="ml-auto flex flex-wrap justify-end gap-2">
						<Button
							type="button"
							variant="ghost"
							size="sm"
							onClick={() => setDraft(undefined)}
						>
							<RotateCcw />
							重置
						</Button>
						<Button type="button" size="sm" onClick={save}>
							<Check />
							保存更改
						</Button>
					</div>
				</div>
			)}
		</div>
	);
}
