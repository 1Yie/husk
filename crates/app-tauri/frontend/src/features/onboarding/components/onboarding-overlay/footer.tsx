import {
	ArrowLeft,
	ArrowRight,
	Briefcase,
	Check,
	FolderPlus,
} from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import type { OnboardingStep } from '@/lib/settings-bus';
import { type ModelFooterState } from '../step-model';
import { type OnboardingFinishAction } from '../step-ready';

interface FooterProps {
	step: Exclude<OnboardingStep, 0>;
	modelFooter: ModelFooterState;
	finishing: boolean;
	hasWorkspace: boolean;
	hasOffice: boolean;
	onBack: () => void;
	onFinish: (action: OnboardingFinishAction) => void;
	navigateStep: (next: OnboardingStep) => void;
}

export function OnboardingFooter({
	step,
	modelFooter,
	finishing,
	hasWorkspace,
	hasOffice,
	onBack,
	onFinish,
	navigateStep,
}: FooterProps) {
	const footerBusy = (step === 2 && modelFooter.saving) || finishing;
	return (
		<footer
			data-onboarding-footer
			className="border-hairline flex-none border-t bg-white px-6 py-3 sm:px-10"
		>
			<div
				className="mx-auto flex w-full max-w-3xl flex-wrap items-center
					justify-between gap-2"
			>
				<Button
					type="button"
					variant="outline"
					size="sm"
					className="gap-1.5"
					disabled={footerBusy}
					onClick={onBack}
				>
					<ArrowLeft className="size-3.5" />
					上一步
				</Button>

				<div className="flex flex-wrap items-center gap-2">
					{step === 1 ? (
						<Button
							type="button"
							size="sm"
							className="gap-1.5"
							onClick={() => navigateStep(2)}
						>
							下一步
							<ArrowRight className="size-3.5" />
						</Button>
					) : step === 2 ? (
						modelFooter.showAddForm ? (
							<>
								<Button
									type="button"
									variant="ghost"
									size="sm"
									className="text-neutral-500"
									disabled={modelFooter.saving}
									onClick={() => navigateStep(3)}
								>
									暂时跳过
								</Button>
								<Button
									type="button"
									size="sm"
									className="gap-1.5"
									disabled={!modelFooter.canSave || modelFooter.saving}
									onClick={modelFooter.submit}
								>
									{modelFooter.saving ? '保存中…' : '保存并继续'}
									<ArrowRight className="size-3.5" />
								</Button>
							</>
						) : (
							<Button
								type="button"
								size="sm"
								className="gap-1.5"
								onClick={() => navigateStep(3)}
							>
								下一步
								<ArrowRight className="size-3.5" />
							</Button>
						)
					) : hasWorkspace ? (
						<Button
							type="button"
							size="sm"
							className="gap-1.5"
							disabled={finishing}
							onClick={() => onFinish('close')}
						>
							<Check className="size-3.5" />
							完成并返回工作区
						</Button>
					) : (
						<>
							<Button
								type="button"
								variant="ghost"
								size="sm"
								className="text-neutral-500"
								disabled={finishing}
								onClick={() => onFinish('close')}
							>
								先进入主页
							</Button>
							{hasOffice && (
								<Button
									type="button"
									variant="outline"
									size="sm"
									className="gap-1.5"
									disabled={finishing}
									onClick={() => onFinish('office')}
								>
									<Briefcase className="size-3.5" />
									进入工作模式
								</Button>
							)}
							<Button
								type="button"
								size="sm"
								className="gap-1.5"
								disabled={finishing}
								onClick={() => onFinish('workspace')}
							>
								<FolderPlus className="size-3.5" />
								打开项目文件夹
							</Button>
						</>
					)}
				</div>
			</div>
		</footer>
	);
}
