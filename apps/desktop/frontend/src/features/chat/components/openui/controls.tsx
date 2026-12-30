import {
	createContext,
	useContext,
	useEffect,
	useId,
	useMemo,
	useRef,
	useState,
} from 'react';
import {
	ACTION_STEPS,
	parseStructuredRules,
	useFormName,
	useFormValidation,
	useIsStreaming,
	useStateField,
	useTriggerAction,
	type ActionPlan,
	type ComponentRenderProps,
	type ElementNode,
} from '@openuidev/react-lang';
import { openuiLibrary } from '@openuidev/react-ui/genui-lib';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { Select } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { Label } from '@/components/ui/label';
import { Tabs, TabsList, TabsTrigger, TabsContent } from '@/components/ui/tabs';
import { CardHeader, CardTitle, CardDescription } from '@/components/ui/card';
import { EditableTable } from './editable-table';
import { DateField, type CalendarValue } from '@/components/ui/date-field';
import { cn } from '@/lib/utils';

const base = openuiLibrary.components;

type ActionProps = {
	label?: string;
	name?: string;
	icon?: ElementNode;
	action?: ActionPlan;
	size?: 'extra-small' | 'small' | 'medium' | 'large';
	type?: 'normal' | 'destructive';
	variant?: 'primary' | 'secondary' | 'tertiary';
	shape?: 'square' | 'circle';
};
// Match inline chat actions (Button sm). Let long labels wrap without
// letting the outline's border increase the height of a single-line row.
const actionSizes = {
	'extra-small': { text: 'min-h-6 px-2', icon: 'size-6' },
	small: { text: 'min-h-7 px-2.5', icon: 'size-7' },
	medium: { text: 'min-h-8', icon: 'size-8' },
	large: { text: 'min-h-9 px-4 text-sm', icon: 'size-9' },
};
function ActionButton({
	props,
	renderNode,
}: ComponentRenderProps<ActionProps>) {
	const trigger = useTriggerAction();
	const form = useFormName();
	const validation = useFormValidation();
	const disabled = useIsStreaming();
	const {
		action,
		icon,
		size,
		variant = icon ? 'secondary' : 'primary',
	} = props;
	const label = props.label ?? props.name ?? '';
	const dimensions = actionSizes[size ?? 'medium'] ?? actionSizes.medium;
	function invoke() {
		// Local state changes must remain available while the form is invalid.
		const submit =
			!action?.steps ||
			action.steps.some(
				(step) =>
					step.type === ACTION_STEPS.ToAssistant ||
					step.type === 'custom_action' ||
					(step.type === ACTION_STEPS.Run && step.refType === 'mutation')
			);
		if (
			variant === 'primary' &&
			submit &&
			validation &&
			!validation.validateForm()
		)
			return;
		void trigger(label, form, action);
	}
	return (
		<Button
			type="button"
			disabled={disabled}
			onClick={invoke}
			aria-label={icon ? label : undefined}
			variant={
				props.type === 'destructive'
					? 'destructive'
					: variant === 'primary'
						? 'default'
						: variant === 'secondary'
							? 'outline'
							: 'ghost'
			}
			size={icon ? 'icon-sm' : 'sm'}
			className={cn(
				icon
					? dimensions.icon
					: cn('h-auto py-0.5 whitespace-normal', dimensions.text),
				props.shape === 'circle' && 'rounded-full'
			)}
		>
			{icon ? renderNode(icon) : label}
		</Button>
	);
}

// Scope labels to this control, even if another answer has the same field name.
const FieldId = createContext<string | undefined>(undefined);
function Field({
	props,
	renderNode,
}: ComponentRenderProps<{ label: string; input: ElementNode; hint?: string }>) {
	const id = useId();
	const validation = useFormValidation();
	const input = props.input?.props;
	const raw = input?.name;
	const name = typeof raw === 'string' ? raw : (raw as { name?: string })?.name;
	const error = name && validation?.errors[name];
	const required = (input?.rules as { required?: boolean })?.required;
	return (
		<div className="flex min-w-0 flex-col gap-2">
			<Label htmlFor={id} className="leading-5">
				{props.label}
				{required && <span className="text-[var(--husk-error)]"> *</span>}
			</Label>
			<FieldId.Provider value={id}>{renderNode(props.input)}</FieldId.Provider>
			{error ? (
				<span role="alert" className="text-xs text-[var(--husk-error)]">
					{error}
				</span>
			) : props.hint ? (
				<span className="text-text-muted text-xs">{props.hint}</span>
			) : null}
		</div>
	);
}
type FieldProps = {
	name: string;
	value?: string;
	rules?: unknown;
	placeholder?: string;
};
function useValidation(
	{ name, value }: { name: string; value: unknown },
	rawRules: unknown
) {
	const disabled = useIsStreaming();
	const validation = useFormValidation();
	const id = useContext(FieldId);
	const rules = useMemo(() => parseStructuredRules(rawRules), [rawRules]);
	useEffect(() => {
		if (disabled || !validation || !rules.length) return;
		validation.registerField(name, rules, () => value);
		return () => validation.unregisterField(name);
	}, [disabled, validation, rules, name, value]);
	function validate(val: unknown) {
		if (rules.length) validation?.validateField(name, val, rules);
	}
	return {
		id,
		disabled,
		validate,
		invalid: Boolean(validation?.errors[name]),
		clear: () => validation?.clearFieldError(name),
	};
}
function useStringField(props: FieldProps) {
	const field = useStateField(props.name, props.value);
	return {
		...useValidation(field, props.rules),
		name: field.name,
		value: field.value ?? '',
		setValue: field.setValue,
	};
}
function DatePicker({
	props,
}: ComponentRenderProps<{
	name: string;
	value?: CalendarValue;
	mode?: string;
	rules?: unknown;
}>) {
	const field = useStateField<unknown>(props.name, props.value);
	const { validate, ...common } = useValidation(field, props.rules);
	return (
		<DateField
			{...common}
			range={props.mode === 'range'}
			value={field.value}
			onChange={(value) => {
				field.setValue(value);
				validate(value);
			}}
		/>
	);
}
type TextProps = FieldProps & { type?: string; rows?: number };
function TextField({
	props,
	multiline,
}: ComponentRenderProps<TextProps> & { multiline?: boolean }) {
	const { validate, clear, setValue, invalid, ...field } =
		useStringField(props);
	if (props.type?.toLowerCase() === 'password')
		return <span>请勿在对话中填写密码</span>;
	const common = {
		...field,
		placeholder: props.placeholder,
		'aria-invalid': invalid,
		'aria-label': field.id ? undefined : props.placeholder || field.name,
		onFocus: clear,
		onChange: (
			e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>
		) => {
			setValue(e.target.value);
			clear();
		},
		onBlur: (e: React.FocusEvent<HTMLInputElement | HTMLTextAreaElement>) =>
			validate(e.target.value),
	};
	return multiline ? (
		<Textarea {...common} rows={Math.min(12, Math.max(1, props.rows || 3))} />
	) : (
		<Input
			{...common}
			type={
				['number', 'url', 'email'].includes(props.type ?? '')
					? props.type
					: 'text'
			}
		/>
	);
}
function Selection({
	props,
}: ComponentRenderProps<
	FieldProps & {
		items: { props: { value: string; label: string } }[];
		size?: string;
	}
>) {
	const field = useStringField(props);
	const options = (props.items ?? [])
		.filter((i) => i?.props?.value)
		.map(({ props: p }) => ({ value: p.value, label: p.label || p.value }));
	return (
		<Select
			id={field.id}
			ariaLabel={field.id ? undefined : props.placeholder || field.name}
			placeholder={props.placeholder}
			triggerClassName={cn(
				'w-full min-w-0',
				props.size !== 'small' && 'h-9 text-sm',
				props.size === 'large' && 'h-10',
				field.invalid && 'border-[var(--husk-error)]'
			)}
			value={field.value}
			disabled={field.disabled}
			options={options}
			restoreKeyboardFocus
			onChange={(v) => {
				field.setValue(v);
				field.validate(v);
			}}
		/>
	);
}
type ToggleProps = {
	name: string;
	value?: Record<string, boolean>;
	variant?: string;
	items: {
		props: {
			name: string;
			label?: string;
			description?: string;
			defaultChecked?: boolean;
		};
	}[];
};
function Switches({ props }: ComponentRenderProps<ToggleProps>) {
	const field = useStateField(props.name, props.value);
	const disabled = useIsStreaming();
	const items = (props.items ?? []).filter((i) => i?.props?.name);
	const values = Object.fromEntries(
		items.map(({ props: i }) => [
			i.name,
			field.value?.[i.name] ?? i.defaultChecked ?? false,
		])
	);
	return (
		<div
			className={cn(
				'flex flex-col gap-3',
				props.variant === 'card' &&
					`rounded-xl border border-[var(--husk-border)] bg-[var(--husk-card)]
					p-3`,
				props.variant === 'sunk' && 'rounded-xl bg-neutral-100 p-3'
			)}
		>
			{items.map(({ props: i }) => (
				<label
					key={i.name}
					className="flex cursor-pointer items-center justify-between gap-3
						text-sm"
				>
					<span>
						{i.label || i.name}
						{i.description && (
							<span className="text-text-muted block text-xs">
								{i.description}
							</span>
						)}
					</span>
					<Switch
						disabled={disabled}
						checked={values[i.name]}
						onCheckedChange={(v) => field.setValue({ ...values, [i.name]: v })}
					/>
				</label>
			))}
		</div>
	);
}
type TabProps = {
	items: {
		props: { value: string; trigger: string; content: ElementNode[] };
	}[];
};
function AnswerTabs({ props, renderNode }: ComponentRenderProps<TabProps>) {
	const items = (props.items ?? []).filter((i) => i?.props?.value != null);
	const [selected, select] = useState<string>();
	const streaming = useIsStreaming();
	const previous = useRef<Map<string, number>>(undefined);
	const manual = useRef(false);
	useEffect(() => {
		if (!streaming || manual.current) return;
		const sizes = new Map(
			items.map(({ props: i }) => [
				i.value,
				JSON.stringify(i.content ?? []).length,
			])
		);
		if (previous.current)
			for (const [key, size] of sizes)
				if (size > (previous.current.get(key) ?? 0)) select(key);
		previous.current = sizes;
	}, [items, streaming]);
	const active = items.some((i) => i.props.value === selected)
		? selected
		: items[0]?.props.value;
	if (active == null) return null;
	return (
		<Tabs
			className="min-w-0"
			value={active}
			onValueChange={(v) => {
				manual.current = true;
				select(v);
			}}
		>
			<TabsList className="max-w-full justify-start overflow-x-auto">
				{items.map(({ props: i }) => (
					<TabsTrigger key={i.value} className="shrink-0" value={i.value}>
						{i.trigger || i.value}
					</TabsTrigger>
				))}
			</TabsList>
			{items.map(({ props: i }) => (
				<TabsContent className="mt-3 space-y-3" key={i.value} value={i.value}>
					{renderNode(i.content)}
				</TabsContent>
			))}
		</Tabs>
	);
}
function Header({
	props,
}: ComponentRenderProps<{ title?: string; subtitle?: string }>) {
	return (
		<CardHeader className="space-y-1 p-0">
			{props.title && (
				<CardTitle className="text-base leading-snug">{props.title}</CardTitle>
			)}
			{props.subtitle && (
				<CardDescription className="text-text-muted text-[13px]">
					{props.subtitle}
				</CardDescription>
			)}
		</CardHeader>
	);
}
type TagProps = {
	text: string;
	icon?: ElementNode;
	variant?: 'neutral' | 'info' | 'success' | 'warning' | 'danger';
	size?: 'sm' | 'md' | 'lg';
};
function Tag({ props, renderNode }: ComponentRenderProps<TagProps>) {
	const tone =
		props.variant === 'info'
			? 'sky'
			: props.variant === 'warning'
				? 'warn'
				: (props.variant ?? 'neutral');
	return (
		<Badge
			tone={tone}
			size={props.size === 'sm' ? 'sm' : 'md'}
			className={cn(
				'max-w-full self-start [&_svg]:size-3.5',
				props.size === 'lg' && 'px-3 py-1 text-sm'
			)}
		>
			{props.icon && renderNode(props.icon)}
			<span className="truncate">{props.text}</span>
		</Badge>
	);
}
function Tags({
	props,
	renderNode,
}: ComponentRenderProps<{ tags: string[]; size?: TagProps['size'] }>) {
	const tags = Array.isArray(props.tags) ? props.tags : [props.tags];
	return (
		<div className="flex flex-wrap gap-1.5">
			{tags.map((text, index) => (
				<Tag
					key={index}
					props={{ text, size: props.size }}
					renderNode={renderNode}
				/>
			))}
		</div>
	);
}
export const controls = [
	{ ...base.EditableTable, component: EditableTable },
	{ ...base.DatePicker, component: DatePicker },
	{ ...base.Tag, component: Tag },
	{ ...base.TagBlock, component: Tags },
	{ ...base.Button, component: ActionButton },
	{ ...base.IconButton, component: ActionButton },
	{ ...base.FormControl, component: Field },
	{ ...base.Input, component: TextField },
	{
		...base.TextArea,
		component: (args: ComponentRenderProps<TextProps>) => (
			<TextField {...args} multiline />
		),
	},
	{ ...base.Select, component: Selection },
	{ ...base.SwitchGroup, component: Switches },
	{ ...base.Tabs, component: AnswerTabs },
	{ ...base.CardHeader, component: Header },
];

export function FollowUps({
	props,
}: ComponentRenderProps<{ items: ElementNode[] }>) {
	const trigger = useTriggerAction();
	const streaming = useIsStreaming();
	return (
		<div role="group" aria-label="建议追问" className="flex flex-wrap gap-2">
			{props.items?.map((item, index) => {
				const text = String(item?.props?.text ?? '').trim();
				return (
					text && (
						<Button
							key={index}
							variant="outline"
							size="sm"
							type="button"
							className="h-auto min-h-8 whitespace-normal"
							disabled={streaming}
							onClick={() => void trigger(text)}
						>
							{text}
						</Button>
					)
				);
			})}
		</div>
	);
}
