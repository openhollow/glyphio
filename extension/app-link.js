// The connection to the Glyphio app: native messaging to the app's own executable, which passes
// the messages to the running app (and starts it if it isn't). No network port is involved, and
// the browser lets only this extension use it.

const api = globalThis.browser ?? globalThis.chrome;
const APP = 'io.glyphio.app';
/** The app may have to be started first. */
const READY_WAIT = 15000;

export class AppLink {
  #port = null;
  #ready = null;
  #waiting = new Map();
  /** Called with `{id, mode}` when the app asks for a capture, and `{id}` to finish it early. */
  onRequest = () => {};
  onStop = () => {};

  /**
   * Connect if needed. Resolves with the app's greeting, or rejects saying why not. An app that
   * isn't running is started only when `start` says so: someone who quit it meant to.
   */
  async connect({ start = false } = {}) {
    try {
      return await this.#open(start);
    } catch (e) {
      if (!start || !e.absent) throw e;
      return this.#open(true); // an earlier, idle attempt had not asked for a start
    }
  }

  #open(start) {
    this.#ready ??= new Promise((resolve, reject) => {
      const port = api.runtime.connectNative(APP);
      this.#port = port;
      const gone = (why, absent = false) => {
        clearTimeout(timer);
        const error = Object.assign(new Error(why), { absent });
        reject(error);
        if (this.#port !== port) return;
        this.#port = null;
        this.#ready = null;
        for (const w of this.#waiting.values()) w.reject(error);
        this.#waiting.clear();
      };
      const timer = setTimeout(() => {
        gone('Glyphio did not answer.');
        port.disconnect();
      }, READY_WAIT);
      port.onMessage.addListener((m) => {
        if (m.type === 'ready') {
          clearTimeout(timer);
          resolve(m);
        } else if (m.type === 'absent') gone('Glyphio isn’t running.', true);
        else if (m.type === 'request') this.onRequest(m);
        else if (m.type === 'stop') this.onStop(m);
        else if (m.type === 'done' || m.type === 'error') {
          const w = this.#waiting.get(m.id);
          this.#waiting.delete(m.id);
          if (m.type === 'done') w?.resolve(m);
          else w?.reject(new Error(m.message));
        }
      });
      port.onDisconnect.addListener((p) => {
        gone(p?.error?.message ?? api.runtime.lastError?.message ?? 'Glyphio closed the connection.');
      });
      port.postMessage({ type: 'hello', version: api.runtime.getManifest().version, start });
    });
    return this.#ready;
  }

  get connected() {
    return this.#port !== null;
  }

  send(message) {
    if (!this.#port) throw new Error('Glyphio closed the connection.');
    this.#port.postMessage(message);
  }

  /** The app's answer to the capture `id`. */
  answer(id) {
    const p = new Promise((resolve, reject) => this.#waiting.set(id, { resolve, reject }));
    p.catch(() => {}); // it may fail before anyone is waiting
    return p;
  }
}

export async function toBase64(blob) {
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let text = '';
  for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(text);
}
