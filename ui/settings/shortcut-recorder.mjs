/**
 * Pure shortcut recording and validation rules shared by the Settings UI and its tests.
 * Stored values deliberately remain Tauri accelerators; only their presentation follows the system.
 */

import { OS } from '../shared/platform.mjs';

export const CAPTURE_SHORTCUT_DEFAULTS = Object.freeze({
  shortcutCaptureFull: 'Alt+Shift+S',
  shortcutCaptureVisible: 'Alt+Shift+V',
  shortcutCaptureSnip: 'Alt+Shift+X',
  shortcutCaptureFrontWindow: 'Alt+Shift+W',
  shortcutCapturePage: 'Alt+Shift+B',
  shortcutCaptureScroll: 'Alt+Shift+L',
  shortcutCaptureScrollPage: 'Alt+Shift+P',
  shortcutCaptureFullSilent: '',
  shortcutCaptureVisibleSilent: '',
  shortcutCaptureSnipSilent: '',
  shortcutCaptureFrontWindowSilent: '',
  shortcutCapturePageSilent: '',
  shortcutCaptureScrollSilent: '',
  shortcutCaptureScrollPageSilent: '',
});

// The app-wide shortcuts that open a Glyphio window rather than take a capture. Same values
// as the Rust defaults in settings.rs.
export const APP_SHORTCUT_DEFAULTS = Object.freeze({
  shortcutOpenPalette: 'Control+Shift+Space',
  shortcutOpenClipboard: 'Alt+Shift+C',
  shortcutOpenHistory: 'Alt+Shift+H',
});

/** Every recordable shortcut's default, used by each recorder's Reset button. */
export const SHORTCUT_DEFAULTS = Object.freeze({ ...CAPTURE_SHORTCUT_DEFAULTS, ...APP_SHORTCUT_DEFAULTS });

const MODIFIER_ALIASES = new Map([
  ['alt', 'Alt'], ['option', 'Alt'],
  ['control', 'Control'], ['ctrl', 'Control'],
  ['shift', 'Shift'],
  ['command', 'Command'], ['cmd', 'Command'], ['super', 'Command'],
  ['commandorcontrol', 'Command'], ['commandorctrl', 'Command'],
  ['cmdorcontrol', 'Command'], ['cmdorctrl', 'Command'],
]);

const MODIFIER_CODES = new Set([
  'AltLeft', 'AltRight', 'ControlLeft', 'ControlRight', 'MetaLeft', 'MetaRight',
  'ShiftLeft', 'ShiftRight',
]);

const KEY_ALIASES = new Map([
  ['`', 'Backquote'], ['\\', 'Backslash'], ['[', 'BracketLeft'], [']', 'BracketRight'],
  [',', 'Comma'], ['=', 'Equal'], ['-', 'Minus'], ['.', 'Period'], ["'", 'Quote'],
  [';', 'Semicolon'], ['/', 'Slash'],
  ['esc', 'Escape'], ['escape', 'Escape'],
  ['down', 'ArrowDown'], ['arrowdown', 'ArrowDown'],
  ['left', 'ArrowLeft'], ['arrowleft', 'ArrowLeft'],
  ['right', 'ArrowRight'], ['arrowright', 'ArrowRight'],
  ['up', 'ArrowUp'], ['arrowup', 'ArrowUp'],
  ['pausebreak', 'Pause'], ['pause', 'Pause'],
  ['numadd', 'NumpadAdd'], ['numpadplus', 'NumpadAdd'], ['numplus', 'NumpadAdd'],
  ['numdecimal', 'NumpadDecimal'], ['numdivide', 'NumpadDivide'],
  ['numenter', 'NumpadEnter'], ['numequal', 'NumpadEqual'],
  ['nummultiply', 'NumpadMultiply'], ['numsubtract', 'NumpadSubtract'],
  ['volumedown', 'AudioVolumeDown'], ['audiovolumedown', 'AudioVolumeDown'],
  ['volumeup', 'AudioVolumeUp'], ['audiovolumeup', 'AudioVolumeUp'],
  ['volumemute', 'AudioVolumeMute'], ['audiovolumemute', 'AudioVolumeMute'],
  ['mediatrackprev', 'MediaTrackPrevious'],
]);

const NAMED_CODES = new Set([
  'Backquote', 'Backslash', 'BracketLeft', 'BracketRight', 'Pause', 'Comma', 'Equal',
  'Minus', 'Period', 'Quote', 'Semicolon', 'Slash', 'Backspace', 'CapsLock', 'Enter',
  'Space', 'Tab', 'Delete', 'End', 'Home', 'Insert', 'PageDown', 'PageUp',
  'PrintScreen', 'ScrollLock', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'ArrowUp',
  'NumLock', 'NumpadAdd', 'NumpadDecimal', 'NumpadDivide', 'NumpadEnter',
  'NumpadEqual', 'NumpadMultiply', 'NumpadSubtract', 'Escape', 'AudioVolumeDown',
  'AudioVolumeUp', 'AudioVolumeMute', 'MediaPlay', 'MediaPause', 'MediaPlayPause',
  'MediaStop', 'MediaTrackNext', 'MediaTrackPrevious',
]);

const DISPLAY_KEYS = new Map([
  ['ArrowDown', '↓'], ['ArrowLeft', '←'], ['ArrowRight', '→'], ['ArrowUp', '↑'],
  ['Backspace', '⌫'], ['Delete', '⌦'], ['Enter', '↩'], ['Escape', 'Esc'],
  ['Space', 'Space'], ['Tab', '⇥'], ['PageDown', 'PgDn'], ['PageUp', 'PgUp'],
  ['BracketLeft', '['], ['BracketRight', ']'], ['Backquote', '`'], ['Backslash', '\\'],
  ['Comma', ','], ['Equal', '='], ['Minus', '-'], ['Period', '.'], ['Quote', "'"],
  ['Semicolon', ';'], ['Slash', '/'],
]);

// These combinations belong to the operating system and cannot be dependable Glyphio bindings.
// Keep in step with `platform/reserved.rs`; a test asserts the two lists agree on what they hold.
const RESERVED = Object.freeze({
  macos: new Map([
    ['Command+Space', 'Command-Space is reserved for Spotlight.'],
    ['Command+Tab', 'Command-Tab is reserved for switching applications.'],
    ['Shift+Command+3', 'Command-Shift-3 is reserved for macOS screenshots.'],
    ['Shift+Command+4', 'Command-Shift-4 is reserved for macOS screenshots.'],
    ['Shift+Command+5', 'Command-Shift-5 is reserved for macOS screenshots and recording.'],
    ['Control+Command+Q', 'Control-Command-Q is reserved for locking your Mac.'],
    ['Alt+Command+Escape', 'Option-Command-Escape is reserved for Force Quit.'],
  ]),
  windows: new Map([
    ['Alt+Space', 'Alt+Space is reserved for the window menu.'],
    ['Alt+Tab', 'Alt+Tab is reserved for switching windows.'],
    ['Alt+F4', 'Alt+F4 is reserved for closing windows.'],
    ['Control+Alt+Delete', 'Ctrl+Alt+Delete is reserved for the security screen.'],
    ['Control+Shift+Escape', 'Ctrl+Shift+Esc is reserved for Task Manager.'],
    ['Command+L', 'Win+L is reserved for locking the PC.'],
    ['Command+D', 'Win+D is reserved for showing the desktop.'],
    ['Command+Space', 'Win+Space is reserved for switching input language.'],
  ]),
  linux: new Map([
    ['Alt+Tab', 'Alt+Tab is reserved for switching windows.'],
    ['Alt+F4', 'Alt+F4 is reserved for closing windows.'],
    ['Control+Alt+Delete', 'Ctrl+Alt+Delete is reserved for logging out.'],
    ['Command+L', 'Super+L is reserved for locking the screen.'],
    ['Command+D', 'Super+D is reserved for showing the desktop.'],
  ]),
});

/** The reason a chord is the system's on this platform, or null. */
export function reservedReason(accelerator, platform = 'macos') {
  const normalized = normalizeAccelerator(accelerator);
  return (RESERVED[platform] ?? RESERVED.macos).get(normalized) ?? null;
}

const MODIFIER_ORDER = ['Control', 'Alt', 'Shift', 'Command'];

/**
 * Own the one active shortcut-recording session at document scope.
 *
 * macOS WebKit does not reliably focus a button after a pointer click. Listening on the
 * document keeps physical keyboard input observable even when focus remains on the page.
 */
export function createShortcutCaptureController(eventTarget) {
  let activeSession = null;
  const onKeydown = (event) => {
    if (!activeSession) return;
    event.preventDefault();
    event.stopPropagation();
    activeSession.handleKeydown(event);
  };

  eventTarget.addEventListener('keydown', onKeydown, true);
  return {
    start(session) {
      if (activeSession === session) return;
      const previousSession = activeSession;
      activeSession = session;
      previousSession?.cancel?.();
    },
    stop(session) {
      if (activeSession === session) activeSession = null;
    },
    destroy() {
      activeSession?.cancel?.();
      activeSession = null;
      eventTarget.removeEventListener('keydown', onKeydown, true);
    },
  };
}

function canonicalKey(raw) {
  const token = raw.trim();
  const lower = token.toLowerCase();
  if (KEY_ALIASES.has(lower)) return KEY_ALIASES.get(lower);
  if (/^key[a-z]$/i.test(token)) return token.slice(-1).toUpperCase();
  if (/^[a-z]$/i.test(token)) return token.toUpperCase();
  if (/^digit[0-9]$/i.test(token)) return token.slice(-1);
  if (/^[0-9]$/.test(token)) return token;
  if (/^f(?:[1-9]|1[0-9]|2[0-4])$/i.test(token)) return token.toUpperCase();
  if (/^numpad[0-9]$/i.test(token)) return `Numpad${token.slice(-1)}`;
  if (/^num[0-9]$/i.test(token)) return `Numpad${token.slice(-1)}`;
  const named = [...NAMED_CODES].find((key) => key.toLowerCase() === lower);
  return named ?? null;
}

/** Parse every accelerator form accepted by the existing macOS settings. */
export function parseAccelerator(accelerator) {
  if (typeof accelerator !== 'string' || !accelerator.trim()) return null;
  const tokens = accelerator.split('+').map((part) => part.trim());
  if (tokens.some((token) => !token)) return null;
  const modifiers = new Set();
  let key = null;
  for (const token of tokens) {
    const modifier = MODIFIER_ALIASES.get(token.toLowerCase());
    if (modifier && key === null) {
      modifiers.add(modifier);
      continue;
    }
    if (key !== null) return null;
    key = canonicalKey(token);
    if (!key) return null;
  }
  if (!key) return null;
  return { modifiers: MODIFIER_ORDER.filter((modifier) => modifiers.has(modifier)), key };
}

/** A stable representation for equality checks across old accelerator aliases. */
export function normalizeAccelerator(accelerator) {
  const parsed = parseAccelerator(accelerator);
  return parsed ? [...parsed.modifiers, parsed.key].join('+') : null;
}

// What each physical key types on the user's keyboard layout, as `{ code: text }` from the
// `keyboard_layout` command. Shortcuts are stored and registered by physical key (the US name
// of the key in that position), so on AZERTY the stored `Q` is pressed with the key labelled A.
let activeLayout = null;

/** Use this layout table for every label from now on; `null` goes back to the US names. */
export function setKeyboardLayout(layout) {
  activeLayout = layout && typeof layout === 'object' ? layout : null;
}

/** The W3C `code` of a stored key name: `Q` → `KeyQ`, `1` → `Digit1`, `Comma` → `Comma`. */
export function keyCode(key) {
  if (/^[A-Z]$/.test(key)) return `Key${key}`;
  if (/^[0-9]$/.test(key)) return `Digit${key}`;
  return key;
}

/**
 * What the key is called on `layout`: the character it types there, upper-cased like a
 * keycap, or the US label when the layout says nothing about it.
 */
export function keyLabel(key, layout = activeLayout) {
  const typed = layout?.[keyCode(key)];
  if (typeof typed === 'string' && typed.trim() && [...typed].length === 1) {
    return typed.toLocaleUpperCase();
  }
  return DISPLAY_KEYS.get(key) ?? key.replace(/^Numpad/, 'Num ');
}

/**
 * Format an accelerator the way this system writes chords, without changing its persisted representation. The
 * key is named as the active keyboard layout names it (see `setKeyboardLayout`).
 */
export function formatAccelerator(accelerator, layout = activeLayout, os = OS) {
  const parsed = parseAccelerator(accelerator);
  if (!parsed) return accelerator || 'Not set';
  if (os !== 'macos') {
    const names = { Control: 'Ctrl', Alt: 'Alt', Shift: 'Shift', Command: os === 'windows' ? 'Win' : 'Super' };
    const words = { ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right', ArrowUp: 'Up' };
    const plain = words[parsed.key] ?? (parsed.key.length > 2 && /[⌫⌦↩⇥]/.test(keyLabel(parsed.key, null)) ? parsed.key : keyLabel(parsed.key, layout));
    return [...parsed.modifiers.map((modifier) => names[modifier]), plain].join('+');
  }
  const symbols = { Control: '⌃', Alt: '⌥', Shift: '⇧', Command: '⌘' };
  const key = keyLabel(parsed.key, layout);
  return `${parsed.modifiers.map((modifier) => symbols[modifier]).join('')}${key}`;
}

function eventKey(code) {
  if (/^Key[A-Z]$/.test(code)) return code.slice(-1);
  if (/^Digit[0-9]$/.test(code)) return code.slice(-1);
  if (/^F(?:[1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
  if (/^Numpad[0-9]$/.test(code)) return code;
  return NAMED_CODES.has(code) ? code : null;
}

/** Turn a real KeyboardEvent into a Tauri accelerator, never text typed into a field. */
export function acceleratorFromKeyboardEvent(event) {
  if (MODIFIER_CODES.has(event.code) || ['Alt', 'Control', 'Meta', 'Shift'].includes(event.key)) {
    return { error: 'Add a non-modifier key to finish the shortcut.' };
  }
  const key = eventKey(event.code);
  if (!key) return { error: 'That key cannot be used in a global shortcut.' };
  const modifiers = [];
  if (event.ctrlKey) modifiers.push('Control');
  if (event.altKey) modifiers.push('Alt');
  if (event.shiftKey) modifiers.push('Shift');
  if (event.metaKey) modifiers.push('Command');
  return { accelerator: [...modifiers, key].join('+') };
}

/**
 * Validate one recorded shortcut. `configured` contains all of Glyphio's other shortcuts,
 * including the unrelated text fields that this feature deliberately leaves unchanged.
 */
export function validateAccelerator(accelerator, configured = [], platform = 'macos') {
  if (!accelerator) return { ok: true };
  const normalized = normalizeAccelerator(accelerator);
  if (!normalized) return { ok: false, error: 'Glyphio does not recognise that shortcut.' };
  const reserved = reservedReason(accelerator, platform);
  if (reserved) return { ok: false, error: reserved };
  const collision = configured.find(({ value }) => value && normalizeAccelerator(value) === normalized);
  if (collision) {
    return { ok: false, error: `Already used by ${collision.label || 'another Glyphio shortcut'}.` };
  }
  return { ok: true };
}
