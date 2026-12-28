import assert from 'node:assert/strict';
import { parseArgs } from 'node:util';
import { chromium, webkit } from 'playwright';

// A button's icon, text or an overlapping tooltip can own the actual hit.
export async function checkCursor(locator, expected = 'pointer') {
	const result = await locator.evaluate((control) => {
		const rect = control.getBoundingClientRect();
		const x = rect.left + rect.width / 2;
		const y = rect.top + rect.height / 2;
		const hit = document.elementFromPoint(x, y);
		return {
			x,
			y,
			inside: control.contains(hit),
			cursor: hit && getComputedStyle(hit).cursor,
		};
	});
	assert.ok(result.inside, `Another element covers ${locator}`);
	const allowed = Array.isArray(expected) ? expected : [expected];
	assert.ok(
		allowed.includes(result.cursor),
		`Cursor over ${locator}: expected ${allowed.join(' or ')}, got ${result.cursor}`
	);
	return result;
}

// elementFromPoint misses a grip that still owns pointer capture. Check
// where the motion actually went while the mouse button is still held.
export async function checkPointerMove(locator) {
	const { x, y } = await checkCursor(locator);
	const page = locator.page();
	await locator.evaluate((control) => {
		window.__hoverTarget = null;
		window.addEventListener(
			'pointermove',
			(event) => {
				window.__hoverTarget = {
					inside: control.contains(event.target),
					cursor: getComputedStyle(event.target).cursor,
				};
			},
			{ once: true, capture: true }
		);
	});
	await page.mouse.move(x, y);
	assert.deepEqual(
		await page.evaluate(() => window.__hoverTarget),
		{
			inside: true,
			cursor: 'pointer',
		},
		String(locator)
	);
}

// Validate the whole command before creating a Vite server or building a fixture.
export function checkOptions(modes, modifiers = [], strings = []) {
	const { values, tokens } = parseArgs({
		options: Object.fromEntries([
			...[...modes, ...modifiers, 'webkit'].map((name) => [
				name,
				{ type: 'boolean' },
			]),
			...strings.map((name) => [name, { type: 'string' }]),
		]),
		tokens: true,
	});
	const seen = new Set();
	for (const token of tokens) {
		if (token.kind !== 'option')
			throw new Error('Unexpected argument separator');
		if (seen.has(token.name))
			throw new Error(`Duplicate option --${token.name}`);
		seen.add(token.name);
	}
	const selected = modes.filter((name) => values[name]);
	if (selected.length > 1)
		throw new Error(`Choose one check, received --${selected.join(' and --')}`);
	return {
		mode: selected[0],
		engine: values.webkit ? 'webkit' : 'chromium',
		values,
	};
}

export async function launchBrowser(engine, executablePath) {
	const browser = await (engine === 'webkit' ? webkit : chromium).launch({
		headless: true,
		...(engine === 'chromium' && executablePath ? { executablePath } : {}),
	});
	const actual = browser.browserType().name();
	console.log(`Playwright browser: ${actual} ${browser.version()}`);
	if (actual !== engine) {
		await browser.close();
		throw new Error(`Expected Playwright ${engine}, got ${actual}`);
	}
	return browser;
}
