import test from 'node:test';
import assert from 'node:assert/strict';
import { detectOs, keys, words } from './platform.mjs';

test('the system comes from the browser, and is the Mac outside a page', () => {
  const doc = {};
  assert.equal(detectOs({ platform: 'MacIntel' }, doc), 'macos');
  assert.equal(detectOs({ platform: 'Win32' }, doc), 'windows');
  assert.equal(detectOs({ platform: 'Linux x86_64' }, doc), 'linux');
  assert.equal(detectOs({ platform: 'Linux x86_64' }, undefined), 'macos');
});

test('Mac symbols are spelled out elsewhere and left alone on the Mac', () => {
  assert.equal(keys('⌘↵ save · Esc cancel', 'macos'), '⌘↵ save · Esc cancel');
  assert.equal(keys('⌘↵ save · Esc cancel', 'windows'), 'Ctrl+Enter save · Esc cancel');
  assert.equal(keys('Clear clipboard history (⌘⇧⌫)', 'linux'), 'Clear clipboard history (Ctrl+Shift+Backspace)');
  assert.equal(keys('press ⌥⇧X to snip', 'windows'), 'press Alt+Shift+X to snip');
  assert.equal(keys('hold ⇧ for straight lines', 'windows'), 'hold Shift for straight lines');
  assert.equal(keys('↩', 'linux'), 'Enter');
  assert.equal(keys('A plain Sentence 1', 'windows'), 'A plain Sentence 1');
});

test('every system has every word', () => {
  for (const os of ['macos', 'windows', 'linux']) {
    assert.deepEqual(Object.keys(words(os)), Object.keys(words('macos')));
  }
});
