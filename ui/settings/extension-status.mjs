// The one line Settings shows about the browser extension.

const list = new Intl.ListFormat('en', { type: 'conjunction' });

/** `status` is the `extension_status` command's answer: `{ browsers: [{name, connected}], live }`. */
export function extensionSummary({ browsers, live }) {
  if (!browsers.length) return 'No supported browser was found on this computer.';
  const names = (connected) => browsers.filter((b) => b.connected === connected).map((b) => b.name);
  const [on, off] = [names(true), names(false)];
  if (!on.length) return `Not connected. Found ${list.format(off)}.`;
  const running = live ? 'The extension is running.' : 'The extension is not running in a browser yet.';
  return `Connected: ${list.format(on)}. ${running}${off.length ? ` Not connected: ${list.format(off)}.` : ''}`;
}
