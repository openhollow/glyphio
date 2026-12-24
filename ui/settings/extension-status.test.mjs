import test from 'node:test';
import assert from 'node:assert/strict';
import { extensionSummary } from './extension-status.mjs';

const b = (name, connected) => ({ name, connected });

test('the summary says what is connected, and whether the extension has shown up', () => {
  assert.equal(extensionSummary({ browsers: [], live: 0 }), 'No supported browser was found on this computer.');
  assert.equal(extensionSummary({ browsers: [b('A', false), b('B', false)], live: 0 }), 'Not connected. Found A and B.');
  assert.equal(
    extensionSummary({ browsers: [b('A', true)], live: 0 }),
    'Connected: A. The extension is not running in a browser yet.',
  );
  assert.equal(
    extensionSummary({ browsers: [b('A', true), b('B', false)], live: 1 }),
    'Connected: A. The extension is running. Not connected: B.',
  );
});
