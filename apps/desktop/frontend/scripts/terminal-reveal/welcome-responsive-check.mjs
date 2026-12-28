import assert from 'node:assert/strict';
import path from 'node:path';
import { mkdir, writeFile } from 'node:fs/promises';

export async function checkWelcomeResponsive({ browser, base }) {
	const output = process.env.WELCOME_RESPONSIVE_OUTPUT;
	assert.ok(
		output && path.isAbsolute(output),
		'WELCOME_RESPONSIVE_OUTPUT must be a fresh absolute directory'
	);
	await mkdir(output);
	const report = { browser: browser.version(), cases: [], errors: [] };
	const baseline = process.argv.includes('--welcome-responsive-baseline');
	try {
		for (const mac of [true, false]) {
			for (const zero of [false, true]) {
				const page = await browser.newPage({
					viewport: { width: 700, height: 840 },
				});
				page.on('pageerror', (error) => report.errors.push(error.message));
				await page.addInitScript((mac) => {
					Object.defineProperty(navigator, 'platform', {
						value: mac ? 'MacIntel' : 'Linux x86_64',
					});
					Object.defineProperty(navigator, 'userAgent', {
						value: mac
							? 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)'
							: 'Mozilla/5.0 (X11; Linux x86_64)',
					});
				}, mac);
				try {
					// Put a two-digit month in the last and penultimate week columns.
					await page.clock.setFixedTime(new Date(2026, 11, mac ? 6 : 13, 12));
					await page.goto(
						`${base}terminal-reveal.html?welcome-responsive${zero ? '&zero' : ''}`
					);
					const title = page.getByText('活跃对话', { exact: true });
					const card = page.locator('.chat-workspace-card');
					await card.getByRole('heading', { name: titles.unrooted }).waitFor();
					await page.evaluate(() =>
						window.welcomeResponsiveFixture.panels(false, 0)
					);
					await page.waitForTimeout(400);
					for (const scene of ['unrooted', 'workspace']) {
						await page.evaluate(
							(scene) => window.welcomeResponsiveFixture.scene(scene),
							scene
						);
						await card.getByRole('heading', { name: titles[scene] }).waitFor();
						for (const theme of ['light', 'dark']) {
							await page.evaluate(
								(theme) => window.workspacePanelsFixture.theme(theme),
								theme
							);
							for (const width of [513, 514, 600]) {
								await page.setViewportSize({ width: 700, height: 840 });
								const current = (await measure(card)).available;
								await page.setViewportSize({
									width: Math.round(700 + width - current),
									height: 840,
								});
								await page.waitForTimeout(80);
								const name = `${mac ? 'mac' : 'nonmac'}-${zero ? 'zero' : 'loaded'}-${scene}-${theme}-${width}`;
								const geometry = await measure(card);
								report.cases.push({ name, ...geometry });
								await page.screenshot({
									path: path.join(output, `${name}.png`),
								});
								assert.ok(Math.abs(geometry.available - width) < 0.6, name);
								await checkActions(page, scene);
								assert.equal(await title.count(), 0);
								checkLayout(geometry, name);
								if (baseline) return;
							}
						}
					}
					// A wide window can still have a narrow chat after both real panels open.
					await page.setViewportSize({ width: 1100, height: 840 });
					await page.evaluate(() => {
						window.welcomeResponsiveFixture.scene('workspace');
						window.welcomeResponsiveFixture.panels(true, 400);
					});
					await page.waitForTimeout(450);
					const squeezed = await measure(card);
					report.cases.push({
						name: `${mac}-${zero}-panels-squeezed`,
						...squeezed,
					});
					await page.screenshot({
						path: path.join(output, `${mac}-${zero}-panels-squeezed.png`),
					});
					assert.ok(squeezed.viewport >= 1100 && squeezed.available < 514);
					checkLayout(squeezed, 'panels squeezed');
					await checkActions(page, 'workspace');
					await page.evaluate(() =>
						window.welcomeResponsiveFixture.panels(false, 0)
					);
					await page.waitForTimeout(450);
					const restored = await measure(card);
					report.cases.push({
						name: `${mac}-${zero}-panels-restored`,
						...restored,
					});
					assert.ok(restored.available > 520);
					checkLayout(restored, 'panels restored');

					await page.evaluate(() =>
						window.welcomeResponsiveFixture.scene('office')
					);
					await page
						.getByRole('button', { name: /Fixture report.pdf/ })
						.waitFor();
					await page.setViewportSize({ width: 480, height: 840 });
					await checkActions(page, 'office');
					checkLayout(await measure(card), 'office narrow');
					assert.equal(await title.count(), 0);
					await page
						.getByRole('button', { name: /Fixture report.pdf/ })
						.click();
					assert.deepEqual(
						await page.evaluate(() =>
							window.settingsShellMetrics.calls
								.filter(({ args }) => args.op === 'open_path')
								.map(({ args }) => args.payload.path)
						),
						['/repo/out/report.pdf']
					);
					await page.screenshot({
						path: path.join(output, `${mac}-${zero}-office-narrow.png`),
					});
					report.cases.push({
						name: `${mac}-${zero}-office-narrow`,
						artifactsVisible: true,
					});

					await page.evaluate(() =>
						window.welcomeResponsiveFixture.scene('greeting')
					);
					await page.locator('.stream-scroll').waitFor();
					assert.equal(await title.count(), 0);
					await card
						.locator('.stream-scroll h2')
						.filter({ hasText: /repo/ })
						.waitFor();
					assert.equal(
						await card
							.getByRole('button', { name: '新建会话', exact: true })
							.count(),
						0
					);
					assert.ok(await page.locator('textarea').first().isVisible());
					report.cases.push({
						name: `${mac}-${zero}-existing-session`,
						greetingVisible: true,
					});

					await page.setViewportSize({ width: 840, height: 840 });
					await page.evaluate(() => window.settingsShellFixture.open());
					await page.getByRole('button', { name: '统计', exact: true }).click();
					const heatmap = page.locator('.min-w-\\[480px\\]');
					if (zero) {
						await page.getByText('暂无用量记录', { exact: true }).waitFor();
						assert.equal(await heatmap.count(), 0);
						report.cases.push({ name: `${mac}-settings-empty` });
					} else {
						await title.waitFor();
						await heatmap
							.getByText('近一年 1 个会话', { exact: true })
							.waitFor();
						await heatmap.scrollIntoViewIfNeeded();
						const settings = await heatmap.evaluate((el) => {
							const parent = el.parentElement;
							parent.scrollLeft = parent.scrollWidth;
							return {
								width: el.getBoundingClientRect().width,
								card: el.getBoundingClientRect().toJSON(),
								labels: [...el.querySelectorAll('span.absolute')].map(
									(node) => ({
										text: node.textContent,
										...node.getBoundingClientRect().toJSON(),
									})
								),
								display: getComputedStyle(el).display,
								overflow: getComputedStyle(parent).overflowX,
								viewport: parent.clientWidth,
								scrollWidth: parent.scrollWidth,
								scrollLeft: parent.scrollLeft,
							};
						});
						assert.equal(settings.labels.at(-1)?.text, '12月');
						checkHeatmap(settings, 'settings heatmap');
						assert.ok(settings.width >= 480);
						assert.equal(settings.display, 'block');
						assert.equal(settings.overflow, 'auto');
						assert.ok(
							settings.viewport < settings.scrollWidth &&
								settings.scrollLeft > 0
						);
						report.cases.push({ name: `${mac}-settings-scroll`, ...settings });
						await page.screenshot({
							path: path.join(output, `${mac}-settings-scroll.png`),
						});
					}
				} finally {
					await page.close();
				}
			}
		}
		assert.deepEqual(report.errors, [], 'no browser runtime errors');
	} finally {
		await writeFile(
			path.join(output, 'report.json'),
			JSON.stringify(report, null, 2)
		);
		console.log(
			JSON.stringify({
				output,
				cases: report.cases.length,
				errors: report.errors,
			})
		);
	}
}

const titles = {
	unrooted: '选择一个项目开始编程',
	workspace: '在 repo 开始新会话',
	office: '今天想做点什么？',
};

async function checkActions(page, scene) {
	const welcome = page.locator('.chat-workspace-card');
	const cta = welcome.getByRole('button', {
		name: scene === 'unrooted' ? '创建项目…' : '新建会话',
		exact: true,
	});
	assert.ok(
		await welcome
			.getByRole('heading', { name: titles[scene], exact: true })
			.isVisible()
	);
	assert.ok((await cta.isVisible()) && (await cta.isEnabled()));
	const key = scene === 'unrooted' ? 'open' : 'newSession';
	const before = await page.evaluate(
		(key) => window.welcomeResponsiveFixture.clicks()[key],
		key
	);
	await cta.click();
	assert.equal(
		await page.evaluate(
			(key) => window.welcomeResponsiveFixture.clicks()[key],
			key
		),
		before + 1
	);
	if (scene === 'unrooted') {
		const recent = welcome.getByRole('button', { name: /Recent fixture/ });
		assert.ok(await recent.isVisible());
		const beforeRecent = await page.evaluate(
			() => window.welcomeResponsiveFixture.clicks().recent
		);
		await recent.click();
		assert.equal(
			await page.evaluate(
				() => window.welcomeResponsiveFixture.clicks().recent
			),
			beforeRecent + 1
		);
	} else {
		assert.equal(
			await welcome.getByRole('button', { name: /Recent fixture/ }).count(),
			0
		);
	}
}

async function measure(card) {
	return card.locator('h2').evaluate((heading) => {
		const content = heading.parentElement;
		const container = content.parentElement;
		const css = getComputedStyle(container);
		return {
			viewport: innerWidth,
			available:
				container.clientWidth -
				parseFloat(css.paddingLeft) -
				parseFloat(css.paddingRight),
			container: container.getBoundingClientRect().toJSON(),
			content: content.getBoundingClientRect().toJSON(),
			overflow: container.scrollWidth - container.clientWidth,
			controls: [...content.querySelectorAll('h2, button')].map((node) =>
				node.getBoundingClientRect().toJSON()
			),
		};
	});
}

function checkLayout(geometry, name) {
	const { available, container, content, overflow, controls } = geometry;
	assert.ok(
		Math.abs(content.width - Math.min(520, available)) <= 1,
		`${name}: content fits up to 520px`
	);
	assert.ok(
		Math.abs(content.x + content.right - container.x - container.right) <= 1,
		`${name}: content is centered`
	);
	assert.ok(overflow <= 1, `${name}: no horizontal overflow`);
	assert.ok(controls.length >= 2);
	for (const control of controls) {
		assert.ok(
			control.width > 0 &&
				control.height > 0 &&
				control.left >= content.left - 1 &&
				control.right <= content.right + 1 &&
				control.top >= container.top - 1 &&
				control.bottom <= container.bottom + 1,
			`${name}: heading and actions fit inside the welcome page`
		);
	}
}

function checkHeatmap(geometry, name) {
	assert.ok(geometry.labels.length >= 11, `${name}: month labels are present`);
	for (let i = 0; i < geometry.labels.length; i++) {
		const label = geometry.labels[i];
		assert.ok(
			label.x >= geometry.card.x && label.right <= geometry.card.right,
			`${name}: ${label.text} stays in card`
		);
		if (i)
			assert.ok(
				geometry.labels[i - 1].right <= label.x,
				`${name}: month labels stay separate`
			);
	}
}
