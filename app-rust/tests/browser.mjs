// Проверка терминала в браузере: node browser.mjs http://127.0.0.1:ПОРТ/ КЛЮЧ папка_для_снимков
// Открывает страницу в настоящем Chrome, печатает, выделяет, листает и меняет вкладки.
import puppeteer from 'puppeteer-core';
import {mkdirSync} from 'node:fs';
import assert from 'node:assert/strict';

const [address, key, out] = process.argv.slice(2);
mkdirSync(out, {recursive: true});
const browser = await puppeteer.launch({executablePath: process.env.CHROME ?? '/usr/bin/google-chrome', args: ['--no-sandbox']});
const open = async (url, view) => {
  const page = await browser.newPage();
  page.on('pageerror', e => { console.error('страница:', e.message); process.exitCode = 1; });
  page.on('console', m => console.log('console:', m.text()));
  await page.setViewport(view);
  await page.goto(url);
  return page;
};
const screen = page => page.$eval('#screen', el => [...el.children].map(row => row.textContent).join('\n'));
const wait = async (page, text) => {
  for (let i = 0; i < 100; i++) {
    if ((await screen(page)).includes(text)) return;
    await new Promise(r => setTimeout(r, 100));
  }
  throw new Error(`нет «${text}» на экране:\n${await screen(page)}`);
};
const step = async (name, run) => {
  try { await run(); console.log('ok  ', name); } catch (e) { console.error('FAIL', name, e.message); process.exitCode = 1; }
};

const page = await open(`${address}#${key}`, {width: 1100, height: 700});
const shot = name => page.screenshot({path: `${out}/${name}.png`});
const run = async text => { await page.keyboard.type(text); await page.keyboard.press('Enter'); };
await step('ключ уходит из адреса', () => assert.equal(page.url(), address));
await step('команда выполняется', async () => { await page.waitForFunction(() => rows.some(r => r.textContent.includes('$'))); await run('echo $((6*7))-web'); await wait(page, '42-web'); });
await step('кириллица, цвет и широкие знаки', async () => {
  await run(`printf '\\e[1;31mкрасный\\e[0m \\e[44m синий \\e[0m 世界 ✓ ┌──┐\\n'`);
  await wait(page, '世界 ✓ ┌──┐');
});
await step('размер взят у окна', async () => {
  const [rows, cols] = await page.evaluate(() => [fit.rows, fit.cols]);
  await run('stty size');
  await wait(page, `${rows} ${cols}`);
});
await shot('web-1-desktop');
await step('Ctrl+C', async () => {
  // Ctrl+C отбрасывает всё, что программа ещё не прочитала, как и в любом терминале.
  const settle = () => new Promise(r => setTimeout(r, 1000));
  await run('sleep 100');
  await settle();
  await page.keyboard.down('Control');
  await page.keyboard.press('KeyC');
  await page.keyboard.up('Control');
  await settle();
  await run('echo after-c'); await wait(page, '\nafter-c');
});
await step('история листается колесом', async () => {
  await run('seq 300');
  await wait(page, '300');
  await page.mouse.move(400, 300);
  await page.mouse.wheel({deltaY: -3000});
  await page.waitForFunction(() => state.offset > 50);
  await shot('web-2-history');
  await page.click('#down');
  await page.waitForFunction(() => state.offset === 0);
});
await step('выделенное копируется', async () => {
  await run('clear; echo select-me-please');
  await page.waitForFunction(() => rows.some(r => r.textContent === 'select-me-please'));
  const box = await page.evaluate(() => { const r = rows.find(r => r.textContent === 'select-me-please').getBoundingClientRect(); return {x: r.x, y: r.y + r.height / 2, w: cell.w}; });
  await page.mouse.move(box.x + 1, box.y);
  await page.mouse.down();
  await page.mouse.move(box.x + box.w * 9, box.y, {steps: 5});
  await page.mouse.up();
  assert.equal(await page.evaluate(() => selected()), 'select-me');
});
await step('вторая вкладка', async () => {
  await page.evaluate(() => send({do: 'new', kind: 'termux'}));
  await page.waitForFunction(() => tabs.length === 2 && tab === tabs[1].id);
  await new Promise(r => setTimeout(r, 3000));
  await run('echo second');
  await wait(page, '\nsecond');
  await shot('web-3-tabs');
  await page.evaluate(() => send({do: 'close', tab: tabs[1].id}));
  await page.waitForFunction(() => tabs.length === 1);
});
await step('меню и клавиши', async () => {
  await page.click('#panel');
  await page.click('#more');
  await shot('web-4-menu');
  await page.keyboard.press('Escape');
});
const phone = await open(`${address}#${key}`, {width: 390, height: 780, isMobile: true, hasTouch: true, deviceScaleFactor: 2});
await step('телефон', async () => {
  await phone.waitForFunction(() => rows.length > 5);
  await phone.evaluate(() => input.focus());
  await phone.keyboard.type('echo phone');
  await phone.keyboard.press('Enter');
  await wait(phone, '\nphone');
  await phone.screenshot({path: `${out}/web-5-phone.png`});
});
const stranger = await browser.createBrowserContext();
const locked = await stranger.newPage();
await step('без ключа спрашивает ключ', async () => {
  await locked.goto(address);
  await locked.waitForSelector('#ask[open]');
  await locked.type('#ask-text', 'wrong-key');
  await locked.keyboard.press('Enter');
  await locked.waitForFunction(() => $('ask').open && /не подош|did not work/.test($('ask-about').textContent));
  await locked.screenshot({path: `${out}/web-6-key.png`});
  await locked.type('#ask-text', key);
  await locked.keyboard.press('Enter');
  await locked.waitForFunction(() => rows.length > 5);
});
await browser.close();
