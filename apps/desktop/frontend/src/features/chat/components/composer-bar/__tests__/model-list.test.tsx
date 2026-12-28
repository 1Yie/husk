import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, test, vi } from 'vitest';
import {
	DropdownMenu,
	DropdownMenuContent,
} from '@/components/ui/dropdown-menu';
import { ModelPanel } from '../model-list';

const MODELS = [
	{
		provider: 'openai',
		model: 'gpt-6.3-astra',
		name: 'GPT 6.3 Astra',
	},
];

function setup() {
	const onSelect = vi.fn();
	const onBack = vi.fn();
	render(
		<DropdownMenu open>
			<DropdownMenuContent>
				<ModelPanel
					models={MODELS}
					activeModel="gpt-6.3-astra"
					activeProvider="openai"
					onSelect={onSelect}
					onBack={onBack}
				/>
			</DropdownMenuContent>
		</DropdownMenu>
	);
	const input = screen.getByLabelText('搜索模型');
	fireEvent.change(input, { target: { value: 'gpt' } });
	return { input, onSelect, onBack };
}

describe('ModelPanel search IME handling', () => {
	test.each([
		{ label: 'active composition', isComposing: true, keyCode: 13 },
		{
			label: 'WebKit compositionend before keydown (229)',
			isComposing: false,
			keyCode: 229,
		},
		{
			label: 'macOS WKWebView compositionend before keydown (13)',
			isComposing: false,
			keyCode: 13,
		},
	])(
		'Enter during $label does not select the model, then ordinary Enter does',
		(ime) => {
			const { input, onSelect } = setup();
			fireEvent.compositionStart(input);
			if (!ime.isComposing) fireEvent.compositionEnd(input);
			fireEvent.keyDown(input, {
				key: 'Enter',
				isComposing: ime.isComposing,
				keyCode: ime.keyCode,
			});
			if (ime.isComposing) fireEvent.compositionEnd(input);
			expect(onSelect).not.toHaveBeenCalled();

			fireEvent.keyDown(input, {
				key: 'Enter',
				isComposing: false,
				keyCode: 13,
			});
			expect(onSelect).toHaveBeenCalledTimes(1);
			expect(onSelect).toHaveBeenCalledWith(MODELS[0]);
		}
	);

	test('Escape during composition keeps the query, then ordinary Escape clears it', () => {
		const { input } = setup();
		fireEvent.compositionStart(input);
		fireEvent.compositionEnd(input);
		fireEvent.keyDown(input, {
			key: 'Escape',
			isComposing: false,
			keyCode: 27,
		});
		expect(input).toHaveValue('gpt');

		fireEvent.keyDown(input, {
			key: 'Escape',
			isComposing: false,
			keyCode: 27,
		});
		expect(input).toHaveValue('');
	});
});
