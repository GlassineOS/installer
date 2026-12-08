// SPDX-License-Identifier: GPL-2.0-or-later
// Confirm: the whole plan once more, one confirmation (spec 001 FR-006): a tick for files that
// are erased, a replaced system confirmed by typing its name, and where the backup goes.
// state: noroom (the place chosen for the backup has no room; there is no record of it yet).
// When the backup needs a file only the person can supply (spec 004), it shows the file picked
// on Supply; without one that may be sent (known, or not known and its warning confirmed),
// nothing can be confirmed.
// The place is the plan's backup-to choice: changing it asks for the plan of that input.

import { useState } from 'preact/hooks';
import { html, Admonition, Actions, Page, Steps } from '../lib/parts.js';
import { cap, list } from '../lib/words.js';
import { stepViews, erase, fate, keptSystems, goneSystems, backupView, targetOptions, suppliedState } from '../lib/model.js';
import { EraseNote, EraseDisk } from './check.js';
import { NoRecord } from './plan.js';

const confirmWord = (g) => (g.kind === 'stock' ? g.label : g.display);

export function Confirm({ s, state }) {
  const p = s.plan;
  const [ack, setAck] = useState(false);
  const [typed, setTyped] = useState('');
  const [relErr, setRelErr] = useState(null);
  const [startErr, setStartErr] = useState(null);
  if (!p) {
    return html`<${Page} s=${s} step="confirm" eyebrow="Confirm" title="Confirm the plan"><${NoRecord} s=${s} what="these choices" />
      <${Actions} next="Nothing, until there is a plan." out="Stop here. Nothing was changed." buttons=${[{ label: 'Back to the plan', href: s.link('plan') }]} /></${Page}>`;
  }
  const e = erase(s), gone = goneSystems(p), kept = keptSystems(p);
  const needAck = !!e && !e.withSystem && !p.erase;
  // Erasing the whole disk is confirmed by typing a word of its own.
  const word = p.erase ? 'erase' : gone.length ? confirmWord(gone[0]) : null;
  const typedOk = !word || typed.trim().toLowerCase() === word.toLowerCase();
  const noRoom = state === 'noroom';
  const ready = p.status === 'ready';
  const { need, got, byDevice, ok: fileOk } = suppliedState(s);
  // Live: the release to install, picked here; its manifest is part of the plan (002 FR-019a).
  const rel = s.liveDevice && s.release ? s.release(s.machine) : null;
  const relOk = !s.liveDevice || !!rel;
  const chooseRelease = () => { setRelErr(null); s.chooseRelease(s.machine).then((r) => { if (r) s.withInput({ ...s.input, release: r.tag }); }, setRelErr); };
  const ok = ready && (!needAck || ack) && typedOk && !noRoom && fileOk && relOk;
  const pc = s.m.kind === 'pc';
  const b = backupView(s);
  const place = (v) => s.withInput({ ...s.input, choices: { ...s.input.choices, 'backup-to': v } });
  const next = !ready ? 'Nothing: this plan can’t be carried out as it is. Go back to the plan.'
    : !fileOk ? `Nothing, until the file the backup needs is chosen and checked. Go back to it.`
    : needAck && !ack ? 'Tick the box under “Erases your files” to install.'
    : !typedOk ? `Type the name of the system that is replaced to install.`
    : noRoom ? 'Nothing, until there is a place with room for the backup.'
    : !relOk ? 'Nothing, until the release to install is chosen.'
    : b.on ? `The backup starts. It is checked by reading it back before anything on ${s.m.the} is written.`
    : `The installation starts, without a backup: first the values unique to ${s.m.the} are read.`;
  return html`<${Page} s=${s} step="confirm" eyebrow="Confirm · one confirmation for the whole plan" title="Confirm the plan"
      lead=${`This is everything the installer will do on ${s.m.the}. When you confirm, it starts: ${b.on ? 'first the backup, then ' : ''}the steps below, and nothing else.`}>
    ${!ready ? html`<${Admonition} kind="warning" seal="G" label="Can’t be confirmed" title="This plan isn’t ready"><p>The plan says: ${p.status.replace(/-/g, ' ')}. <a class="il-link" href=${s.link('plan')}>Back to the plan</a>.</p></${Admonition}>` : null}
    <section class="ins-stack">
      <h2 class="ins-h2">What happens, in order</h2>
      <${Steps} views=${stepViews(s)} mode="summary" />
    </section>
    <div class="ins-grid">
      <section class="ins-card"><span class="il-label">Kept</span><ul class="ins-stack ins-small">${fate(s).keep.map((k) => html`<li>${k}</li>`)}</ul></section>
      <section class="ins-card"><span class="il-label">Systems replaced</span><p class="ins-small">${gone.length ? gone.map((g) => `${g.display}: ${g.outcome}.`).join(' ') : `None. ${list(kept.map((k) => k.display)) || 'Nothing'} ${kept.length > 1 ? 'are kept and still start' : 'is kept and still starts'}.`}</p></section>
    </div>
    ${p.erase ? html`<${EraseDisk} s=${s} x=${p.erase} />` : null}
    ${needAck && !p.erase ? html`<${EraseNote} s=${s} e=${e}>
      <label class="ins-check"><input type="checkbox" id="erase-ack" checked=${ack} onChange=${(ev) => setAck(ev.target.checked)} /><span>I know that the files on ${s.m.the} that this plan erases will be gone${e.inBackup ? ', apart from the backup' : ''}.</span></label>
      <p><strong>Way out:</strong> go back to the plan or stop here. Nothing has changed yet.</p>
    </${EraseNote}>` : null}
    <section class="ins-stack" id="backup-place">
      <h2 class="ins-h2">Where the backup goes</h2>
      ${b.on ? html`<fieldset class="ins-stack" style="border:0;margin:0;padding:0" data-choice="backup-to">
        <legend class="il-label" style="margin-bottom:8px">${b.total} · read back before the first write</legend>
        ${targetOptions(s).map((t) => html`<label class=${'ins-choice' + (noRoom && t.value === b.target.value ? ' ins-card--warn' : '')}><input type="radio" name="backup-to" value=${t.value} checked=${t.value === b.target.value} onChange=${() => place(t.value)} />
          <span class="ins-choice__body"><span class="ins-choice__title">${t.title}</span><span class="ins-small">${t.body}</span></span></label>`)}
        <p class="ins-small ins-soft">${pc ? 'Disks GlassineOS goes on aren’t offered: a backup never goes to a disk it is a copy of.' : 'Your browser asks to let the installer save there.'} If the place is too small, the installer says so and you choose another.</p>
        ${noRoom ? html`<p class="ins-small"><strong>The backup doesn’t fit there.</strong> Choose a place with room for it, or go back to the plan.</p>` : null}
      </fieldset>` : html`<div class="ins-card ins-card--warn" id="backup-off"><span class="il-label">Your choice</span><span class="ins-card__title">No backup</span>
        <p class="ins-small">${b.consequence}</p>
        <p class="ins-small ins-soft">To back up after all, go back to the plan.</p></div>`}
    </section>
    ${need ? html`<section class="ins-stack" id="supplied">
      <h2 class="ins-h2">The file for the backup</h2>
      <div class=${fileOk ? 'ins-card' : 'ins-card ins-card--warn'}>
        <span class="il-label">${need.title}</span>
        ${got ? html`<span class="ins-card__title" style="overflow-wrap: anywhere">${got.name}</span>` : html`<span class="ins-card__title">Not chosen yet</span>`}
        <p class="ins-small">${!got ? 'The backup reads the device through it. Choose it first: the installer checks it before it sends anything.'
          : byDevice ? `${cap(s.m.the)} didn’t accept it, or it didn’t answer, when the backup started: it isn’t sent again. Choose another file.`
          : got.check.verdict === 'known' ? `A known file: it has worked on ${s.m.the} before. It is sent when the backup starts.`
          : fileOk ? 'Not a known file: you confirmed its warning. It is sent when the backup starts.'
          : got.check.verdict === 'fits-unknown' ? 'Not a known file, and its warning isn’t confirmed: it isn’t sent.'
          : 'It doesn’t fit: it is never sent. Choose another file.'}</p>
        ${fileOk ? null : html`<p class="ins-small"><a class="il-link" href=${s.link('supply')} id="to-supply">${got ? 'Back to the file' : 'Choose the file'}</a></p>`}
      </div>
    </section>` : null}
    ${s.bridge ? html`<section class="ins-stack" id="release">
      <h2 class="ins-h2">The release to install</h2>
      <div class=${rel ? 'ins-card' : 'ins-card ins-card--warn'}>
        <span class="il-label">On the installer’s USB stick</span>
        <span class="ins-card__title" style="overflow-wrap: anywhere" id="release-name">${rel ? rel.name : 'The stick carries no release'}</span>
        <p class="ins-small">${rel ? `Its manifest names ${Object.keys(rel.artifacts).length} files; the plan above is the plan for them. Each file is checked against the manifest before it is written. Nothing is downloaded.` : 'Without a release there is nothing to install.'}</p>
      </div>
    </section>` : s.liveDevice ? html`<section class="ins-stack" id="release">
      <h2 class="ins-h2">The release to install</h2>
      <div class=${rel ? 'ins-card' : 'ins-card ins-card--warn'}>
        <span class="il-label">A folder on this computer</span>
        <span class="ins-card__title" style="overflow-wrap: anywhere" id="release-name">${rel ? rel.name : 'Not chosen yet'}</span>
        <p class="ins-small">${rel ? `Its manifest names ${Object.keys(rel.artifacts).length} files; the plan above is the plan for them. Each file is checked against the manifest before it is written.` : 'The folder of the GlassineOS release, with its release.json. Its files are read from there while the installation runs; nothing is downloaded.'}</p>
        ${relErr ? html`<p class="ins-small"><strong>Not taken:</strong> ${String(relErr.message || relErr)}</p>` : null}
        <div class="ins-buttons"><button type="button" class="il-btn" id="choose-release" onClick=${chooseRelease}>${rel ? 'Choose another' : 'Choose the release folder'}</button></div>
      </div>
    </section>` : null}
    ${word ? html`<section class="ins-stack">
      <h2 class="ins-h2">Confirm what is erased</h2>
      <label class="ins-field" for="osname">
        <span>${p.erase ? `The whole of disk ${p.erase.disk} and everything on it will be erased. To confirm, type: ` : `${gone[0].display} ${e && e.withSystem ? 'and every file in it will be erased' : 'won’t start any more'}. To confirm, type its name: `}<strong>${word}</strong></span>
        <input id="osname" type="text" value=${typed} onInput=${(ev) => setTyped(ev.target.value)} autocomplete="off" aria-describedby="osname-state" />
        <span id="osname-state" class="ins-small ins-soft">${typed === '' ? 'Not typed yet.' : typedOk ? 'Matches.' : 'Doesn’t match yet.'}</span>
      </label>
    </section>` : null}
    ${startErr ? html`<${Admonition} kind="warning" seal="G" label="Not started" title="The installer didn’t start the installation" id="start-error"><p>${String(startErr.message || startErr)}</p><p><strong>Way out:</strong> nothing was written. Go back to the plan, or stop here.</p></${Admonition}>` : null}
    <p class="ins-small ins-soft">You can stop at any time: the installer stops at the next safe point and offers to resume or undo.</p>
    <${Actions} next=${next} out="Go back to the plan, or stop here. Nothing has changed."
      buttons=${[
        // Live, the confirmation is what lets the installation start (records/index.js confirmPlan).
        s.bridge && s.confirmPlan
          ? { label: 'Install as planned', onClick: () => {
            setStartErr(null);
            s.confirmPlan(s.machine, s.input, 'Install as planned');
            s.startInstall(s.machine, s.input).then(() => { location.hash = s.link('install'); }, setStartErr);
          }, primary: true, disabled: !ok, id: 'install' }
          : s.liveDevice && s.confirmPlan
          ? { label: 'Install as planned', onClick: () => { s.confirmPlan(s.machine, s.input, 'Install as planned'); location.hash = s.link('backup'); }, primary: true, disabled: !ok, id: 'install' }
          : { label: 'Install as planned', href: s.link('backup'), primary: true, disabled: !ok, id: 'install' },
        need ? { label: 'Back to the file', href: s.link('supply') } : { label: 'Back to the plan', href: s.link('plan') },
        ...(need ? [{ label: 'Back to the plan', href: s.link('plan') }] : []),
        { label: 'Stop here', href: s.link('start'), push: true }]} />
  </${Page}>`;
}
