import { captureFull, captureSnip, captureVisible } from './capture.js';
import { pickRegion, tabIo } from './browser-io.js';
import { AppLink, toBase64 } from './app-link.js';

const api = globalThis.browser ?? globalThis.chrome;
const link = new AppLink();
const EVERYWHERE = { origins: ['<all_urls>'] };
/** What the app calls each kind of capture. */
const MODES = { snip: 'snip', visible: 'pageOnly', full: 'scrollingPage' };

let busy = false;
let stopId = null;
/** The last capture taken without the app, for result.html to collect. */
let kept = null;

async function activeTab() {
  const [tab] = await api.tabs.query({ active: true, lastFocusedWindow: true });
  if (!tab) throw new Error('There is no tab to capture.');
  return tab;
}

/**
 * The app asked about the window in front. When that is one extensions are kept out of (a private
 * window), the browser would offer another window's tab instead: refuse, never guess. The moment
 * of grace is for Glyphio's own search window giving the focus back.
 */
async function browserInFront() {
  for (let i = 0; ; i++) {
    const w = await api.windows.getLastFocused();
    if (w.focused && w.type === 'normal') return;
    if (i >= 8) throw new Error('The window in front is not one this extension can see.');
    await new Promise((r) => setTimeout(r, 100));
  }
}

/** Take one capture and deliver it. `asked` is the app's id when the app requested it. */
async function run(mode, { silent = null, asked = null, tab = null } = {}) {
  if (busy) throw new Error('A capture is already running.');
  busy = true;
  stopId = null;
  const id = asked ?? crypto.randomUUID();
  let begun = false;
  badge('…');
  try {
    if (asked) await browserInFront();
    tab ??= await activeTab();
    if (mode === 'window') {
      await link.connect({ start: true });
      const done = link.answer(id);
      link.send({ type: 'window', id, silent });
      await done;
      return;
    }
    const rect = mode === 'snip' ? await pickRegion(tab.id) : null;
    if (mode === 'snip' && !rect) return;

    let app = null;
    try {
      app = await link.connect({ start: !asked });
    } catch (e) {
      if (asked) throw e;
      console.info('Glyphio app not available:', e.message);
    }
    const parts = [];
    let done = null;
    const io = tabIo(tab, {
      stopped: () => stopId === id,
      progress: (fraction) => {
        badge(`${Math.round(fraction * 100)}%`);
        if (app) link.send({ type: 'progress', id, fraction });
      },
      emit: async (blob, size) => {
        const png = await toBase64(blob);
        if (!app) {
          parts.push({ png, ...size });
          return;
        }
        if (!begun) {
          begun = true;
          done = link.answer(id);
          link.send({ type: 'begin', id, mode: MODES[mode], silent, title: tab.title ?? '', url: tab.url ?? '' });
        }
        link.send({ type: 'part', id, png });
      },
    });
    let result;
    if (mode === 'snip') result = await captureSnip(io, rect);
    else if (mode === 'full') result = await captureFull(io, { maxHeight: app?.maxHeight });
    else result = await captureVisible(io);

    if (app) {
      link.send({ type: 'end', id, scale: result.scale, reason: result.reason ?? 'end' });
      await done;
    } else {
      kept = { parts, title: tab.title ?? 'page' };
      await api.tabs.create({ url: api.runtime.getURL('result.html'), index: tab.index + 1 });
    }
  } catch (e) {
    if (link.connected && (begun || asked)) link.send({ type: 'cancel', id, message: friendly(e) });
    throw e;
  } finally {
    busy = false;
    badge('');
  }
}

/** Browsers refuse some pages (their own settings, the extension store) in their own words. */
function friendly(e) {
  const text = String(e?.message ?? e);
  return /cannot access|cannot be scripted|missing \S+ permission|must request permission|gallery|restricted/i.test(text)
    ? 'The browser does not let extensions capture this page. Use Glyphio’s Browser Page shortcut instead.'
    : text;
}

function badge(text) {
  api.action.setBadgeBackgroundColor({ color: '#d9a54a' });
  api.action.setBadgeText({ text });
}

async function attempt(mode, options) {
  try {
    await run(mode, options);
    await api.storage.local.remove('problem');
  } catch (e) {
    console.warn('capture failed:', e);
    // The popup has closed by now: mark the icon, and say why when it is next opened.
    await api.storage.local.set({ problem: friendly(e) });
    badge('!');
  }
}

/** Stay connected so the app's own shortcuts can use this extension, if that was allowed. */
let lastTry = 0;
async function stayConnected() {
  if (link.connected || Date.now() - lastTry < 30_000) return;
  lastTry = Date.now();
  if (!(await api.permissions.contains(EVERYWHERE))) return;
  try {
    await link.connect();
  } catch (e) {
    console.info('Glyphio app not available:', e.message);
  }
}

link.onRequest = ({ id, mode }) => {
  // When `run` got as far as the page it has told the app already; saying so twice is harmless.
  run(mode, { asked: id }).catch((e) => {
    if (link.connected) link.send({ type: 'cancel', id, message: friendly(e) });
  });
};
link.onStop = ({ id }) => { stopId = id; };

api.commands.onCommand.addListener((mode, tab) => { attempt(mode, { tab: tab ?? null }); });
api.permissions.onAdded.addListener(stayConnected);
api.runtime.onStartup.addListener(stayConnected);
api.runtime.onInstalled.addListener(stayConnected);
// The browser may have put this page to sleep, which closes the connection.
api.tabs.onActivated.addListener(stayConnected);

api.runtime.onMessage.addListener((message, sender, reply) => {
  if (sender.id !== api.runtime.id) return false;
  if (message.type === 'capture') {
    attempt(message.mode, { silent: message.silent });
    reply({});
  } else if (message.type === 'status') {
    if (!busy) badge('');
    link.connect().then(
      (app) => reply({ app: true, version: app.version }),
      (e) => reply({ app: false, absent: Boolean(e.absent) }),
    );
    return true; // the reply comes later
  } else if (message.type === 'result') {
    reply(kept);
  }
  return false;
});
