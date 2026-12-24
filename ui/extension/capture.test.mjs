// The extension's capture arithmetic against a pretend browser. Lives under ui/ because that is
// where `npm test` looks.
import test from 'node:test';
import assert from 'node:assert/strict';
import { captureFull, captureSnip, captureVisible, cropRect, freshRows, partHeights } from '../../extension/capture.js';

/** A page whose every row is its own number, so a repeated or missing row shows. */
function pretend({ height = 2500, view = 700, scale = 2, region = { x: 0, y: 0, w: 1000 }, drift = 0, shrinkAt = Infinity, stopAfter = Infinity } = {}) {
  const log = { rows: [], calls: [], widths: new Set() };
  let y = 0;
  let shots = 0;
  const at = () => ({
    y, extent: height, viewport: view, inner: view, innerWidth: 1000, pending: 0,
    region: { ...region, h: view, w: shots >= shrinkAt ? region.w - 100 : region.w },
  });
  const io = {
    view: async () => ({ innerWidth: 1000, innerHeight: view }),
    painted: async () => {},
    wait: async () => {},
    now: () => 0,
    stopped: () => shots >= stopAfter,
    async page(call, arg) {
      log.calls.push(call);
      if (call === 'prepare') y = 0;
      if (call === 'to') y = Math.min(height - view, Math.max(0, arg + drift));
      return at();
    },
    async shoot() {
      shots++;
      const top = Math.round(y * scale);
      return {
        width: 1000 * scale,
        height: (region.y + view) * scale,
        close() {},
        crop: async (c) => ({ first: top + c.y - region.y * scale, ...c }),
      };
    },
    async emit(part, size) {
      log.widths.add(size.w);
      for (let i = 0; i < size.h; i++) log.rows.push(part.first + i);
    },
  };
  return { io, log };
}

const everyRowOnce = (rows, n) => rows.length === n && rows.every((r, i) => r === i);

test('a full page is every row once, in order, at any scale', async () => {
  for (const scale of [1, 1.25, 1.5, 2]) {
    const { io, log } = pretend({ scale });
    const out = await captureFull(io);
    assert.deepEqual(out, { scale, reason: 'end' });
    assert.ok(everyRowOnce(log.rows, 2500 * scale), `scale ${scale}: ${log.rows.length} rows`);
    assert.equal(log.calls.at(-1), 'restore');
  }
});

test('a page that lands short of where it was sent still joins exactly', async () => {
  const { io, log } = pretend({ drift: -37 });
  await captureFull(io);
  assert.ok(everyRowOnce(log.rows, 5000));
});

test('a panel inside the page is captured without what surrounds it', async () => {
  const { io, log } = pretend({ region: { x: 200, y: 60, w: 600 } });
  await captureFull(io);
  assert.deepEqual([...log.widths], [1200]);
  assert.ok(everyRowOnce(log.rows, 5000));
});

test('a page that jumps past a gap is an error, and is put back', async () => {
  const { io, log } = pretend({ drift: 200, height: 9000 });
  await assert.rejects(captureFull(io), /moved while/);
  assert.equal(log.calls.at(-1), 'restore');
});

test('the height limit, Escape and a resize each end it with the rows so far', async () => {
  const limit = pretend({ height: 9000 });
  assert.equal((await captureFull(limit.io, { maxHeight: 2000 })).reason, 'limit');
  const stopped = pretend({ stopAfter: 2 });
  assert.equal((await captureFull(stopped.io)).reason, 'stopped');
  const resized = pretend({ shrinkAt: 2 });
  assert.equal((await captureFull(resized.io)).reason, 'resized');
  for (const { log } of [limit, stopped, resized]) assert.ok(everyRowOnce(log.rows, log.rows.length));
});

test('a snip and the visible area are cut from one frame', async () => {
  const snip = pretend();
  await captureSnip(snip.io, { x: 10, y: 20, w: 300, h: 40 });
  assert.deepEqual([snip.log.rows[0], snip.log.rows.length, [...snip.log.widths]], [40, 80, [600]]);
  const all = pretend();
  assert.deepEqual(await captureVisible(all.io), { scale: 2 });
  assert.ok(everyRowOnce(all.log.rows, 1400));
});

test('arithmetic stays inside the frame', () => {
  assert.deepEqual(cropRect({ x: 990, y: -5, w: 50, h: 10 }, 1, 1000, 700), { x: 990, y: 0, w: 10, h: 5 });
  assert.equal(freshRows(0, 100, 100), null);
  assert.deepEqual(freshRows(90, 100, 100), { skip: 10, rows: 90, gap: 0 });
  assert.equal(partHeights(2000, 5000).reduce((a, b) => a + b), 5000);
});
