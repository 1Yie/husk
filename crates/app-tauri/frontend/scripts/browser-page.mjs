// Run the exact WebView initialization script in two real engines without external network access.
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { chromium, webkit } from 'playwright';

for (const engine of [webkit, chromium]) {
	const browser = await engine.launch();
	try {
		const page = await browser.newPage();
		await page.addInitScript({
			path: fileURLToPath(
				new URL('../../../agent-browser/src/scripts/page.js', import.meta.url)
			),
		});
		let downloads = 0;
		await page.route('**/*', (route) =>
			route.request().url().endsWith('/report')
				? (downloads++, route.fulfill({ body: 'one download' }))
				: route.fulfill({
						contentType: 'text/html; charset=utf-8',
						body: `
      <label>合同名称<input id="name"></label><input type="password" placeholder="密码" value="hidden-fixture">
      <select aria-label="城市"><option value="a">杭州</option><option value="b">上海</option></select>
      <button onclick="document.querySelector('p').textContent='已查询'">查询</button>
      <button onclick="this.textContent='已删除'">删除</button><p>待查询</p>`,
					})
		);
		await page.goto('https://fixture.test/');
		const run = (step, id = 1) =>
			page.evaluate(
				([step, id]) => window.__huskPageStep(location.origin, id, step),
				[step, id]
			);
		const read = async () => JSON.parse((await run({ action: 'read' })).result);
		const { elements } = await read();
		assert.equal(elements.length, 4);
		assert.equal(JSON.stringify(elements).includes('hidden-fixture'), false);
		const [input, select, query, remove] = elements.map((t) => t.ref);
		assert.match(input, /^@r[1-9][0-9]+$/);
		await page.emulateMedia({ reducedMotion: 'reduce' });
		const field = page.locator('#name');
		await field.evaluate((el) => {
			el.style.cssText = 'outline:none!important; margin-top:120vh';
		});
		const original = await field.getAttribute('style');
		const size = () =>
			field.evaluate((el) => {
				const { width, height } = el.getBoundingClientRect();
				return [width, height];
			});
		const before = await size();
		assert.equal((await run({ action: 'highlight', target: input })).highlighted, true);
		await page.waitForTimeout(100);
		assert.equal(
			await field.evaluate((el) => {
				const rect = el.getBoundingClientRect();
				const style = getComputedStyle(el);
				return (
					rect.top >= 0 &&
					rect.bottom <= innerHeight &&
					(style.boxShadow.includes('inset') || style.filter.includes('drop-shadow')) &&
					document.activeElement !== el
				);
			}),
			true
		);
		assert.equal(await field.inputValue(), '');
		assert.deepEqual(await size(), before);
		await field.evaluate((el) => Promise.all(el.getAnimations().map((a) => a.finished)));
		assert.equal(await field.getAttribute('style'), original);
		assert.equal(await field.evaluate((el) => getComputedStyle(el).boxShadow), 'none');
		assert.equal(await field.evaluate((el) => getComputedStyle(el).filter), 'none');
		await field.evaluate((el) => el.removeAttribute('style'));
		await page.emulateMedia({ reducedMotion: 'no-preference' });
		assert.equal(
			(await run({ action: 'fill', target: input, value: '合同一' })).result,
			'Updated'
		);
		await run({ action: 'select', target: select, options: 'b' });
		assert.equal(await page.locator('select').inputValue(), 'b');
		for (const mismatch of [{ name: '删除' }, { role: 'link' }]) {
			assert.equal(
				(await run({ action: 'click', target: { ...elements[2], ...mismatch } })).interrupted,
				true
			);
		}
		assert.equal(await page.locator('p').innerText(), '待查询');
		assert.equal((await run({ action: 'click', target: elements[2] })).clickDispatched, true);
		assert.equal(
			(await run({ action: 'wait_for', target: { text: '已查询' } })).result,
			'Matched'
		);
		await run({ action: 'click', target: remove });
		assert.equal(await page.getByText('已删除', { exact: true }).count(), 1);
		await page.locator('#name').click();
		await page.keyboard.type('Extra');
		assert.equal((await run({ action: 'click', target: query })).wait, 'user');
		assert.equal((await run({ action: 'capture_check' })).wait, 'user');
		await page.waitForTimeout(1550);
		assert.equal(
			(await run({ action: 'wait_for_load', waitForPage: true })).result,
			'Loaded'
		);
		assert.match((await run({ action: 'capture_check' })).error, /sensitive input/);
		await page.locator('[type=password]').evaluate((el) => el.removeAttribute('value'));
		assert.ok((await run({ action: 'capture_check' })).stamp);
		assert.match((await run({ action: 'capture_check', target: input })).error, /Stale screenshot reference/);
		assert.equal(
			(await run({ action: 'click', target: query })).interrupted,
			true
		);
		const fresh = await read();
		assert.notEqual(fresh.elements[0].ref, input);
		assert.match(fresh.elements[0].value, /Extra/);
		assert.equal(fresh.elements[1].value, 'b');
		assert.equal(fresh.elements[1].options[1].name, '上海');
		assert.equal(
			(await run({ action: 'fill', target: input, value: 'stale' }))
				.interrupted,
			true
		);
		assert.match(await page.locator('#name').inputValue(), /Extra/);
		await page.locator('[type=password]').focus();
		assert.equal((await run({ action: 'read' })).wait, 'private');
		assert.equal((await run({ action: 'capture_check' })).wait, 'private');
		await page.locator('#name').focus();
		assert.equal(
			(await run({ action: 'click', target: fresh.elements[2].ref }, 2))
				.interrupted,
			true
		);
		assert.ok(
			await page.evaluate(
				() =>
					window.__huskPageStep('https://wrong.test', 2, { action: 'read' })
						.error
			)
		);
		await page.evaluate(() => {
			document.body.innerHTML =
				'<table><tr><th>Name</th><th>Total</th></tr><tr><td>A</td><td>3</td></tr></table><ul>' +
				Array.from({ length: 125 }, (_, i) => '<li>' + i + '</li>').join('') +
				'</ul><input type="file"><a href="/report">Report</a><a href="https://external.test/report">Outside</a>';
		});
		const extract = async (kind, cursor) =>
			JSON.parse((await run({ action: 'extract', kind, cursor })).result);
		assert.deepEqual((await extract('table')).items, [
			['Name', 'Total'],
			['A', '3'],
		]);
		const list = await extract('list');
		assert.equal(list.items.length, 120);
		assert.deepEqual((await extract('list', list.nextCursor)).items, [
			'120',
			'121',
			'122',
			'123',
			'124',
		]);
		const old = await extract('list');
		await page.evaluate(() => document.querySelector('li').remove());
		assert.ok(
			(await run({ action: 'extract', kind: 'list', cursor: old.nextCursor }))
				.error
		);
		const files = await read();
		const frame = await run({
			action: 'capture_check',
			target: files.elements[0].ref,
		});
		assert.equal(frame.rect.length, 4);
		const file = files.elements.find((t) => t.role === 'file');
		await run({
			action: 'upload',
			stamp: (await run({ action: 'upload_check', target: file.ref })).stamp,
			target: file.ref,
			filename: 'sample.txt',
			data: btoa('test'),
		});
		assert.equal(
			await page.locator('input').evaluate((el) => el.files[0].name),
			'sample.txt'
		);
		assert.ok(
			(
				await run({
					action: 'download',
					target: files.elements.find((t) => t.name === 'Outside').ref,
				})
			).error
		);
		const step = {
			action: 'download',
			target: files.elements.find((t) => t.name === 'Report').ref,
		};
		assert.equal(downloads, 0);
		let response;
		for (let i = 0; i < 50; i++) {
			response = await run(step);
			if (!response.wait) break;
			await page.waitForTimeout(30);
		}
		assert.equal(response.download, btoa('one download'));
		assert.equal(downloads, 1);
		await page.evaluate(
			() =>
				(document.body.innerHTML =
					'<p>' +
					'合约'.repeat(14000) +
					'</p>' +
					'<button>查询</button>'.repeat(132))
		);
		const first = await read();
		assert.equal(first.elements.length, 120);
		assert.ok(first.truncated);
		let text = first.text,
			cursor = first.nextCursor;
		while (cursor) {
			const data = JSON.parse((await run({ action: 'read', cursor })).result);
			text += data.text;
			cursor = data.nextCursor;
		}
		assert.ok(text.startsWith('合约'.repeat(14000)));
		await page.evaluate(
			() =>
				(document.body.innerHTML =
					'<form role="search"><textarea role="combobox" name="q"></textarea><button type="submit">搜索</button></form><output></output>')
		);
		await page.evaluate(
			() =>
				(document.querySelector('form').onsubmit = (e) => {
					e.preventDefault();
					document.querySelector('output').textContent =
						document.querySelector('textarea').value;
				})
		);
		const search = JSON.parse(
			(await run({ action: 'find', target: { role: 'searchbox' } })).result
		);
		assert.equal(search.elements.length, 1);
		const box = page.locator('textarea');
		await box.evaluate((el) => {
			const output = document.querySelector('output');
			if (!output) throw new Error('Missing history list');
			el.addEventListener('focus', () => {
				output.textContent = '历史记录';
			});
		});
		const clickBox = { action: 'click', target: search.elements[0].ref };
		assert.equal((await run(clickBox)).clickDispatched, true);
		assert.equal(await page.locator('output').textContent(), '历史记录');
		await run({
			action: 'fill',
			target: search.elements[0].ref,
			value: '哔哩哔哩',
		});
		await page.evaluate(() => document.querySelector('textarea')?.setSelectionRange(1, 3));
		assert.equal((await run(clickBox)).clickDispatched, true);
		assert.deepEqual(
			await page.evaluate(() => {
				const el = document.querySelector('textarea');
				return [el?.selectionStart, el?.selectionEnd];
			}),
			[1, 3]
		);
		const submit = JSON.parse(
			(await run({ action: 'find', target: { role: 'button', name: '搜索' } }))
				.result
		);
		await run({ action: 'click', target: submit.elements[0].ref });
		assert.equal(await page.locator('output').textContent(), '哔哩哔哩');
		await page.evaluate(() => {
			const el = document.querySelector('textarea');
			if (!el) throw new Error('Missing search field');
			el.blur();
			el.addEventListener('focus', () => el.replaceWith(el.cloneNode()));
		});
		const replaced = (await read()).elements[0].ref;
		assert.equal((await run({ action: 'click', target: replaced })).interrupted, true);
		console.log(engine.name(), 'passed');
	} finally {
		await browser.close();
	}
}
