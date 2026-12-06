// SPDX-License-Identifier: GPL-2.0-or-later
// Presses the installer's screens by their controls, for the installer drive's test (images spec
// 004 FR-012): window.__glassineSteps is a list of steps, each run when its control is there and
// enabled; each is reported to the window (verb `log`), which prints it. A step:
//   { "wait": "#id" }              until it is on the screen
//   { "click": "#id" }             press it once it is there and not disabled
//   { "tick": "#id" }              tick a box that is there
//   { "type": "#id", "text": "x" } type into a field
//   { "ready": "plan" }            until the screen `plan` has rendered (data-ready on <html>)
//   { "text": "#id", "has": "x" }  until the control's text has x
//   { "until": "expression" }      until the JS expression is true
//   { "optional": true }           (with the above) skip the step when its control doesn't appear in 3 s
// Not part of the screens: the window loads it only with --steps.
(() => {
  const steps = window.__glassineSteps || [];
  const say = (line) => { try { window.webkit.messageHandlers.glassine.postMessage({ verb: 'log', line }); } catch (e) { /* not in the window */ } };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const find = (sel) => document.querySelector(sel);
  const enabled = (el) => el && !el.disabled && el.getAttribute('aria-disabled') !== 'true' && !el.classList.contains('is-disabled');
  async function until(f, ms, what) {
    const t0 = Date.now();
    for (;;) {
      let v = null;
      try { v = f(); } catch (e) { v = null; }
      if (v) return v;
      if (Date.now() - t0 > ms) throw new Error(`timed out waiting for ${what}`);
      await sleep(250);
    }
  }
  async function run() {
    say(`steps: ${steps.length}`);
    for (let i = 0; i < steps.length; i++) {
      const s = steps[i], wait = s.timeout || 180000, name = `${i + 1}/${steps.length} ${JSON.stringify(s)}`;
      try {
        if (s.optional) {
          const sel = s.wait || s.click || s.tick;
          try { await until(() => find(sel), 3000, sel); } catch (e) { say(`step ${name}: skipped`); continue; }
        }
        if (s.wait) await until(() => find(s.wait), wait, s.wait);
        else if (s.ready) await until(() => document.documentElement.dataset.ready === s.ready, wait, `screen ${s.ready}`);
        else if (s.click) { const el = await until(() => { const e = find(s.click); return enabled(e) && e; }, wait, s.click); el.click(); }
        else if (s.tick) { const el = await until(() => find(s.tick), wait, s.tick); if (!el.checked) el.click(); }
        else if (s.type) {
          const el = await until(() => find(s.type), wait, s.type);
          el.focus();
          el.value = s.text;
          el.dispatchEvent(new Event('input', { bubbles: true }));
        } else if (s.text) await until(() => (find(s.text) || {}).textContent && find(s.text).textContent.includes(s.has), wait, `${s.text} has ${s.has}`);
        else if (s.until) await until(() => (0, eval)(s.until), wait, s.until);
        say(`step ${name}: ok (screen ${document.documentElement.dataset.ready || '?'})`);
        await sleep(s.pause || 400);
      } catch (e) {
        say(`step ${name}: FAILED ${e.message}`);
        return;
      }
    }
    say('steps: done');
  }
  if (steps.length) run();
})();
