import { cloneElement, isValidElement, useId } from 'react';
import type { ComponentProps, ReactNode } from 'react';
import { Switch } from './switch';

/** Stretch a single switch's native label across its row. The row and the
 *  control slot are positioned so the switch itself still receives clicks. */
export function useSwitchRow(
	title: ReactNode,
	description: ReactNode,
	action: ReactNode
) {
	const id = useId();
	if (
		typeof title !== 'string' ||
		(description != null && typeof description !== 'string') ||
		!isValidElement<ComponentProps<typeof Switch>>(action) ||
		action.type !== Switch ||
		action.props['aria-disabled'] === true ||
		action.props['aria-disabled'] === 'true'
	)
		return null;

	const controlId = action.props.id ?? id;
	const descriptionId = description ? `${id}-description` : undefined;
	return {
		label: (
			<label
				htmlFor={controlId}
				className={
					action.props.disabled
						? undefined
						: 'cursor-pointer after:absolute after:inset-0'
				}
			>
				{title}
			</label>
		),
		descriptionId,
		control: cloneElement(action, {
			id: controlId,
			'aria-describedby': action.props['aria-describedby'] ?? descriptionId,
		}),
	};
}
