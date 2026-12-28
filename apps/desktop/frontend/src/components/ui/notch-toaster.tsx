import { NotchToaster } from 'notch-toast';
import { useToastDetails } from '@/lib/toast';
import { Button } from './button';
import {
	Dialog,
	DialogContent,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from './dialog';
import { ScrollBody } from './scroll-edges';
import './notch-toaster.css';

function close() {
	useToastDetails.setState({ current: null });
}

function ReportBody({ body, heading }: { body: string; heading: string }) {
	return (
		<>
			<DialogHeader
				className="flex-none border-b
					border-[color-mix(in_srgb,var(--husk-n200)_80%,transparent)] px-4
					py-3"
			>
				<div className="flex min-w-0 items-center gap-2 pr-8">
					<DialogTitle
						className="min-w-0 text-left text-[13px] leading-6 font-semibold
							[overflow-wrap:anywhere] text-neutral-800"
					>
						{heading}
					</DialogTitle>
				</div>
			</DialogHeader>
			<ScrollBody
				className="isolate min-w-0 overflow-hidden [&>div]:overscroll-contain"
				contentClassName="min-w-0 select-text px-4 py-3 text-[13px] leading-5 text-neutral-700 [overflow-wrap:anywhere]"
			>
				<div className="whitespace-pre-wrap">{body}</div>
			</ScrollBody>
		</>
	);
}

export function Toaster() {
	const details = useToastDetails((state) => state.current);
	return (
		<>
			<NotchToaster position="top-center" mode="floating" animation="fluid" />
			{details && (
				<Dialog
					open
					onOpenChange={(open) => {
						if (!open) close();
					}}
				>
					<DialogContent
						aria-describedby={undefined}
						className="flex max-h-[min(82dvh,calc(100dvh-2rem))]
							w-[calc(100vw-2rem)] max-w-xl flex-col gap-0 overflow-hidden p-0"
					>
						<ReportBody body={details.body} heading={details.heading} />
						{(details.action || details.cancel) && (
							<DialogFooter
								className="flex-none gap-2 border-t border-neutral-200 px-4 py-3
									sm:space-x-0"
							>
								{[details.cancel, details.action].map(
									(button, i) =>
										button && (
											<Button
												key={i}
												size="sm"
												variant={i ? 'default' : 'outline'}
												onClick={() => {
													close();
													button.onClick();
												}}
											>
												{button.label}
											</Button>
										)
								)}
							</DialogFooter>
						)}
					</DialogContent>
				</Dialog>
			)}
		</>
	);
}
