// The browser side of capture.js: one tab, its page helper, and its pixels.

const api = globalThis.browser ?? globalThis.chrome;
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

/** Chrome allows two captures a second; spacing them avoids most refusals. */
const SPACING = api.runtime.getBrowserInfo ? 0 : 510;
let lastShot = 0;

async function inTab(tabId, func, args = []) {
  const [result] = await api.scripting.executeScript({ target: { tabId }, func, args });
  if (result?.error) throw new Error(String(result.error.message ?? result.error));
  return result?.result;
}

export function tabIo(tab, { emit, progress, stopped }) {
  return {
    emit,
    progress,
    stopped,
    wait,
    now: () => Date.now(),
    view: () => inTab(tab.id, () => ({ innerWidth, innerHeight })),
    painted: () => inTab(tab.id, () => new Promise((done) => {
      // Frames stop in a hidden page; never wait on one for good.
      const giveUp = setTimeout(() => done(true), 400);
      requestAnimationFrame(() => requestAnimationFrame(() => { clearTimeout(giveUp); done(true); }));
    })),
    async page(call, ...args) {
      if (call === 'prepare') {
        await api.scripting.executeScript({ target: { tabId: tab.id }, files: ['page-helper.js'] });
      }
      const state = await inTab(tab.id, (name, rest) => window.__glyphio?.[name](...rest), [call, args]);
      if (!state) throw new Error('The page went away while it was being captured.');
      return state;
    },
    async shoot() {
      await ensureShowing(tab);
      const blob = await shootVisible(tab.windowId);
      await ensureShowing(tab); // the picture is of whichever tab was in front
      const bitmap = await createImageBitmap(blob);
      return {
        width: bitmap.width,
        height: bitmap.height,
        close: () => bitmap.close(),
        async crop({ x, y, w, h }) {
          if (w === bitmap.width && h === bitmap.height) return blob; // the browser's own bytes
          const canvas = new OffscreenCanvas(w, h);
          canvas.getContext('2d').drawImage(bitmap, x, y, w, h, 0, 0, w, h);
          return canvas.convertToBlob({ type: 'image/png' });
        },
      };
    },
  };
}

async function ensureShowing(tab) {
  const now = await api.tabs.get(tab.id);
  if (!now.active || now.windowId !== tab.windowId) {
    throw new Error('You switched tabs, so the capture was stopped.');
  }
}

async function shootVisible(windowId) {
  for (let attempt = 0; ; attempt++) {
    const due = lastShot + SPACING - Date.now();
    if (due > 0) await wait(due);
    lastShot = Date.now();
    try {
      const url = await api.tabs.captureVisibleTab(windowId, { format: 'png' });
      return await (await fetch(url)).blob();
    } catch (e) {
      if (attempt >= 4 || !/MAX_CAPTURE_VISIBLE_TAB_CALLS_PER_SECOND/.test(String(e))) throw e;
    }
  }
}

/** Ask for a rectangle on the page: `{x, y, w, h}` in CSS px, or null when cancelled. */
export function pickRegion(tabId) {
  return inTab(tabId, () => new Promise((resolve) => {
    document.getElementById('glyphio-snip')?.remove();
    const overlay = document.createElement('div');
    overlay.id = 'glyphio-snip';
    overlay.style.cssText = 'all:initial;position:fixed;inset:0;z-index:2147483647;cursor:crosshair';
    const root = overlay.attachShadow({ mode: 'closed' });
    const add = (style, text = '') => {
      const e = document.createElement('div');
      e.style.cssText = style;
      e.textContent = text;
      root.append(e);
      return e;
    };
    const tag = 'position:fixed;background:#14161a;border-radius:6px;padding:5px 10px;font:12px/1.4 system-ui,sans-serif;';
    const shade = add('position:fixed;inset:0;background:rgba(8,9,11,.28)');
    const box = add('position:fixed;display:none;box-sizing:border-box;border:1.5px solid #d9a54a;box-shadow:0 0 0 100vmax rgba(8,9,11,.35)');
    const hint = add(`${tag}color:#ecedef;left:50%;top:18px;transform:translateX(-50%)`,
      'Drag over the part of the page you want. Esc cancels.');
    const size = add(`${tag}color:#d9a54a;display:none`);

    let from = null;
    const rectTo = (e) => ({
      x: Math.min(from.x, e.clientX),
      y: Math.min(from.y, e.clientY),
      w: Math.abs(e.clientX - from.x),
      h: Math.abs(e.clientY - from.y),
    });
    const finish = (rect) => {
      removeEventListener('keydown', onKey, true);
      document.removeEventListener('visibilitychange', onHide);
      overlay.remove();
      // Two frames, so the overlay is off the screen before the picture is taken.
      requestAnimationFrame(() => requestAnimationFrame(() => resolve(rect)));
      setTimeout(() => resolve(rect), 400); // a hidden page draws no frames
    };
    const onKey = (e) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopImmediatePropagation();
      finish(null);
    };
    const onHide = () => { if (document.visibilityState === 'hidden') finish(null); };
    overlay.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      overlay.setPointerCapture(e.pointerId);
      from = { x: e.clientX, y: e.clientY };
      hint.style.display = 'none';
    });
    overlay.addEventListener('pointermove', (e) => {
      if (!from) return;
      const r = rectTo(e);
      shade.style.display = 'none';
      Object.assign(box.style, { display: 'block', left: `${r.x}px`, top: `${r.y}px`, width: `${r.w}px`, height: `${r.h}px` });
      size.textContent = `${Math.round(r.w)} × ${Math.round(r.h)}`;
      Object.assign(size.style, { display: 'block', left: `${r.x}px`, top: `${r.y > 34 ? r.y - 32 : r.y + r.h + 6}px` });
    });
    overlay.addEventListener('pointerup', (e) => {
      if (!from) return;
      const r = rectTo(e);
      finish(r.w >= 4 && r.h >= 4 ? r : null);
    });
    overlay.addEventListener('contextmenu', (e) => { e.preventDefault(); finish(null); });
    addEventListener('keydown', onKey, true);
    document.addEventListener('visibilitychange', onHide);
    document.documentElement.append(overlay);
  }));
}
