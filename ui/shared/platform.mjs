// Which desktop the page runs on, and the words that differ between them: key names and the
// places the system keeps things. The strings in the UI are written for the Mac; `keys` turns
// the ones we wrote into what other keyboards have printed on them. Never pass user content
// through it: a snippet that says ⌘C means ⌘C.

/** @returns {'macos' | 'windows' | 'linux'} */
export function detectOs(nav = globalThis.navigator, doc = globalThis.document) {
  if (!doc) return 'macos'; // tests outside a page read the Mac strings
  const name = `${nav?.userAgentData?.platform ?? ''} ${nav?.platform ?? ''}`;
  if (/win/i.test(name)) return 'windows';
  if (/linux|bsd|x11/i.test(name)) return 'linux';
  return 'macos';
}

export const OS = detectOs();

const MODIFIERS = { '⌃': 'Ctrl', '⌘': 'Ctrl', '⌥': 'Alt', '⇧': 'Shift' };
const KEYS = { '⌫': 'Backspace', '⌦': 'Delete', '↩': 'Enter', '↵': 'Enter', '⇥': 'Tab' };
const CHORD = /([⌃⌥⇧⌘]*)([⌫⌦↩↵⇥]|(?<=[⌃⌥⇧⌘])[A-Z0-9])?/g;

/** One of our own strings with its Mac key symbols spelled out for this system. */
export function keys(text, os = OS) {
  if (os === 'macos') return text;
  return text.replace(CHORD, (all, mods, key) => {
    if (!all) return all;
    const names = [...new Set([...mods].map((m) => MODIFIERS[m]))];
    if (key) names.push(KEYS[key] ?? key);
    return names.join('+');
  });
}

/** Apply `keys` to the static markup of a page: text and tooltips under `root`. */
export function localizeMarkup(root = document.body, os = OS) {
  if (os === 'macos') return;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) walker.currentNode.data = keys(walker.currentNode.data, os);
  for (const node of root.querySelectorAll('[title]')) node.title = keys(node.title, os);
}

const WORDS = {
  macos: { system: 'macOS', computer: 'Mac', tray: 'menu bar' },
  windows: { system: 'Windows', computer: 'PC', tray: 'system tray' },
  linux: { system: 'your desktop', computer: 'computer', tray: 'system tray' },
};

/** What this system calls itself, the machine, and the place our icon lives. */
export function words(os = OS) {
  return WORDS[os] ?? WORDS.macos;
}
