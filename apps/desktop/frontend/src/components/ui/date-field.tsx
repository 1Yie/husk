import { useRef, useState } from 'react';
import {
	CalendarDays,
	ChevronLeft,
	ChevronRight,
	ChevronDown,
} from '@keyline-icons/react';
import {
	DayPicker,
	useDayPicker,
	type DropdownProps,
	type DateRange,
	type ChevronProps,
} from 'react-day-picker';
import { zhCN } from 'react-day-picker/locale';
import { Select } from './select';
import { Button, buttonVariants } from '@/components/ui/button';
import {
	Popover,
	PopoverContent,
	PopoverTrigger,
} from '@/components/ui/popover';
import {
	DropdownMenu,
	DropdownMenuTrigger,
	DropdownMenuContent,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
} from '@/components/ui/dropdown-menu';
import { cn } from '@/lib/utils';
import { FOCUS_RING, INPUT_FRAME } from '@/lib/theme';

const dateFormat = new Intl.DateTimeFormat('zh-CN', {
	year: 'numeric',
	month: 'short',
	day: 'numeric',
});
// A restored draft carries ISO strings. A literal YYYY-MM-DD is a local
// calendar day, so avoid UTC midnight shifting it across the date boundary.
function asDate(raw: unknown) {
	if (!(raw instanceof Date) && typeof raw !== 'string') return;
	const date =
		typeof raw === 'string'
			? new Date(/^\d{4}-\d\d-\d\d$/.test(raw) ? raw + 'T00:00:00' : raw)
			: raw;
	return Number.isFinite(date.valueOf()) ? date : undefined;
}
function Chevron({ orientation }: ChevronProps) {
	const Icon =
		orientation === 'left'
			? ChevronLeft
			: orientation === 'right'
				? ChevronRight
				: ChevronDown;
	return <Icon size={15} />;
}
function revealCurrentOption(row: HTMLDivElement | null) {
	if (!row) return;
	// Wait for Radix to measure the portal and set the available height.
	const frame = requestAnimationFrame(() => {
		const list = row.closest('[role=group]');
		if (!list || !list.closest('[role=menu][data-state=open]')) return;
		row.focus({ preventScroll: true });
		list.scrollTop = row.offsetTop - (list.clientHeight - row.offsetHeight) / 2;
	});
	return () => cancelAnimationFrame(frame);
}
// Keep DayPicker's localized option labels and month bounds, but render
// both menus in Husk. Never mount a transparent native select over the caption.
function CalendarMenu({
	part,
	options = [],
	value,
	disabled,
}: DropdownProps & { part: 'year' | 'month' }) {
	const { months, goToMonth } = useDayPicker();
	const date = months[0].date;
	const trigger = useRef<HTMLButtonElement>(null);

	const restore = useRef(false);
	const year = part === 'year';
	const label = options.find((option) => option.value === value)?.label;
	return (
		<DropdownMenu>
			<DropdownMenuTrigger asChild>
				<Button
					ref={trigger}
					disabled={disabled}
					type="button"
					size="sm"
					variant="ghost"
					aria-label={(year ? '年份，' : '月份，') + label}
					className="data-[state=open]:bg-hover h-7 gap-1 rounded-md px-2
						text-[13px] tabular-nums"
				>
					{label}
					<ChevronDown className="text-text-muted size-3.5" />
				</Button>
			</DropdownMenuTrigger>
			<DropdownMenuContent
				align="center"
				collisionPadding={8}
				className="bg-card dark:bg-card min-w-24 overflow-hidden px-1.5 py-2"
				onEscapeKeyDown={() => {
					restore.current = true;
				}}
				onInteractOutside={() => {
					restore.current = false;
				}}
				onCloseAutoFocus={() => {
					if (restore.current) trigger.current?.focus({ preventScroll: true });
					restore.current = false;
				}}
			>
				<DropdownMenuRadioGroup
					className="relative
						max-h-[min(14rem,calc(var(--radix-dropdown-menu-content-available-height)-18px))]
						overflow-x-hidden overflow-y-auto overscroll-contain"
					value={String(value)}
					onValueChange={(v) => {
						restore.current = true;
						goToMonth(
							year
								? new Date(Number(v), date.getMonth(), 1)
								: new Date(date.getFullYear(), Number(v), 1)
						);
					}}
				>
					{options.map((option) => (
						<DropdownMenuRadioItem
							key={option.value}
							ref={option.value === value ? revealCurrentOption : undefined}
							className="h-8 text-[13px] tabular-nums
								data-[state=checked]:font-medium"
							disabled={option.disabled}
							value={String(option.value)}
						>
							{option.label}
						</DropdownMenuRadioItem>
					))}
				</DropdownMenuRadioGroup>
			</DropdownMenuContent>
		</DropdownMenu>
	);
}
const navButton = buttonVariants({
	variant: 'ghost',
	size: 'icon-sm',
	className: 'pointer-events-auto',
});
const calendar = {
	locale: zhCN,
	captionLayout: 'dropdown' as const,
	startMonth: new Date(1900, 0),
	endMonth: new Date(2100, 11),
	components: {
		Chevron,
		YearsDropdown: (props: DropdownProps) => (
			<CalendarMenu {...props} part="year" />
		),
		MonthsDropdown: (props: DropdownProps) => (
			<CalendarMenu {...props} part="month" />
		),
	},
	classNames: {
		root: 'relative text-[13px]',
		nav: 'absolute inset-x-0 top-0 flex justify-between pointer-events-none',
		button_previous: navButton,
		button_next: navButton,
		dropdowns: 'flex h-7 justify-center gap-1 mb-2',
		month_grid: 'w-full table-fixed',
		weekday: 'font-normal text-text-muted text-xs h-7',
		day: 'p-0 text-center',
		day_button: cn(
			'w-full h-8 rounded-md cursor-pointer hover:bg-hover',
			FOCUS_RING
		),
		selected: '[&_button]:bg-neutral-900 [&_button]:text-neutral-50',
		range_middle: '[&_button]:bg-neutral-100! [&_button]:text-neutral-900!',
		today: 'font-semibold underline underline-offset-4',
		disabled: 'opacity-40',
	},
};
const digits = (n: number) => String(n).padStart(2, '0');
const clockOptions = (length: number, unit: string) =>
	Array.from({ length }, (_, i) => ({
		value: digits(i),
		label: digits(i) + ' ' + unit,
	}));
const hours = clockOptions(24, '时');
const minutes = clockOptions(60, '分');

export type CalendarValue = Date | DateRange | undefined;
export function DateField({
	id,
	range,
	disabled,
	value,
	onChange,
	invalid,
	withTime = false,
}: {
	withTime?: boolean;
	id?: string;
	range: boolean;
	disabled: boolean;
	value: unknown;
	onChange: (value: CalendarValue) => void;
	invalid: boolean;
}) {
	const [open, setOpen] = useState(false);
	const stored = value as Partial<DateRange> | undefined;
	const from = asDate(range ? stored?.from : value);
	const to = range ? asDate(stored?.to) : undefined;
	const timed = withTime && !range;
	const hour = digits(from?.getHours() ?? 0);
	const minute = digits(from?.getMinutes() ?? 0);
	function changeTime(h: string, m: string) {
		if (!from) return;
		const next = new Date(from);
		next.setHours(Number(h), Number(m), 0, 0);
		onChange(next);
	}
	const label = from
		? dateFormat.format(from) +
			(timed ? ' ' + hour + ':' + minute : '') +
			(to ? ' – ' + dateFormat.format(to) : '')
		: range
			? '选择日期范围'
			: '选择日期';
	return (
		<Popover open={open} onOpenChange={setOpen}>
			<PopoverTrigger asChild>
				<Button
					id={id}
					type="button"
					disabled={disabled}
					aria-invalid={invalid}
					variant="ghost"
					className={cn(
						INPUT_FRAME,
						'w-full justify-between px-3 font-normal',
						timed && 'h-8 text-xs tabular-nums',
						!from && 'text-text-muted'
					)}
				>
					<span className="truncate">{label}</span>
					<CalendarDays className="text-text-muted" />
				</Button>
			</PopoverTrigger>
			<PopoverContent
				align="start"
				collisionPadding={8}
				className="bg-card dark:bg-card max-w-[calc(100vw-16px)] overflow-hidden
					p-2 motion-reduce:animate-none"
				aria-label={
					range ? '选择日期范围' : timed ? '选择日期和时间' : '选择日期'
				}
			>
				<div
					className="max-h-[calc(var(--radix-popover-content-available-height)-18px)]
						overflow-auto overscroll-contain p-1"
				>
					{range ? (
						<DayPicker
							{...calendar}
							mode="range"
							defaultMonth={from}
							selected={from ? { from, to } : undefined}
							onSelect={onChange}
						/>
					) : (
						<DayPicker
							{...calendar}
							mode="single"
							defaultMonth={from}
							selected={from}
							onSelect={(v) => {
								if (timed) {
									if (v) {
										const next = new Date(v);
										next.setHours(Number(hour), Number(minute), 0, 0);
										onChange(next);
									}
									return;
								}
								onChange(v);
								setOpen(false);
							}}
						/>
					)}
					<div
						className="border-hairline mt-2 flex items-center justify-between
							gap-2 border-t pt-2"
					>
						{timed ? (
							<>
								<Select
									ariaLabel="小时"
									triggerClassName="min-w-0 flex-1 px-2 tabular-nums"
									value={hour}
									options={hours}
									onChange={(h) => changeTime(h, minute)}
								/>
								<Select
									ariaLabel="分钟"
									triggerClassName="min-w-0 flex-1 px-2 tabular-nums"
									value={minute}
									options={minutes}
									onChange={(m) => changeTime(hour, m)}
								/>
							</>
						) : (
							<Button
								type="button"
								size="sm"
								variant="ghost"
								disabled={!from}
								onClick={() => onChange(undefined)}
							>
								清除
							</Button>
						)}
						<Button type="button" size="sm" onClick={() => setOpen(false)}>
							完成
						</Button>
					</div>
				</div>
			</PopoverContent>
		</Popover>
	);
}
