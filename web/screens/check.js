// SPDX-License-Identifier: GPL-2.0-or-later
// Check: what the machine is, its state, what it can do with GlassineOS, what an installation
// would do. From the check report; the plan record, where there is one, for the details.
// The report decides the variant: supported, not supported (no description matches), signals
// that contradict, a machine that has to be reached in another mode to be recognised, or a
// recognised machine whose plan is refused as it is (Secure Boot on, a disk too small).

import { html, Admonition, Actions, Page, Caps, CapRow, Table, Cross, Owed, saveJson } from '../lib/parts.js';
import { CAPABILITY, CAPABILITY_STATUS, STATE, CONNECTION, MODE, cap, list, human } from '../lib/words.js';
import { fate, erase, spaceRows, factRows, techRows, reportLines, stepList, systemView } from '../lib/model.js';
import { useDevice, isOpen, restartButton, DeviceCard, LEFT_IN_USB_MODE } from '../lib/device.js';

export function capView(c) {
  const w = CAPABILITY[c.id] || { name: c.id, body: '' };
  const mark = c.status === 'have' ? 'yes' : c.status === 'needs' ? 'wait' : 'no';
  return {
    mark, name: w.name, tag: CAPABILITY_STATUS[c.status] || c.status,
    tagCls: 'ins-tag' + (c.status === 'have' ? '' : c.status === 'lack' ? ' ins-tag--heavy' : ' ins-tag--dashed'),
    body: c.status === 'needs' && c.with ? `${w.body} It needs ${c.with}.` : w.body,
    untried: !c.tried,
  };
}

export const CapList = ({ caps }) => html`<${Caps}>${caps.map(capView).map((c) => html`<${CapRow} mark=${c.mark} name=${c.name} tag=${c.tag} tagCls=${c.tagCls}>
  <span class="ins-small ins-soft">${c.body}${c.untried ? ' Not tried on this machine yet.' : ''}</span></${CapRow}>`)}</${Caps}>`;

export function Fate({ f }) {
  const col = (kind, label, xs) => html`<section data-kind=${kind}><span class="il-label">${label}</span><ul class="ins-stack">${xs.map((x) => html`<li>${x}</li>`)}</ul></section>`;
  return html`<div class="ins-fate">${col('keep', 'Keep', f.keep)}${col('backup', 'Back up', f.backup)}${col('replace', 'Replace', f.replace)}${col('create', 'Create', f.create)}</div>`;
}

export const PartitionDetails = ({ plan }) => html`<details class="il-details"><summary>Every part of the storage the plan names</summary>
  <${Table} mono rows=${plan.partitions.map((x) => [x.partition, `${x.class}: ${x.actions.join(', ')}${x.size !== null ? ' · ' + human(x.size) : ''}${x.loses_files ? ' · files lost' : ''}`])} />
  <p class="ins-small ins-soft">${plan.imaged_partitions ? `${plan.imaged_partitions} other partitions are only read, into the backup; ` : ''}${plan.untouched_partitions} ${plan.imaged_partitions ? '' : 'other partitions '}are not touched.</p>
</details>`;

export function EraseNote({ s, e, extra, children }) {
  return html`<${Admonition} kind="danger" seal="!" label="Erases your files" title=${`Files on ${s.m.the} will be erased`} id="erase">
    <p>${cap(stepList(e.steps))} ${e.steps.length === 1 ? 'deletes' : 'delete'} everything on ${e.parts.length === 1 ? 'one part' : e.parts.length + ' parts'} of its storage${e.size ? ', ' + e.size : ''}.</p>
    <p>${e.inBackup ? 'They are in the backup: going back puts them back as they were.' : 'They are not in the backup. Copy what you want to keep to this computer first.'}</p>
    ${extra}
    ${children || html`<p><strong>Way out:</strong> copy what you want to keep first. Until you confirm, nothing changes.</p>`}
  </${Admonition}>`;
}

// What erasing the whole disk loses (the core's plan.erase): every partition with its size and
// what the installer knows of it, and the firmware's boot entries that start from the disk.
export function EraseDisk({ s, x }) {
  return html`<${Admonition} kind="danger" seal="!" label="Erases the whole disk" title=${`The whole of disk ${x.disk} will be erased`} id="erase-disk">
    <p>Every partition on it is deleted for good, ${x.partitions.length ? 'whatever it holds, ' : ''}and GlassineOS gets a new partition table alone. This is what the installer knows of it${x.model ? ' (' + x.model + ', ' + human(x.disk_size) + ')' : ''}:</p>
    <ul class="ins-stack ins-small" id="erase-list">${x.partitions.length ? x.partitions.map((q) => html`<li>Partition ${q.index}${q.name ? ' “' + q.name + '”' : ''}, ${human(q.size)}: ${q.what}</li>`) : html`<li>It has no partitions.</li>`}</ul>
    ${x.boot_entries.length ? html`<p class="ins-small">Firmware boot entries that start from this disk stay in the firmware’s list but start nothing any more: ${x.boot_entries.join(', ')}.</p>` : null}
    <p><strong>Way out:</strong> choose not to erase the disk under Change the choices. Until you confirm, nothing changes.</p>
  </${Admonition}>`;
}

// The plan summary of the report, where there is no plan record.
function fateOfSummary(s) {
  const p = s.report.plan;
  return {
    keep: [...p.keeps.map((x) => `${systemView(x).display}: kept, and it still starts`),
      ...(p.imaged_partitions && !p.backup_off ? [`${p.imaged_partitions} other parts of the storage: only read, into the backup`] : []),
      ...(p.untouched_partitions ? [`${p.untouched_partitions} other parts of the storage, not touched`] : [])],
    backup: p.backup_off ? ['No disk: the backup is off'] : p.backs_up.map((x) => cap(x.replace(/ \(whole disk\)$/, ', whole'))),
    replace: p.replaces.length ? [`${p.replaces.length} parts of the storage, written anew`] : ['Nothing'],
    create: ['GlassineOS', `${p.creates.length} new parts of the storage`],
  };
}

function Supported({ s }) {
  const r = s.report, p = s.plan, st = STATE[r.recognition.state];
  const e = p && erase(s);
  return html`
    ${(r.notes || []).length ? html`<${Admonition} label="Good to know" id="check-notes">${r.notes.map((x) => html`<p>${x}</p>`)}</${Admonition}>` : null}
    <section class="ins-stack">
      <h2 class="ins-h2">Its state now</h2>
      <div class="ins-card ins-card--strong"><span class="ins-card__title">${st ? st.name : r.recognition.state}</span><p>${st ? st.body : ''}</p></div>
      <details class="il-details"><summary>The states the installer tells apart</summary>
        <ul class="ins-caps ins-small">${Object.values(STATE).map((x) => html`<li><span class="ins-caps__text"><span class="ins-caps__name">${x.name}</span>${x.offer}</span></li>`)}</ul>
      </details>
    </section>
    <section class="ins-stack">
      <h2 class="ins-h2">What it can do with GlassineOS</h2>
      <${CapList} caps=${p ? p.capabilities : r.capabilities} />
    </section>
    <section class="ins-stack">
      <h2 class="ins-h2">What an installation would do</h2>
      <${Fate} f=${p ? fate(s) : fateOfSummary(s)} />
      ${p ? html`<${PartitionDetails} plan=${p} />` : null}
      ${e ? html`<${EraseNote} s=${s} e=${e} />` : null}
      ${p ? html`<${Table} head="Space it needs" rows=${spaceRows(s)} />` : html`<p class="ins-small"><${Owed}>The space it needs: there is no plan record for this machine yet</${Owed}></p>`}
    </section>
    <section class="ins-stack">
      <h2 class="ins-h2">How the installer reaches it from here</h2>
      <${Caps}>${(r.runs_on ? r.runs_on.connections : []).map((c) => html`<${CapRow} mark="yes" name=${(CONNECTION[c] || { name: c }).name}><span class="ins-small ins-soft">${(CONNECTION[c] || { note: '' }).note} ${MODE[r.mode] ? 'Now: ' + MODE[r.mode].charAt(0).toLowerCase() + MODE[r.mode].slice(1) + '.' : ''}</span></${CapRow}>`)}</${Caps}>
    </section>`;
}

function ShareReport({ s }) {
  const text = reportLines(s).join('\n');
  const json = JSON.stringify(s.report, null, 2);
  const save = () => saveJson('glassine-check-report.json', s.report);
  return html`<section class="ins-card ins-card--strong">
    <span class="ins-card__title">Share this report</span>
    <p class="ins-small">With it, the people who add devices to GlassineOS can see what this one would need. It holds no personal data and no value unique to this device: no serial number, no account, no files, no network address.</p>
    <pre class="ins-small" style="margin:8px 0 0; padding: 12px 16px; background: var(--sheet); color: var(--ink); border-radius: var(--v-ui-radius); font-family: var(--font-mono); font-size: 13px; line-height: 1.6; white-space: pre-wrap">${text}</pre>
    <div class="ins-buttons" style="margin-top:8px">
      <button type="button" class="il-btn" onClick=${() => navigator.clipboard && navigator.clipboard.writeText(json)}>Copy the report</button>
      <button type="button" class="il-btn" onClick=${save}>Save it as a file</button>
    </div>
  </section>`;
}

function NotSupported({ s }) {
  const r = s.report, rec = r.recognition;
  const signals = rec.signals;
  if (rec.result === 'conflict') {
    return html`<section class="ins-stack">
      <h2 class="ins-h2">What contradicts</h2>
      <${Caps}>${signals.map((g) => html`<${CapRow} mark=${g.result === 'true' ? 'yes' : 'no'} glyph=${html`<${Cross} />`} name=${g.result === 'true' ? 'Matches the description' : 'Doesn’t match the description'} tag=${g.result === 'true' ? 'Yes' : 'No'} tagCls=${'ins-tag' + (g.result === 'true' ? '' : ' ins-tag--heavy')}>
        <span class="ins-small ins-soft" style="font-family: var(--font-mono)">${g.test}${g.seen ? ' · seen: ' + g.seen : ''}</span></${CapRow}>`)}</${Caps}>
    </section><${ShareReport} s=${s} />`;
  }
  return html`<section class="ins-stack">
      <h2 class="ins-h2">What is missing</h2>
      <${Caps}>
        <${CapRow} mark="no" glyph=${html`<${Cross} />`} name="A device description" tag="No" tagCls="ins-tag ins-tag--heavy"><span class="ins-small ins-soft">No description matches this hardware, so the installer doesn’t know which parts of it it may write.</span></${CapRow}>
      </${Caps}>
      <details class="il-details"><summary>What the check compared</summary>
        <${Table} mono rows=${signals.map((g) => [g.test, `${g.result}${g.seen ? ' (seen: ' + g.seen + ')' : ''}`])} />
      </details>
    </section><${ShareReport} s=${s} />`;
}

// A disk without room (spec 001 FR-012g): the ways to make it, as real choices, here and on
// the plan. Neither is preselected; each opens the plan that carries it, which lists what is
// lost and is confirmed by typing (the replaced system's name, or "erase") on the next screens.
export function MakeRoom({ s }) {
  const m = s.plan && s.plan.make_room;
  if (!m) return null;
  const input = (choices) => ({ ...s.input, choices: { ...s.input.choices, ...choices } });
  const names = m.replace.map((x) => systemView(x.system, x.name).display);
  const link = (choices) => s.link('plan', {}, input(choices));
  return html`<section class="ins-stack" id="make-room">
    <h2 class="ins-h2">Make room for GlassineOS</h2>
    <p>Disk ${m.disk} has ${human(m.free)} free and GlassineOS needs ${human(m.needs)}. You choose how it gets the room. Nothing is written until you confirm, on the last screen, after seeing everything that is lost.</p>
    <div class="ins-grid">
      ${m.replace.length ? html`<div class="ins-card" id="room-replace">
        <span class="ins-card__title">Replace ${list(names)}</span>
        <p class="ins-small">${cap(list(names))} and everything on ${m.replace.length === 1 ? 'it' : 'them'} is deleted, and GlassineOS takes the room. You confirm it by typing ${m.replace.length === 1 ? 'its' : 'the first one’s'} name.${m.erase ? '' : ' If that is still not enough room, the plan says so.'}</p>
        <div class="ins-buttons"><a class="il-btn" id="make-room-replace" href=${link(Object.fromEntries(m.replace.map((x) => [x.choice, x.value])))}>Replace ${list(names)}</a></div>
      </div>` : null}
      ${m.erase ? html`<div class="ins-card" id="room-erase">
        <span class="ins-card__title">Erase the whole disk</span>
        <p class="ins-small">Every partition on disk ${m.disk}, every system and every file on it, is deleted, and GlassineOS gets the whole disk. The next screens list everything that is lost, and you confirm by typing <strong>erase</strong>.</p>
        <div class="ins-buttons"><a class="il-btn" id="make-room-erase" href=${link({ 'erase-disk': 'erase' })}>Erase the whole disk</a></div>
      </div>` : null}
    </div>
  </section>`;
}

// Recognised, with a plan that is refused as the machine is: the core's reasons, each with its
// way out (spec 001 FR-016b: Secure Boot on; a disk too small, with the ways to make room).
function Refused({ s }) {
  const r = s.report;
  const room = !!(s.plan && s.plan.make_room);
  return html`<section class="ins-stack">
    <${Admonition} kind="warning" seal="G" label="Can’t be installed as it is" title=${room ? 'What has to change' : 'What has to change first'} id="check-refused">
      <ul class="ins-stack">${r.reasons.map((x) => html`<li>${cap(x)}.</li>`)}</ul>
    </${Admonition}>
    <${MakeRoom} s=${s} />
    ${(r.notes || []).length ? html`<${Admonition} label="Good to know" id="check-notes">${r.notes.map((x) => html`<p>${x}</p>`)}</${Admonition}>` : null}
  </section>`;
}

// Recognised only once it is reached in another mode (or its state only there).
function OtherMode({ s }) {
  const rec = s.report.recognition, d = s.candidate, T = d ? d.texts : null;
  return html`<section class="ins-stack">
    <h2 class="ins-h2">What the installer needs</h2>
    <ul class="ins-caps">${rec.needs_modes.map((mo) => html`<${CapRow} mark="wait" name=${MODE[(d && (d.modes.find((m) => m.id === mo) || {}).kind) || mo] || mo}>
      <span class="ins-small">${T && T.modes[mo] ? T.modes[mo] : html`<${Owed}>How to reach it: the description has no text for it</${Owed}>`}</span></${CapRow}>`)}</ul>
    <details class="il-details"><summary>Why</summary><ul class="ins-stack ins-small">${s.report.reasons.map((x) => html`<li>${x}</li>`)}</ul></details>
  </section>`;
}

export function Check({ s }) {
  const r = s.report, got = useDevice(s);
  if (!r) return html`<${Page} s=${s} step="check" eyebrow="Check" title="No machine yet"><p><a class="il-link" href=${s.link('start')}>Start again</a></p></${Page}>`;
  const rec = r.recognition, pc = s.m.kind === 'pc';
  const variant = r.supported ? 'supported' : rec.result === 'none' || rec.result === 'conflict' ? 'not'
    : rec.result === 'match' && r.plan ? 'refused' : 'mode';
  const name = s.m.name;
  const title = {
    supported: pc ? 'This PC can run GlassineOS' : `This is ${s.m.the}`,
    not: rec.result === 'conflict' ? 'This device doesn’t match its description' : 'GlassineOS doesn’t support this device yet',
    mode: rec.result === 'match' ? `The installer can’t tell what is on ${s.m.the} yet` : `${cap(s.m.the)} has to be restarted to be recognised`,
    refused: `GlassineOS can’t go on ${s.m.the} as it is`,
  }[variant];
  const lead = {
    supported: 'GlassineOS supports it. Here is what it is now, and what an installation would keep, back up, replace and create.',
    not: rec.result === 'conflict' ? `Some of what it reports matches ${name ? 'the ' + name : 'a description'}, some doesn’t. The installer goes by the hardware and treats it as unsupported. Nothing was changed.` : 'The check is done and nothing was changed. Here is what the installer found, and what is missing.',
    mode: `It answered in a mode where the installer can’t see everything it needs. ${rec.needs_modes.length ? 'Restart it into the mode below and check again.' : ''} Nothing was changed.`,
    refused: s.plan && s.plan.make_room ? 'The installer recognises it, but the disk has no room for GlassineOS yet. You choose below how it gets the room. Nothing was changed.' : 'The installer recognises it, but the installation is refused until what is below changes. Nothing was changed.',
  }[variant];
  const unchanged = pc ? 'the PC starts as before.' : 'the device starts its system as before.';
  const facts = factRows(s), tech = techRows(s);
  // The live device's session, still open after the check: Restart it comes first, and the way
  // out says what happens without it.
  const dev = got && got.machine === s.machine ? got : null, open = isOpen(dev);
  const out = variant === 'supported' ? 'Stop here: a dry run ends with this report. Nothing was changed; ' + (open ? 'restart it, and ' + unchanged : unchanged)
    : `${open ? 'Restart it, then close' : 'Close'} the installer${pc ? '' : ' and unplug ' + s.m.the}. Nothing was changed.`;
  const buttons = variant === 'supported'
    ? [{ label: 'Make the plan', href: s.link('plan'), primary: true, id: 'plan' }, { label: 'Save this report', onClick: () => saveJson('glassine-check-report.json', r) }, { label: 'Stop here', href: s.link('start'), push: true }]
    : variant === 'mode' ? [{ label: 'Reach it again', href: s.link('reach'), primary: !open, id: 'reach-again' }, { label: 'Stop here', href: s.link('start'), push: true, id: 'stop' }]
    : variant === 'refused' ? [{ label: 'See the plan', href: s.link('plan'), id: 'plan' }, { label: 'Save this report', onClick: () => saveJson('glassine-check-report.json', r) }, { label: 'Stop here', href: s.link('start'), primary: !open, push: true, id: 'stop' }]
    : [{ label: 'Close the installer', href: s.link('start'), primary: !open, id: 'stop' }];
  return html`<${Page} s=${s} step="check" eyebrow=${variant === 'supported' ? 'Check · done, nothing was changed' : 'Check · nothing was changed'} title=${title} lead=${lead}>
    <section class="ins-stack">
      <h2 class="ins-h2">What it is</h2>
      <${Table} rows=${facts} />
      ${tech.length ? html`<details class="il-details"><summary>Technical details</summary><${Table} mono rows=${tech} /></details>` : null}
    </section>
    ${variant === 'supported' ? html`<${Supported} s=${s} />` : variant === 'not' ? html`<${NotSupported} s=${s} />` : variant === 'refused' ? html`<${Refused} s=${s} />` : html`<${OtherMode} s=${s} />`}
    <${DeviceCard} s=${s} dev=${dev} />
    <${Actions}
      next=${variant === 'supported' ? 'The plan: every step in order, with what you can choose. Still nothing is written.' : variant === 'mode' ? 'Restart it as above, then reach it again.' : variant === 'refused' ? (s.plan && s.plan.make_room ? 'Choose how to make room: the plan then shows what is replaced or erased. Still nothing is written.' : 'Change what is above, then run the check again.') : 'Nothing more to do here.'}
      out=${open ? html`${out} <span id="left-in-usb-mode">${LEFT_IN_USB_MODE}</span>` : out}
      buttons=${open ? [restartButton(s, dev, variant !== 'supported'), ...buttons] : buttons} />
  </${Page}>`;
}

export { list };
