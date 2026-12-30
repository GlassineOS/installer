// SPDX-License-Identifier: GPL-2.0-or-later
// The site with the core in the browser, in headless Chromium, against simulated devices
// (fake-usb.js) instead of a real one: no fixtures and no repository files, only the site as
// make web-site assembles it. The person's path: Start, Connect a device, the browser's chooser,
// the core's inspect over WebUSB, the check, the plan and its answers. What the core answers is
// compared with what the core's own tests say for the same facts, and every transfer the page
// sent is checked: reads only (getvar), nothing but GET_DESCRIPTOR on control, and the one
// other command, `reboot`, only in the session of the inspect, once, after the person's Restart
// it or the page closing (pagehide); never after the device was unplugged.
//
//   node web/test/live.js SITE_DIR
'use strict';
const assert = require('assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const puppeteer = require('puppeteer-core');
const { serve } = require('./serve.js');
const { installFakeUsb } = require('./fake-usb.js');
const { installFakeEdl, installFakeDir } = require('./fake-edl.js');
const zlib = require('zlib');
const crypto = require('crypto');

const ROOT = path.resolve(__dirname, '..', '..');
const SITE = path.resolve(process.argv[2] || path.join(ROOT, 'target/web-site'));
const SERIAL = 'SECRET-UNIT-1234';
const LEN = 65535;
const json = (rel) => JSON.parse(fs.readFileSync(path.join(ROOT, rel), 'utf8'));
// A device's answers: the variables of a facts snapshot of the core's tests (a FAIL for its
// nulls and anything else), and its serial number when asked.
function answers(fixture) {
  const v = json(`core/tests/fixtures/facts/${fixture}.json`).fastboot.variables;
  const out = Object.fromEntries(Object.entries(v).filter(([, x]) => x !== null));
  out.serialno = SERIAL;
  return out;
}
const BROWSER = { platform: 'browser', connections: ['usb-web'] };
// The pkg's exports: the three records, the descriptions' source, the host setup record and the
// inspect's Connection (its facts, and reboot in its session), nothing that writes.
// emergency_read reads a device in its emergency mode: list, read and restart only (004 FR-007).
// install_new, install_record_view and install_run: the installation, run by the core's executor
// (its writes go through the description's write rules; web/test/install.js runs it).
const EXPORTS = ['Connection', 'check', 'default', 'description', 'emergency_info', 'emergency_read', 'host_setup', 'initSync', 'inspect', 'install_new', 'install_record_view', 'install_run', 'plan', 'supplied_check'];
// What the site may load: its own files. Never the repository's records or descriptions.
const FORBIDDEN = /^(core|devices|fixtures|web|test)\//;

async function main() {
  if (!fs.existsSync(path.join(SITE, 'pkg/glassine_installer_web_bg.wasm'))) throw new Error(`${SITE}: no site with the core (make web-site)`);
  const requests = [];
  const server = await serve(0, { root: SITE, log: (r) => requests.push(r) });
  const base = `http://127.0.0.1:${server.address().port}/`;
  const exe = process.env.CHROMIUM || '/usr/bin/chromium';
  const noSandbox = process.env.WEB_NO_SANDBOX === '1' || process.getuid?.() === 0;
  const browser = await puppeteer.launch({ executablePath: exe, headless: true, args: [...(noSandbox ? ['--no-sandbox'] : []), '--disable-gpu'] });
  let failures = 0, passes = 0;
  const test = async (name, fn) => {
    try { await fn(); passes++; process.stdout.write(`ok - ${name}\n`); } catch (e) { failures++; process.stdout.write(`not ok - ${name}\n  ${String((e && e.stack) || e).split('\n').slice(0, 8).join('\n  ')}\n`); }
  };

  async function open(device, { edl = null, dir = null, noPicker = false } = {}) {
    const page = await browser.newPage();
    await page.setViewport({ width: 1280, height: 1000 });
    const problems = [];
    await page.setRequestInterception(true);
    page.on('request', (r) => {
      const u = new URL(r.url());
      if (r.method() !== 'GET') problems.push(`a ${r.method()} request: ${r.url()}`);
      if (u.protocol === 'data:' || u.protocol === 'blob:' || (u.hostname === '127.0.0.1' && u.port === String(server.address().port))) r.continue();
      else { problems.push(`request to another site: ${r.url()}`); r.abort(); }
    });
    page.on('console', (m) => { if (m.type() === 'error' || m.type() === 'warn') problems.push(`console ${m.type()}: ${m.text()}`); });
    page.on('pageerror', (e) => problems.push(`page error: ${e.message}`));
    page.on('requestfailed', (r) => problems.push(`request failed: ${r.url()} ${r.failure() && r.failure().errorText}`));
    page.on('response', (r) => { if (r.status() >= 400) problems.push(`HTTP ${r.status()}: ${r.url()}`); });
    await page.evaluateOnNewDocument(installFakeUsb, device);
    if (edl) await page.evaluateOnNewDocument(installFakeEdl, edl);
    if (dir) await page.evaluateOnNewDocument(installFakeDir, dir);
    if (noPicker) await page.evaluateOnNewDocument(() => { window.showDirectoryPicker = undefined; });
    return { page, problems };
  }
  const rendered = (page, route, timeout = 30000) => page.waitForFunction(
    (r) => document.documentElement.dataset.ready === r && document.documentElement.dataset.hash === location.hash, { timeout }, route);
  async function go(page, hash, route) {
    await page.evaluate((h) => { location.hash = h; }, hash);
    await rendered(page, route);
  }
  const text = (page) => page.evaluate(() => document.body.innerText);
  const usbLog = (page) => page.evaluate(() => window.__fakeUsb);
  // The site's records module, the same instance the screens use.
  const records = (page, fn, ...args) => page.evaluate(async (f, a) => {
    const r = await import('/records/index.js');
    return r[f](...a);
  }, fn, args);

  // The ids of the action bar's first buttons (those that have one), in order.
  const buttons = (page) => page.$$eval('.ins-actions .il-btn', (xs) => xs.map((x) => x.id).filter(Boolean).slice(0, 2));
  const outs = async (page) => (await usbLog(page)).outs.length;
  const pagehide = (page) => page.evaluate(() => { window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: false })); });
  // Lets queued work run (the core's futures, the fake's timers), for a check that nothing came.
  const settle = (page, ms = 500) => page.evaluate((t) => new Promise((r) => setTimeout(r, t)), ms);

  // From Start to the check, the way a person goes: two clicks in the page (the chooser is
  // the fake's, and answers at once).
  // query: the page's own query (?host=linux sets the system the page says it runs on).
  async function connect(page, query = '') {
    await page.goto(base + query + '#/start', { waitUntil: 'load' });
    await rendered(page, 'start');
    await page.click('#go-device');
    await rendered(page, 'reach');
    await page.click('#choose');
  }

  // Every transfer is the opening, the warm-up's dummy or one readable getvar NUL-padded to
  // the one length, and `reboot` exactly `reboots` times (0 or 1), last; the simulated device
  // decoded each as it was meant (its length bug included); only GET_DESCRIPTOR on control;
  // no other request of any kind.
  const ALLOWED_CALLS = ['requestDevice', 'requestDevice-emergency', 'open', 'controlTransferIn', 'claimInterface', 'releaseInterface', 'close'];
  function readOnly(log, { reboots = 0 } = {}) {
    assert.ok(log.outs.length >= 1, 'nothing was sent');
    assert.strictEqual(log.outs[0].cmd, 'getvar:product', 'the opening');
    assert.strictEqual(log.outs[0].len, 'getvar:product'.length, 'the opening is plain');
    for (const [i, t] of log.outs.entries()) {
      assert.strictEqual(t.endpoint, 1);
      if (i === 0) continue;
      if (i === 1) { assert.ok(t.allX && t.len === LEN, 'the warm-up dummy'); continue; }
      assert.strictEqual(t.len, LEN, `transfer ${i} (${t.cmd}) is not ${LEN} bytes`);
      assert.ok(t.nulPadded, `transfer ${i} is padded with something other than NUL`);
      assert.strictEqual(t.seen, t.cmd, `the device read transfer ${i} as ${t.seen}, not ${t.cmd}`);
      if (t.cmd === 'reboot') { assert.strictEqual(i, log.outs.length - 1, 'something was sent after the reboot'); continue; }
      assert.match(t.cmd, /^getvar:[A-Za-z0-9_.-]+(:[A-Za-z0-9_.-]+)?$/, `transfer ${i} is not one read: ${t.cmd}`);
      assert.notStrictEqual(t.cmd, 'getvar:all');
      assert.ok(!/serial/.test(t.cmd), `reads ${t.cmd}`);
    }
    assert.strictEqual(log.outs.filter((t) => t.cmd === 'reboot').length, reboots, 'reboots sent');
    for (const c of log.calls) assert.ok(ALLOWED_CALLS.includes(c.name), `the page called ${c.name}`);
    for (const c of log.calls.filter((x) => x.name === 'controlTransferIn')) {
      const [s] = c.args;
      assert.deepStrictEqual([s.requestType, s.recipient, s.request], ['standard', 'device', 6], 'a control transfer other than GET_DESCRIPTOR');
    }
    const filters = log.calls.find((c) => c.name === 'requestDevice').args[0].filters;
    assert.deepStrictEqual(filters, [{ classCode: 0xff, subclassCode: 0x42, protocolCode: 0x03 }], 'the chooser lists only fastboot interfaces');
  }

  await test('the pkg exports the records, the backup read and the installation run', async () => {
    const { page, problems } = await open({ vars: {} });
    await page.goto(base + '#/start', { waitUntil: 'load' });
    await rendered(page, 'start');
    const keys = await page.evaluate(async () => Object.keys(await import('/pkg/glassine_installer_web.js')).sort());
    assert.deepStrictEqual(keys, EXPORTS);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('the recorded Note Air: inspected live, the core’s check equals the recorded report', async () => {
    const { page, problems } = await open({ vars: answers('noteair-recorded-glassine-fastboot') });
    await connect(page);
    await rendered(page, 'check');
    const hash = await page.evaluate(() => location.hash);
    assert.match(hash, /^#\/check\?machine=live-1$/);
    const report = await records(page, 'inspect', 'live-1');
    // The report the program gives for the same answers read natively (make web-records): the
    // same in everything but where the installer ran.
    const want = { ...json('web/fixtures/reports/noteair-recorded-glassine-fastboot.json'), runs_on: BROWSER };
    assert.deepStrictEqual(report, want);
    // On the GlassineOS boot loader the install state can't be told: the check says so, and
    // there is no plan (the core refuses it), as the recorded report says.
    assert.strictEqual(report.supported, false);
    const t = await text(page);
    assert.match(t, /can’t tell what is on the Onyx Boox Note Air yet/);
    assert.ok((await page.$eval('.ins-head__machine', (x) => x.textContent)).includes('Onyx Boox Note Air'));
    const refused = await records(page, 'plan', 'live-1', {});
    assert.strictEqual(refused.status, 'refused');
    assert.deepStrictEqual(refused.reasons, want.reasons.slice(1));
    await go(page, '#/plan?machine=live-1', 'plan');
    assert.match(await text(page), /isn’t supported: there is no plan/);
    const log = await usbLog(page);
    readOnly(log);
    assert.ok(log.outs.length > 100, `only ${log.outs.length} transfers: not the reads the descriptions name`);
    assert.strictEqual(log.requested, 1);
    for (const s of [JSON.stringify(report), JSON.stringify(refused), t]) assert.ok(!s.includes(SERIAL), 'the serial number got into a record');
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('a stock Note Air: Check → Plan → answers, every record the core’s, one inspect', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') });
    await connect(page);
    await rendered(page, 'check');
    const report = await records(page, 'inspect', 'live-1');
    // The stock fixture is hand-made and holds fewer variables than an inspect reads: the device
    // answers FAIL to the others, and the live report has them as null. All else is the same.
    const want = json('web/fixtures/reports/noteair-stock-fastboot.json');
    const { machine, ...rest } = report, { machine: wantMachine, ...wantRest } = want;
    assert.deepStrictEqual(rest, { ...wantRest, runs_on: BROWSER });
    assert.deepStrictEqual(machine.usb, wantMachine.usb);
    for (const [k, v] of Object.entries(machine.fastboot.values)) assert.strictEqual(v, k in wantMachine.fastboot.values ? wantMachine.fastboot.values[k] : null, k);
    for (const k of Object.keys(wantMachine.fastboot.values)) assert.ok(k in machine.fastboot.values, `${k} not read`);
    assert.match(await text(page), /can run GlassineOS|^This is /m);
    // The session stays open: Restart it comes first, beside the plan (which stays the main way).
    assert.deepStrictEqual(await buttons(page), ['restart', 'plan']);
    assert.ok(!(await page.$eval('#restart', (x) => x.classList.contains('ins-primary'))));
    assert.match(await text(page), /left in its boot loader’s USB mode/);
    const sent = (await usbLog(page)).outs.length;
    await page.click('#plan');
    await rendered(page, 'plan');
    // The question first; then, for people, the untried steps are for developers only.
    assert.ok(await page.$('#needs-answers'));
    const golden = (g) => json(`core/tests/golden/${g}.json`);
    assert.deepStrictEqual((await records(page, 'plan', 'live-1', {})).steps.map((x) => x.id), golden('noteair-keep-stock').steps.map((x) => x.id));
    // Answering re-plans from the same facts: no new inspect.
    await page.evaluate(() => document.querySelectorAll('input[name="hw-emergency-cable"]')[0].click());
    await page.waitForFunction(() => document.documentElement.dataset.hash.includes('hardware.emergency-cable=yes') && document.documentElement.dataset.hash === location.hash && document.documentElement.dataset.ready === 'plan', { timeout: 15000 });
    await page.waitForSelector('#developer-only', { timeout: 15000 });
    assert.ok(await page.$eval('#confirm', (b) => b.disabled), 'people can’t confirm it');
    const p = await records(page, 'plan', 'live-1', { hardware: { 'emergency-cable': true } });
    assert.strictEqual(p.status, golden('noteair-cable-yes').status);
    assert.deepStrictEqual(p.steps.map((x) => x.id), golden('noteair-cable-yes').steps.map((x) => x.id));
    // A choice the core's tests never planned still gets the core's answer (with fixtures it had none).
    await page.evaluate(() => document.querySelectorAll('input[name="hw-emergency-cable"]')[1].click());
    await page.waitForFunction(() => document.documentElement.dataset.hash.includes('hardware.emergency-cable=no') && document.documentElement.dataset.hash === location.hash && document.documentElement.dataset.ready === 'plan', { timeout: 15000 });
    await page.waitForSelector('#refused', { timeout: 15000 });
    assert.strictEqual(await page.$$eval('li[data-step]:not(details li)', (x) => x.length), 0, 'a refused plan shows no steps');
    assert.strictEqual(await page.$('#no-record'), null);
    const log = await usbLog(page);
    assert.strictEqual(log.outs.length, sent, 'the plan sent something to the device');
    assert.strictEqual(log.requested, 1);
    readOnly(log);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('Restart it after the check: one padded reboot in the same session, nothing else', async () => {
    const { page, problems } = await open({ vars: answers('noteair-recorded-glassine-fastboot') });
    await connect(page);
    await rendered(page, 'check');
    // The device has to be reached in another mode: Restart it is the first and the main action.
    assert.deepStrictEqual(await buttons(page), ['restart', 'reach-again']);
    assert.ok(await page.$eval('#restart', (x) => x.classList.contains('ins-primary')));
    assert.ok(!(await page.$eval('#reach-again', (x) => x.classList.contains('ins-primary'))));
    const way = await page.$eval('#left-in-usb-mode', (x) => x.textContent);
    assert.match(way, /left in its boot loader’s USB mode/);
    assert.match(way, /Closing or reloading this page tries to restart it/);
    const before = await usbLog(page);
    readOnly(before);
    const n = before.outs.length, calls = before.calls.length;
    await page.click('#restart');
    await page.waitForSelector('#device-restarted', { timeout: 15000 });
    let log = await usbLog(page);
    assert.strictEqual(log.outs.length, n + 1, 'Restart it sent more or less than one transfer');
    const last = log.outs[n];
    assert.deepStrictEqual([last.cmd, last.seen, last.len, last.nulPadded], ['reboot', 'reboot', LEN, true]);
    readOnly(log, { reboots: 1 });
    // Not a new session: no new chooser, open or claim; only the interface let go afterwards.
    assert.deepStrictEqual(log.calls.slice(calls).map((c) => c.name).filter((x) => x !== 'releaseInterface'), []);
    assert.strictEqual(log.requested, 1);
    assert.strictEqual(await page.$('#restart'), null, 'Restart it is still offered');
    // The device leaves the bus; closing the page now sends nothing.
    await page.waitForFunction(() => window.__fakeUsb.gone, { timeout: 5000 });
    await pagehide(page);
    await settle(page);
    log = await usbLog(page);
    assert.strictEqual(log.outs.length, n + 1, 'something was sent after the restart');
    assert.ok(!log.calls.some((c) => c.name === 'transferOut-unplugged'));
    assert.ok(await page.$('#device-restarted'));
    // Stop here: Start says what became of it, and offers no restart.
    await page.click('#stop');
    await rendered(page, 'start');
    assert.ok(await page.$('#device-restarted'));
    assert.strictEqual(await page.$('#restart'), null);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('Stop here and Reach it again with the session open: Restart it comes first there too', async () => {
    const { page, problems } = await open({ vars: answers('noteair-recorded-glassine-fastboot') });
    await connect(page);
    await rendered(page, 'check');
    const n = await outs(page);
    await page.click('#stop');
    await rendered(page, 'start');
    assert.ok(await page.$('#device-open #restart'), 'Start offers no restart');
    assert.match(await page.$eval('#device-open', (x) => x.textContent), /left in its USB mode.*Closing or reloading this page tries to restart it/s);
    await go(page, '#/check?machine=live-1', 'check');
    await page.click('#reach-again');
    await rendered(page, 'reach');
    assert.ok(await page.$('#device-open #restart'), 'Reach offers no restart');
    // It can't be read again before the restart: choosing would let go of its session.
    assert.ok(await page.$eval('#choose', (x) => x.disabled), 'Choose the device is offered with the session open');
    assert.strictEqual(await outs(page), n, 'leaving the check sent something');
    await page.click('#device-open #restart');
    await page.waitForSelector('#device-restarted', { timeout: 15000 });
    assert.ok(!(await page.$eval('#choose', (x) => x.disabled)), 'Choose the device stays off after the restart');
    assert.strictEqual((await usbLog(page)).requested, 1);
    const log = await usbLog(page);
    assert.strictEqual(log.outs.length, n + 1);
    readOnly(log, { reboots: 1 });
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('a boot loader that restarts without answering: the page says it is restarting', async () => {
    const { page, problems } = await open({ vars: answers('noteair-recorded-glassine-fastboot'), silentReboot: true });
    await connect(page);
    await rendered(page, 'check');
    const n = await outs(page);
    await page.click('#restart');
    await page.waitForSelector('#device-restarted', { timeout: 15000 });
    // The core's wait for the answer ends when the device leaves; it must not turn into a failure.
    await page.waitForFunction(() => window.__fakeUsb.calls.some((c) => c.name === 'releaseInterface' && window.__fakeUsb.gone), { timeout: 15000 });
    await settle(page);
    assert.strictEqual(await page.$('#device-failed'), null);
    assert.ok(await page.$('#device-restarted'));
    const log = await usbLog(page);
    assert.strictEqual(log.outs.length, n + 1);
    assert.strictEqual(log.calls.filter((c) => c.name === 'transferIn-unanswered').length, 1, 'the wait for the reboot’s answer');
    readOnly({ ...log, calls: log.calls.filter((c) => c.name !== 'transferIn-unanswered') }, { reboots: 1 });
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('unplugged after the check: the session ends, nothing is sent, the page says how to get out', async () => {
    const { page, problems } = await open({ vars: answers('noteair-recorded-glassine-fastboot') });
    await connect(page);
    await rendered(page, 'check');
    const n = await outs(page);
    await page.evaluate(() => window.__fakeUsb.unplug());
    await page.waitForSelector('#device-unplugged', { timeout: 15000 });
    assert.match(await text(page), /Hold its power button/);
    assert.strictEqual(await page.$('#restart'), null, 'Restart it offered for a device that is gone');
    assert.strictEqual(await page.$('#left-in-usb-mode'), null);
    // Closing the page now tries nothing either.
    await pagehide(page);
    await settle(page);
    const log = await usbLog(page);
    assert.strictEqual(log.outs.length, n, 'something was sent after the unplug');
    assert.ok(!log.calls.some((c) => c.name === 'transferOut-unplugged'), 'the page tried to send to the unplugged device');
    readOnly(log);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('the page closed with the session open: pagehide sends one padded reboot, once', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') });
    await connect(page);
    await rendered(page, 'check');
    const n = await outs(page);
    await pagehide(page);
    await page.waitForFunction((k) => window.__fakeUsb.outs.length > k, { timeout: 15000 }, n);
    await pagehide(page);
    await settle(page);
    const log = await usbLog(page);
    assert.strictEqual(log.outs.length, n + 1, 'pagehide sent more or less than one transfer');
    readOnly(log, { reboots: 1 });
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('the page reloaded with the session open: the reboot goes out before it is gone', async () => {
    const { page } = await open({ vars: answers('noteair-stock-fastboot') });
    await connect(page);
    await rendered(page, 'check');
    const n = await outs(page);
    await page.reload({ waitUntil: 'load' });
    // What the fake recorded as each transfer was made, kept across the reload.
    const kept = await page.evaluate(() => JSON.parse(sessionStorage.getItem('fakeUsb.outs') || '[]'));
    assert.strictEqual(kept.length, n + 1, `${kept.length - n} transfers on reload`);
    const last = kept[kept.length - 1];
    assert.deepStrictEqual([last.cmd, last.seen, last.len, last.nulPadded], ['reboot', 'reboot', LEN, true]);
    assert.strictEqual(kept.filter((t) => t.cmd === 'reboot').length, 1);
    assert.ok(kept.slice(2, -1).every((t) => /^getvar:/.test(t.cmd) && t.seen === t.cmd), 'not reads before the reboot');
    await page.close();
  });

  await test('a device not freshly started: the core refuses, the page asks for a fresh start', async () => {
    const { page, problems } = await open({ vars: answers('noteair-recorded-glassine-fastboot'), warm: true });
    await connect(page);
    await rendered(page, 'reach');
    await page.waitForFunction(() => location.hash.includes('state=notfresh') && document.documentElement.dataset.hash === location.hash, { timeout: 30000 });
    assert.match(await text(page), /Not freshly started/);
    const log = await usbLog(page);
    // The opening answered FAIL (the buffer held an old command): nothing more was sent.
    assert.strictEqual(log.outs.length, 1, 'went on after the opening was refused');
    readOnly(log);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('the chooser closed without a device: the page says so, nothing sent', async () => {
    const { page, problems } = await open({ vars: {}, cancel: true });
    await connect(page);
    await page.waitForSelector('#inspect-failed', { timeout: 30000 });
    assert.match(await text(page), /No device was chosen/);
    const log = await usbLog(page);
    assert.deepStrictEqual(log.outs, []);
    assert.deepStrictEqual(log.calls.map((c) => c.name), ['requestDevice']);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('a reload loses the device’s answers: the page says to connect again', async () => {
    const { page } = await open({ vars: {} });
    await page.goto(base + '#/check?machine=live-1', { waitUntil: 'load' });
    await page.waitForFunction(() => document.documentElement.dataset.ready === 'error', { timeout: 30000 });
    assert.match(await text(page), /Connect the device again/);
    await page.close();
  });

  await test('a picked file is checked by the core in the page: the record of the core’s tests, nothing sent', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') });
    await connect(page);
    await rendered(page, 'check');
    const sent = await outs(page), asked = requests.length;
    await go(page, '#/supply?machine=live-1&hardware.emergency-cable=yes', 'supply');
    assert.match(await text(page), /The Onyx Boox Note Air’s emergency programmer/);
    // The shipped description gives these two files the verdicts the core's tests recorded
    // (the others need the tests' own checksums or a device's report).
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'glassine-supplied-'));
    for (const name of ['fits-unknown', 'not-a-programmer']) {
      const file = path.join(dir, name + '.bin');
      fs.writeFileSync(file, Buffer.from(fs.readFileSync(path.join(ROOT, `web/fixtures/supplied/${name}.hex`), 'utf8').replace(/\s/g, ''), 'hex'));
      const input = await page.$('#file-input');
      await input.uploadFile(file);
      await page.waitForFunction((v) => { const f = document.querySelector('#file'); return f && f.dataset.verdict === v; }, { timeout: 15000 }, name);
      const got = await records(page, 'supplied', 'live-1', 'emergency-programmer');
      assert.deepStrictEqual(got.check, json(`web/fixtures/supplied/${name}.json`));
      assert.strictEqual(got.bytes === null, name === 'not-a-programmer', 'kept the bytes of a file that is never sent');
    }
    assert.strictEqual(await outs(page), sent, 'the check sent something to the device');
    assert.deepStrictEqual(requests.slice(asked).filter((r) => r !== null && !/^(index\.html|app\.js|records|screens|lib|pkg|vendor|interleaf|installer\.css)/.test(r)), [], 'the check fetched something');
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  // ---- the backup through the emergency mode (spec 004 FR-010) ----------------------------------

  const fixtureBytes = (name) => Buffer.from(fs.readFileSync(path.join(ROOT, `web/fixtures/supplied/${name}.hex`), 'utf8').replace(/\s/g, ''), 'hex');
  const sha = (b) => crypto.createHash('sha256').update(b).digest('hex');
  const PROGRAMMER = fixtureBytes('fits-unknown');
  // What the boot ROM reports: the description's chip and key (public values of the description).
  const PK = '7be49b72f9e4337223ccb84d6eccca4e61ce16e3602ac2008cb18b75babe6d09';
  const edlOpts = (more = {}) => ({ programmerSize: PROGRAMMER.length, pkHash: PK, ...more });
  // A plan that is ready (Confirm would let it start): the golden noteair-no-stock-developer's input.
  const PLAN_Q = 'machine=live-1&choice.keep-stock=no&hardware.emergency-cable=yes&developer=1';
  const edlLog = (page) => page.evaluate(() => { const { disk, ...rest } = window.__fakeEdl; return JSON.parse(JSON.stringify(rest)); });
  const tree = (page) => page.evaluate(() => window.__fakeDir.tree());
  const files = (t) => Object.keys(t).filter((k) => !k.endsWith('/')).sort();

  // Check, then Supply with the programmer picked and its warning confirmed, then Back up with the
  // folder chosen: the moment before the person clicks to choose the device.
  async function toBackup(page, query = '') {
    await connect(page, query);
    await rendered(page, 'check');
    await go(page, `#/supply?${PLAN_Q}`, 'supply');
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'glassine-supplied-'));
    const file = path.join(dir, 'programmer.elf');
    fs.writeFileSync(file, PROGRAMMER);
    await (await page.$('#file-input')).uploadFile(file);
    await page.waitForFunction(() => { const f = document.querySelector('#file'); return f && f.dataset.verdict === 'fits-unknown'; }, { timeout: 15000 });
    await page.click('#trust');
    await go(page, `#/backup?${PLAN_Q}`, 'backup');
    assert.ok(await page.$('#connect'), 'Back up doesn’t ask for the device');
    assert.ok(await page.$eval('#start-backup', (x) => x.disabled), 'the backup can start before a folder is chosen');
    await page.click('#choose-folder');
    await page.waitForFunction(() => document.querySelector('#folder').textContent === 'Backups', { timeout: 15000 });
    assert.ok(!(await page.$eval('#start-backup', (x) => x.disabled)));
  }

  // After the boot ROM's DONE only configure, getstorageinfo, read and power reset reach the
  // programmer, and never on RPMB (physical partition 3); before it only Sahara's packets.
  function readsOnly(log) {
    const xml = log.outs.filter((o) => o.xml);
    for (const { xml: x } of xml) {
      assert.ok(['configure', 'getstorageinfo', 'read', 'power'].includes(x.cmd), `the programmer was sent ${x.cmd}`);
      if (x.cmd === 'power') assert.strictEqual(x.attrs.value, 'reset');
      if ('physical_partition_number' in x.attrs) assert.ok(Number(x.attrs.physical_partition_number) < 3, `a ${x.cmd} on physical partition ${x.attrs.physical_partition_number}`);
    }
    return xml;
  }

  await test('the backup in the browser: Sahara, the supplied file, Firehose reads, stored and read back in the folder', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { edl: edlOpts(), dir: {} });
    await toBackup(page);
    await page.click('#start-backup');
    await page.waitForSelector('#backup-done', { timeout: 60000 });
    const t = await tree(page);
    const names = files(t);
    assert.strictEqual(names.length, 4, names.join(', '));
    const folder = names[0].split('/')[0];
    assert.match(folder, /^onyx-noteair-backup-\d{4}-\d\d-\d\d-\d{6}$/);
    assert.deepStrictEqual(names.map((n) => n.slice(folder.length + 1)), ['emmc-boot1.img.gz', 'emmc-boot2.img.gz', 'emmc-user.img.gz', 'manifest.json']);
    for (const n of names) assert.strictEqual(t[n].open, 0, `${n} is still open`);
    const manifest = JSON.parse(Buffer.from(await page.evaluate((p) => window.__fakeDir.bytes(p), `${folder}/manifest.json`), 'base64').toString());
    assert.strictEqual(manifest.manifest_format, 1);
    assert.strictEqual(manifest.kind, 'glassine-emergency-backup');
    assert.strictEqual(manifest.programmer_sha256, sha(PROGRAMMER));
    assert.deepStrictEqual(manifest.incomplete, []);
    assert.deepStrictEqual(manifest.disks.map((d) => [d.name, d.physical_partition, d.file]), [['emmc-user', 0, 'emmc-user.img.gz'], ['emmc-boot1', 1, 'emmc-boot1.img.gz'], ['emmc-boot2', 2, 'emmc-boot2.img.gz']]);
    // Each file is a gzip the command line reads, of the device's bytes, as the manifest says.
    for (const d of manifest.disks) {
      const raw = zlib.gunzipSync(Buffer.from(await page.evaluate((p) => window.__fakeDir.bytes(p), `${folder}/${d.file}`), 'base64'));
      const dev = Buffer.from(await page.evaluate((p) => window.__fakeEdl.disk(p), d.physical_partition), 'base64');
      assert.ok(raw.equals(dev), `${d.file} isn’t the device’s bytes`);
      assert.strictEqual(raw.length, d.size);
      assert.strictEqual(sha(raw), d.sha256);
    }
    const log = await edlLog(page);
    assert.strictEqual(log.uploaded, sha(PROGRAMMER), 'the boot ROM didn’t get the file the person picked');
    const xml = readsOnly(log);
    assert.strictEqual(xml.filter((o) => o.xml.cmd === 'configure').length, 1, 'configure sent more than once');
    assert.strictEqual(xml[xml.length - 1].xml.cmd, 'power', 'the device wasn’t restarted last');
    const run = await records(page, 'backupRun', 'live-1');
    assert.strictEqual(run.record.outcome, 'done');
    assert.strictEqual(run.record.restart, 'done');
    assert.match(await text(page), /restarts into its own system by itself/);
    assert.ok(await page.$('a.il-btn.ins-primary[href*="#/install"]'), 'no way on to the installation');
    readOnly(await usbLog(page));
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('a run cut off mid-image leaves only the .partial name; then the image is marked incomplete', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { edl: edlOpts({ hangAtRead: 4 }), dir: {} });
    await toBackup(page);
    await page.click('#start-backup');
    await page.waitForFunction(() => window.__fakeEdl.hung, { timeout: 30000 });
    await settle(page);
    // What a tab closed now leaves: the temporary name, its bytes still in the browser's own
    // temporary file (none under the name), no final name, no manifest.
    let t = await tree(page);
    let names = files(t);
    assert.strictEqual(names.length, 1, names.join(', '));
    assert.match(names[0], /\/emmc-user\.img\.gz\.partial$/);
    assert.deepStrictEqual([t[names[0]].size, t[names[0]].open], [0, 1]);
    // The read times out: the core marks the copy incomplete and stores the manifest saying so.
    await page.waitForSelector('#failed-run', { timeout: 30000 });
    t = await tree(page);
    names = files(t);
    const folder = names[0].split('/')[0];
    assert.deepStrictEqual(names.map((n) => n.slice(folder.length + 1)), ['emmc-user.img.gz.incomplete', 'manifest.json']);
    const manifest = JSON.parse(Buffer.from(await page.evaluate((p) => window.__fakeDir.bytes(p), `${folder}/manifest.json`), 'base64').toString());
    assert.deepStrictEqual(manifest.disks, []);
    assert.deepStrictEqual(manifest.incomplete.map((i) => [i.name, i.file]), [['emmc-user', 'emmc-user.img.gz.incomplete']]);
    const run = await records(page, 'backupRun', 'live-1');
    assert.strictEqual(run.record.outcome, 'failed');
    assert.ok(await page.$('#again'), 'no way to back up again');
    readsOnly(await edlLog(page));
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('Stop mid-image: the next request isn’t sent, the image is marked incomplete, the device restarted; leaving asks first', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { edl: edlOpts({ pauseAtRead: 2 }), dir: {} });
    await toBackup(page);
    const leave = () => page.evaluate(() => { const e = new Event('beforeunload', { cancelable: true }); window.dispatchEvent(e); return e.defaultPrevented; });
    assert.strictEqual(await leave(), false, 'leaving asks before the backup runs');
    await page.click('#start-backup');
    await page.waitForFunction(() => window.__fakeEdl.paused, { timeout: 30000 });
    assert.strictEqual(await leave(), true, 'leaving doesn’t ask while the backup runs');
    await page.waitForSelector('#stop-backup', { timeout: 15000 });
    const before = (await edlLog(page)).outs.length;
    await page.click('#stop-backup');
    await page.waitForFunction(() => document.querySelector('#stop-backup').disabled, { timeout: 15000 });
    await page.evaluate(() => window.__fakeEdl.release());
    await page.waitForSelector('#stopped', { timeout: 30000 });
    const log = await edlLog(page);
    const after = readsOnly({ outs: log.outs.slice(before) });
    assert.deepStrictEqual(after.map((o) => o.xml.cmd), ['power'], 'something but the restart was sent after Stop');
    const t = await tree(page);
    const names = files(t);
    const folder = names[0].split('/')[0];
    assert.deepStrictEqual(names.map((n) => n.slice(folder.length + 1)), ['emmc-user.img.gz.incomplete', 'manifest.json']);
    for (const n of names) assert.strictEqual(t[n].open, 0, `${n} is still open`);
    const manifest = JSON.parse(Buffer.from(await page.evaluate((p) => window.__fakeDir.bytes(p), `${folder}/manifest.json`), 'base64').toString());
    assert.deepStrictEqual(manifest.disks, []);
    assert.deepStrictEqual(manifest.incomplete.map((i) => [i.name, i.file]), [['emmc-user', 'emmc-user.img.gz.incomplete']]);
    const run = await records(page, 'backupRun', 'live-1');
    assert.deepStrictEqual([run.record.outcome, run.record.restart], ['stopped', 'done']);
    assert.match(await text(page), /restarts into its own system by itself/);
    // Stopping says nothing against the file: it stays chosen, unmarked.
    assert.ok((await records(page, 'supplied', 'live-1', 'emergency-programmer')).bytes);
    assert.ok(!(await records(page, 'deviceRefused', 'live-1', 'emergency-programmer', sha(PROGRAMMER))));
    assert.ok(await page.$('#again'), 'no way to back up again');
    assert.strictEqual(await leave(), false, 'leaving still asks after the backup ended');
    readOnly(await usbLog(page));
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('a programmer that hangs on a read past a boot area’s end: the Note Air never searches, the boot areas getstorageinfo doesn’t size aren’t read', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { edl: edlOpts({ probeHangs: true }), dir: {} });
    await toBackup(page);
    await page.click('#start-backup');
    await page.waitForSelector('#backup-done', { timeout: 60000 });
    assert.ok(!(await page.evaluate(() => window.__fakeEdl.hung)), 'a read went past a boot area’s end');
    const run = await records(page, 'backupRun', 'live-1');
    assert.deepStrictEqual([run.record.outcome, run.record.restart], ['done', 'done']);
    const names = files(await tree(page));
    const folder = names[0].split('/')[0];
    assert.deepStrictEqual(names.map((n) => n.slice(folder.length + 1)), ['emmc-user.img.gz', 'manifest.json']);
    const manifest = JSON.parse(Buffer.from(await page.evaluate((p) => window.__fakeDir.bytes(p), `${folder}/manifest.json`), 'base64').toString());
    assert.deepStrictEqual(manifest.disks.map((d) => d.name), ['emmc-user']);
    assert.deepStrictEqual(manifest.not_read.map((k) => k.name), ['emmc-boot1', 'emmc-boot2']);
    assert.ok(manifest.not_read.every((k) => /hangs on a read past the end/.test(k.why)), 'the manifest doesn’t say why');
    const reads = readsOnly(await edlLog(page)).filter(({ xml: x }) => x.cmd === 'read');
    assert.ok(reads.length > 0 && reads.every(({ xml: x }) => x.attrs.physical_partition_number === '0'), 'a boot area was read');
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('a file the boot ROM refuses: Back up says refused, the file is marked, nothing is read or stored', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { edl: edlOpts({ refuse: true }), dir: {} });
    await toBackup(page);
    await page.click('#start-backup');
    await page.waitForSelector('#refused', { timeout: 30000 });
    assert.match(await text(page), /didn’t accept the programmer/);
    assert.ok(await page.$('#another-file'));
    const log = await edlLog(page);
    assert.strictEqual(log.uploaded, sha(PROGRAMMER));
    assert.deepStrictEqual(readsOnly(log), [], 'something reached a programmer the boot ROM refused');
    assert.ok(log.outs.some((o) => o.sahara === 7), 'the boot ROM wasn’t asked to restart');
    assert.deepStrictEqual(files(await tree(page)), [], 'something was stored');
    // The refusal mark (004 FR-006): the file's bytes are gone, Supply says the device refused it.
    const got = await records(page, 'supplied', 'live-1', 'emergency-programmer');
    assert.strictEqual(got.bytes, null);
    assert.ok(await records(page, 'deviceRefused', 'live-1', 'emergency-programmer', sha(PROGRAMMER)));
    await page.click('#another-file');
    await rendered(page, 'supply');
    assert.strictEqual(await page.$eval('#file', (x) => x.dataset.refused), 'device');
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('a device that reports another key than described: nothing sent, the reports side by side', async () => {
    const other = 'ab'.repeat(32);
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { edl: edlOpts({ pkHash: other }), dir: {} });
    await toBackup(page);
    await page.click('#start-backup');
    await page.waitForSelector('#other-device', { timeout: 30000 });
    const log = await edlLog(page);
    assert.strictEqual(log.uploaded, null, 'the programmer was sent to another device');
    assert.ok(!log.outs.some((o) => o.sahara === 'data'), 'programmer bytes went out');
    assert.deepStrictEqual(readsOnly(log), []);
    assert.deepStrictEqual(files(await tree(page)), [], 'something was stored');
    const run = await records(page, 'backupRun', 'live-1');
    assert.strictEqual(run.record.outcome, 'other-device');
    assert.strictEqual(run.record.other_device.reported.pk_hash, other);
    assert.strictEqual(run.record.other_device.expected.pk_hash, PK);
    assert.deepStrictEqual(run.record.other_device.differs, ['pk_hash']);
    const rows = await page.$$eval('#other-device tr[data-key]', (xs) => xs.map((x) => [x.dataset.key, x.lastElementChild.textContent]));
    assert.deepStrictEqual(Object.fromEntries(rows).pk_hash, 'Differs');
    // Not the file's fault: it isn't marked refused.
    assert.ok(!(await records(page, 'deviceRefused', 'live-1', 'emergency-programmer', sha(PROGRAMMER))));
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('a plan that isn’t ready: Back up starts nothing', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { edl: edlOpts(), dir: {} });
    await connect(page);
    await rendered(page, 'check');
    await go(page, '#/backup?machine=live-1&hardware.emergency-cable=yes', 'backup');
    assert.ok(await page.$('#not-ready'));
    assert.strictEqual(await page.$('#start-backup'), null);
    assert.strictEqual(await page.$('#choose-folder'), null);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('a browser without the folder picker: Back up names the browsers and the command line', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { noPicker: true });
    await connect(page);
    await rendered(page, 'check');
    await go(page, `#/backup?${PLAN_Q}`, 'backup');
    assert.ok(await page.$('#nofolder'));
    assert.match(await text(page), /glassine-install emergency-read/);
    assert.strictEqual(await page.$('#start-backup'), null);
    // The address can't make a backup that doesn't exist, or mark a file refused.
    await go(page, `#/backup?${PLAN_Q}&state=refused`, 'backup');
    assert.strictEqual(await page.$('#refused'), null);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  // The host setup (core/src/host_setup.rs): the way out when the browser can't open or claim a
  // device. The fakes refuse as Chromium does (blink's usb_device.cc).
  const HOST_SETUP = json('web/fixtures/host-setup.json');
  // The setup line is shown whole and Copy puts it on the clipboard (or, without one, selects it).
  async function setupLine(page) {
    assert.strictEqual(await page.$eval('#host-setup-line', (x) => x.textContent), HOST_SETUP.linux.command);
    assert.strictEqual(await page.$eval('#host-setup-rules', (x) => x.textContent), HOST_SETUP.linux.rules);
    await page.click('#copy-host-setup');
    await page.waitForFunction(() => document.querySelector('#copy-host-setup').textContent !== 'Copy', { timeout: 5000 });
    const got = await page.evaluate(async () => {
      const label = document.querySelector('#copy-host-setup').textContent;
      return { label, text: label === 'Copied' ? await navigator.clipboard.readText() : getSelection().toString() };
    });
    assert.ok(['Copied', 'Selected: copy it'].includes(got.label), got.label);
    assert.strictEqual(got.text, HOST_SETUP.linux.command);
  }
  await browser.defaultBrowserContext().overridePermissions(base, ['clipboard-read', 'clipboard-write', 'clipboard-sanitized-write']);

  await test('the page’s host setup record is the core’s (the fixture the screens’ tests read)', async () => {
    const { page, problems } = await open({ vars: {} });
    await page.goto(base + '#/start', { waitUntil: 'load' });
    await rendered(page, 'start');
    assert.deepStrictEqual(await records(page, 'hostSetup'), HOST_SETUP);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('Linux, the emergency mode held by a kernel driver: Back up names it and shows the setup line, nothing sent', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { edl: edlOpts({ held: true }), dir: {} });
    await toBackup(page, '?host=linux');
    await page.click('#start-backup');
    await page.waitForSelector('#not-started #host-access', { timeout: 30000 });
    assert.deepStrictEqual(await page.$eval('#host-access', (x) => [x.dataset.host, x.dataset.kind]), ['linux', 'busy']);
    const t = await text(page);
    assert.match(t, /most likely the system’s own serial driver/);
    assert.match(t, /Unable to claim interface/);
    assert.doesNotMatch(t, /Zadig/);
    await setupLine(page);
    const log = await edlLog(page);
    assert.deepStrictEqual(log.outs, [], 'something was sent to a device the page couldn’t claim');
    // Claimed again while the host may still be letting go, then given up.
    assert.ok(log.calls.filter((c) => c === 'claimInterface').length >= 2, log.calls.join(' '));
    assert.deepStrictEqual(files(await tree(page)), [], 'something was stored');
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('Windows, the emergency mode not allowed to open: Back up names the WinUSB step with its USB id', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot') }, { edl: edlOpts({ denied: true }), dir: {} });
    await toBackup(page, '?host=windows');
    await page.click('#start-backup');
    await page.waitForSelector('#not-started #host-access', { timeout: 30000 });
    assert.deepStrictEqual(await page.$eval('#host-access', (x) => [x.dataset.host, x.dataset.kind]), ['windows', 'permission']);
    const emergency = HOST_SETUP.usb.filter((u) => u.modes.includes('onyx-noteair:emergency'));
    assert.strictEqual(emergency.length, 1);
    const id = `${emergency[0].vendor_id} ${emergency[0].product_id}`.toUpperCase();
    assert.match(await page.$eval('#winusb', (x) => x.textContent), new RegExp(`WinUSB.*Zadig.*USB ID is ${id},`));
    assert.strictEqual(await page.$('#host-setup-line'), null, 'a Linux line on Windows');
    const log = await edlLog(page);
    assert.deepStrictEqual(log.outs, []);
    // Not allowed is not retried.
    assert.deepStrictEqual(log.calls.filter((c) => c === 'open').length, 1, log.calls.join(' '));
    assert.ok(!log.calls.includes('claimInterface'));
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('Linux, the boot loader’s USB mode not allowed to open: Reach shows the setup line', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot'), denied: true });
    await connect(page, '?host=linux');
    await page.waitForSelector('#inspect-failed #host-access', { timeout: 30000 });
    assert.deepStrictEqual(await page.$eval('#host-access', (x) => [x.dataset.host, x.dataset.kind]), ['linux', 'permission']);
    assert.match(await text(page), /Not allowed to open the device/);
    assert.doesNotMatch(await text(page), /serial driver/, 'no driver is known to take this mode');
    await setupLine(page);
    const log = await usbLog(page);
    assert.deepStrictEqual(log.outs, []);
    assert.deepStrictEqual(log.calls.map((c) => c.name), ['requestDevice', 'open']);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('Linux, the boot loader’s USB mode held: Reach says what to close, no setup line (it unbinds nothing there)', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot'), held: true });
    await connect(page, '?host=linux');
    await page.waitForSelector('#inspect-failed #host-access', { timeout: 30000 });
    assert.deepStrictEqual(await page.$eval('#host-access', (x) => [x.dataset.host, x.dataset.kind]), ['linux', 'busy']);
    const t = await text(page);
    assert.match(t, /The device is in use/);
    assert.match(t, /Close any other program or browser tab that uses the device, unplug it/);
    assert.doesNotMatch(t, /serial driver/, 'no driver is known to take this mode');
    assert.strictEqual(await page.$('#host-setup-line'), null, 'a setup line that changes nothing for a held fastboot interface');
    assert.deepStrictEqual((await usbLog(page)).outs, []);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('another system, the device held: Reach says what to close, no setup line', async () => {
    const { page, problems } = await open({ vars: answers('noteair-stock-fastboot'), held: true });
    await connect(page, '?host=other');
    await page.waitForSelector('#inspect-failed #host-access', { timeout: 30000 });
    assert.strictEqual(await page.$('#host-setup-line'), null);
    assert.strictEqual(await page.$('#winusb'), null);
    assert.match(await text(page), /unplug it, plug it in again/);
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  // The installer drive (specs/004-installer-drive): the window's channel answers hello and facts
  // (here the facts of a PC whose only disk holds a system and has no room), the core in the page
  // plans. The person reaches Confirm with the whole disk erased, and the install request carries it.
  await test('the drive on a full disk: the check offers erasing it, and Confirm starts the install with that choice', async () => {
    const page = await browser.newPage();
    await page.setViewport({ width: 1280, height: 1000 });
    const problems = [];
    page.on('console', (m) => { if (m.type() === 'error') problems.push(`console ${m.type()}: ${m.text()}`); });
    page.on('pageerror', (e) => problems.push(`page error: ${e.message}`));
    const facts = fs.readFileSync(path.join(ROOT, 'core/tests/fixtures/facts/pc-arkane.json'), 'utf8');
    const manifest = fs.readFileSync(path.join(ROOT, 'core/tests/fixtures/releases/base-8gib.json'), 'utf8');
    await page.evaluateOnNewDocument((facts, manifest) => {
      window.__asked = [];
      window.webkit = { messageHandlers: { glassine: { postMessage: async (m) => {
        window.__asked.push(m);
        if (m.verb === 'hello') return { channel: 1, developer: true, settings: { language: 'en-us', keyboard: 'en-us' }, release: { name: 'test-release', manifest }, previous: null };
        if (m.verb === 'facts') return { facts };
        if (m.verb === 'install-start') return { ok: false, why: 'the test stops here' };
        return { error: 'refused', message: `the test does not answer ${m.verb}` };
      } } } };
    }, facts, manifest);
    const landed = (route) => page.waitForFunction((r) => document.documentElement.dataset.ready && document.documentElement.dataset.hash === location.hash && location.hash.startsWith('#/' + r + '?'), { timeout: 30000 }, route);
    await page.goto(base + '#/check?machine=this-pc', { waitUntil: 'load' });
    await landed('check');
    await page.waitForSelector('#make-room-erase', { timeout: 30000 });
    assert.ok(await page.$('#make-room-replace'), 'replacing the system is a choice too');
    assert.strictEqual(await page.$('#erase-disk'), null, 'nothing is chosen for the person');
    await page.click('#make-room-erase');
    await landed('plan');
    await page.waitForSelector('#erase-disk', { timeout: 30000 });
    await page.click('#confirm');
    await landed('confirm');
    await page.waitForSelector('#osname', { timeout: 30000 });
    assert.ok(await page.$eval('#install', (b) => b.tagName === 'BUTTON' && b.disabled), 'confirmable before the word was typed');
    await page.type('#osname', 'erase');
    await page.waitForFunction(() => document.querySelector('#install').tagName === 'BUTTON' && !document.querySelector('#install').disabled, { timeout: 10000 });
    await page.click('#install');
    await page.waitForFunction(() => window.__asked.some((m) => m.verb === 'install-start'), { timeout: 10000 });
    const sent = await page.evaluate(() => window.__asked.find((m) => m.verb === 'install-start'));
    assert.strictEqual(sent.answers.choices['erase-disk'], 'erase');
    assert.strictEqual(JSON.parse(sent.plan).status, 'ready');
    assert.ok(JSON.parse(sent.plan).erase, 'the plan that was confirmed erases the disk');
    assert.deepStrictEqual(problems, []);
    await page.close();
  });

  await test('the site loaded only its own files, the core among them', async () => {
    const bad = requests.filter((r) => r === null || FORBIDDEN.test(r));
    assert.deepStrictEqual(bad, []);
    assert.ok(requests.includes('pkg/glassine_installer_web_bg.wasm'), 'the core was never loaded');
  });

  await browser.close();
  server.close();
  process.stdout.write(`${passes} passed, ${failures} failed\n`);
  process.exit(failures ? 1 : 0);
}

main().catch((e) => { console.error(e); process.exit(2); });
