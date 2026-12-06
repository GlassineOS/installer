// SPDX-License-Identifier: GPL-2.0-or-later
// The channel to the installer program, for the screens shown in the installer's window
// (specs/006-installer-window, channel version 1). The window gives the page one message
// handler, `glassine`, whose messages are answered with a record: the page never reads a disk
// or the firmware itself, the installer program (`glassine-install`, run by the session's
// helper) does, and the window passes the requests on.
//
//   hello                  -> { channel: 1, release: { name, manifest }, settings: { language, keyboard },
//                               developer, previous: null | { state, record, folder } }
//   facts                  -> { facts }          this PC as `glassine-install inspect --pc --json` reads it
//   install-start { answers, plan, confirmation }
//                          -> { ok: true } | { ok: false, why }   the confirmed plan runs
//   install-state { since } -> { events, next, record, ended, running, folder }
//   install-stop           -> { ok }             after the next step that is safe to stop after
//   install-resume         -> { ok, why? }       carry on from the record
//   restart | poweroff     -> { ok }
//
// `previous.state`: running (an installation of this session is writing), unfinished (a record
// that didn't end: carry on), complete.

export const CHANNEL = 1;

const handler = () => (typeof globalThis !== 'undefined' && globalThis.webkit && globalThis.webkit.messageHandlers && globalThis.webkit.messageHandlers.glassine) || null;

// Whether this page is shown by the installer's window.
export const available = () => !!handler();

export async function ask(verb, args = {}) {
  const h = handler();
  if (!h) throw Object.assign(new Error('The installer’s window isn’t there: this page can’t read this PC.'), { kind: 'no-channel' });
  const r = await h.postMessage({ verb, ...args });
  if (r && r.error) throw Object.assign(new Error(r.message || String(r.error)), { kind: r.error });
  return r;
}
