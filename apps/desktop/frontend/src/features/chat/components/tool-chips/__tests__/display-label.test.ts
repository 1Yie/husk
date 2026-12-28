import { readFileSync } from 'node:fs';
import { parse } from 'smol-toml';
import { activity } from '../display-label';
import { toolIconFor, computerStepIcon } from '../tool-activity';
import { Wrench } from '@keyline-icons/react';
import { expect, test } from 'vitest';
import {
	toolPresentation,
	displayToolLabel,
	toolCatalogLabel,
	summarizeCodeModeResult,
} from '@/features/chat/components/tool-chips/display-label';

test('a finished Code Mode report with no file changes is one line', () => {
	const text = JSON.stringify({
		execution_id: 'abc',
		invocation: 'completed',
		view: { applied: 0, publication: 'published' },
	});
	expect(summarizeCodeModeResult(text)).toBe('已完成，没有改动文件。');
});

test('a failed Code Mode report shows the host reason', () => {
	const text = JSON.stringify({
		invocation: 'failed',
		publication: 'none',
		reason: 'snapshot byte budget exceeded',
	});
	expect(summarizeCodeModeResult(text)).toBe(
		'失败：snapshot byte budget exceeded'
	);
});

test('a program result replaces the status line', () => {
	const text = JSON.stringify({
		execution_id: 'abc',
		summary: '分析当前工作区',
		invocation: 'completed',
		result: 'husk\n  crates',
		view: { applied: 1 },
	});
	expect(summarizeCodeModeResult(text)).toBe('husk\n  crates');
});

test('a report keeps the model summary apart from the result', () => {
	const text = JSON.stringify({
		execution_id: 'abc',
		summary: '分析当前工作区',
		expected_effect: '返回目录树',
		invocation: 'completed',
		view: { applied: 0, publication: 'published' },
	});
	expect(summarizeCodeModeResult(text)).toBe(
		'分析当前工作区，已完成，没有改动文件。'
	);
});

test('ordinary tool output stays untouched', () => {
	expect(summarizeCodeModeResult('{"ok":true}')).toBeNull();
});

test('legacy control events share the script tool title', () => {
	expect(displayToolLabel('code_mode')).toBe(displayToolLabel('codemode'));
	expect(toolCatalogLabel('code_mode')).toBe(toolCatalogLabel('codemode'));
});

test('all bundled tools and the web alias have Chinese catalog labels', () => {
	const catalog = readFileSync(
		'../../../crates/host/assets/tools.toml',
		'utf8'
	);
	const { tools, aliases } = parse(catalog) as unknown as {
		tools: Record<string, Record<string, string>>;
		aliases: Record<string, string>;
	};
	expect(tools).toHaveProperty('tool_search');
	for (const [id, tool] of Object.entries(tools)) {
		expect(toolCatalogLabel(id), id).toMatch(/\p{Script=Han}/u);
		expect(toolPresentation(id), id).toMatchObject({
			name_zh: tool.name_zh,
			icon: tool.icon,
			running: tool.running,
			done: tool.done,
		});
		expect(toolIconFor(id), id).not.toBe(Wrench);
	}
	for (const [alias, name] of Object.entries(aliases)) {
		expect(toolPresentation(alias)).toBe(toolPresentation(name));
	}
});

test('compound actions resolve through the bundled UI catalog', () => {
	expect(Object.keys(activity.todo)).toHaveLength(7);
	expect(Object.keys(activity.verbs).sort()).toEqual(
		Object.keys(activity.icons).sort()
	);
	for (const id of Object.keys(activity.verbs))
		expect(computerStepIcon(id), id).not.toBe(Wrench);
	for (const id of Object.keys(activity.retired))
		expect(toolIconFor(id), id).not.toBe(Wrench);
	expect(activity.skill_query).toBe('查询技能');
});
