import { screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { ToolChips, toolActivityPreview, type ToolChipRow } from '../index';
import { summarizeActivity, toolAction } from '../tool-activity';

function skill(chip: string, content?: string): ToolChipRow {
	return {
		id: 'skill-1',
		label: 'skill',
		chip,
		status: content === undefined ? 'running' : 'done',
		detail: content === undefined ? undefined : [content],
	};
}

test.each([
	['missing', [], 'missing'],
	['', ['one'], ''],
	['{"list":true}', [], ''],
	['{"list":true,"query":"page"}', ['one'], 'page'],
] as const)(
	'skill catalog results with preview %s are lookups',
	(chip, skills, detail) => {
		const row = skill(
			chip,
			JSON.stringify({ skills, total: skills.length, offset: 0 })
		);
		renderWithProviders(<ToolChips rows={[row]} />);
		const button = screen.getByRole('button', { name: /已查询技能/ });
		expect(button).not.toHaveAccessibleName(/加载技能|\{"list"/);
		expect(summarizeActivity([row], false, undefined, false)).toMatchObject({
			label: '已查询技能',
			detail,
		});
		expect(toolActivityPreview([row])).toBe(`查询技能 ${detail}`.trim());
	}
);

test('skill calls with explicit arguments distinguish list and load', () => {
	expect(toolAction(skill('{"list":true,"query":"docs"}'))).toMatchObject({
		label: '正在查询技能',
		detail: 'docs',
	});
	expect(toolAction(skill('{"name":"docs"}'))).toMatchObject({
		label: '正在加载技能',
		detail: 'docs',
	});
});

test('a returned skill frame identifies the actual skill even when the preview contains its argument', () => {
	const row = skill(
		'argument',
		'Skill `docs` — follow its instructions exactly.\n(source: Husk built-in)\n\n---\nBody\n---'
	);
	renderWithProviders(<ToolChips rows={[row]} />);
	expect(
		screen.getByRole('button', { name: /已加载技能.*docs/ })
	).toBeVisible();
	expect(toolActivityPreview([row])).toBe('加载技能 docs');
});

test.each([
	skill('docs'),
	skill('docs', '{"skills":[],"offset":0,'),
	skill('docs', 'Unknown skill'),
	skill('{"name":"docs"}', 'Unrecognized response'),
	{ ...skill('docs', 'Unknown skill'), status: 'aborted' as const },
])('ambiguous skill previews never claim a load ($status)', (row) => {
	expect(toolAction(row).label).toBe('技能');
	expect(toolActivityPreview([row])).not.toContain('加载技能');
});
