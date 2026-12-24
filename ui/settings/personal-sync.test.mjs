import test from 'node:test';
import assert from 'node:assert/strict';
import { personalSyncView } from './personal-sync.mjs';

const words = { computer: 'Mac' };
const status = (personal, info = { maxSealed: 1 }, state = 'idle') =>
  ({ state, identity: { sub: 'me', teams: [], personal: info }, personal });
const ids = (view) => view.actions.map((a) => a.id);

test('nothing is offered until someone is signed in', () => {
  assert.equal(personalSyncView(undefined, words), null);
  assert.equal(personalSyncView({ state: 'disabled', personal: { state: 'off' } }, words), null);
  assert.equal(personalSyncView(status({ state: 'on' }, undefined, 'signedOut'), words), null);
});

test('a first device sets it up and a later one is asked for the key', () => {
  assert.deepEqual(ids(personalSyncView(status({ state: 'off' }), words)), ['start']);
  assert.deepEqual(ids(personalSyncView(status({ state: 'off' }, { keyId: 'k', maxSealed: 1 }), words)), ['join', 'restart']);
});

test('a server without it offers no button', () => {
  const view = personalSyncView(status({ state: 'off' }, null), words);
  assert.deepEqual(view.actions, []);
});

test('every state that was turned on can be turned off', () => {
  for (const state of ['on', 'error', 'reset', 'needsKey', 'otherAccount', 'unsupported']) {
    assert.ok(ids(personalSyncView(status({ state }), words)).includes('stop'), state);
  }
});

test('after a reset, what helps depends on whether there is a new key', () => {
  assert.deepEqual(ids(personalSyncView(status({ state: 'reset' }), words)), ['start', 'stop']);
  assert.deepEqual(ids(personalSyncView(status({ state: 'reset' }, { keyId: 'k', maxSealed: 1 }), words)), ['join', 'stop']);
});

test('what stayed behind is said while it is on', () => {
  const { notes } = personalSyncView(status({ state: 'on', tooLarge: 1, unreadable: 2 }), words);
  assert.match(notes[0], /^1 snippet is too large/);
  assert.match(notes[1], /^2 records /);
  assert.deepEqual(personalSyncView(status({ state: 'on', tooLarge: 0, unreadable: 0 }), words).notes, []);
});
