// Turning what the browser hands over into pictures of the page alone. The browser's own
// capture call returns exactly the page viewport, never tabs, address bar or bookmarks, so
// there is nothing to crop away. Everything that touches the browser comes in through `io`,
// so the arithmetic can be tested without one (see ui/extension/capture.test.mjs).

/** Most pixels in one part, so a part stays far below the 64 MB native-messaging limit. */
const PART_PIXELS = 4_000_000;
/** Share of the viewport kept as overlap between scrolls: rows near the edges can be mid-paint. */
const OVERLAP = 0.1;
const IMAGE_WAIT = 1500;

/**
 * The rows of a frame that are new. `top` is where the frame's first row falls on the finished
 * image and `covered` how many rows are already there, both in image pixels.
 */
export function freshRows(top, height, covered) {
  const from = Math.max(covered, top);
  const to = top + height;
  return to > from ? { skip: from - top, rows: to - from, gap: Math.max(0, top - covered) } : null;
}

/** Cut `rows` into runs of at most PART_PIXELS. */
export function partHeights(width, rows) {
  const most = Math.max(1, Math.floor(PART_PIXELS / width));
  const out = [];
  for (let left = rows; left > 0; left -= most) out.push(Math.min(left, most));
  return out;
}

/** A dragged rectangle (CSS px) as whole image pixels inside a `width` × `height` frame. */
export function cropRect(rect, scale, width, height) {
  const x = Math.min(width - 1, Math.max(0, Math.round(rect.x * scale)));
  const y = Math.min(height - 1, Math.max(0, Math.round(rect.y * scale)));
  const right = Math.min(width, Math.max(x + 1, Math.round((rect.x + rect.w) * scale)));
  const bottom = Math.min(height, Math.max(y + 1, Math.round((rect.y + rect.h) * scale)));
  return { x, y, w: right - x, h: bottom - y };
}

/** Emit the crop of `frame` in parts small enough to send. */
async function emitCrop(io, frame, crop) {
  let y = crop.y;
  for (const h of partHeights(crop.w, crop.h)) {
    await io.emit(await frame.crop({ x: crop.x, y, w: crop.w, h }), { w: crop.w, h });
    y += h;
  }
}

export async function captureVisible(io) {
  const page = await io.view();
  const frame = await io.shoot();
  try {
    await emitCrop(io, frame, { x: 0, y: 0, w: frame.width, h: frame.height });
    return { scale: frame.width / page.innerWidth };
  } finally {
    frame.close();
  }
}

export async function captureSnip(io, rect) {
  const page = await io.view();
  const frame = await io.shoot();
  try {
    const scale = frame.width / page.innerWidth;
    await emitCrop(io, frame, cropRect(rect, scale, frame.width, frame.height));
    return { scale };
  } finally {
    frame.close();
  }
}

/**
 * The whole scrolling page (or the panel that scrolls, in web apps that pin the document).
 *
 * The page is moved to known positions and says where it actually ended up, so frames are
 * placed by arithmetic instead of by comparing pixels: repeated content, video and animation
 * cannot shift a join. Everything changed in the page is put back, however this ends.
 */
export async function captureFull(io, { maxHeight = 30000 } = {}) {
  let reason = 'end';
  let scale = 1;
  try {
    let page = await io.page('prepare');
    if (!(page.viewport > 0 && page.region.w > 0)) throw new Error('This page has nothing to capture.');
    await io.page('pin', false);
    let covered = 0; // image rows emitted
    let width = 0;
    for (let first = true; ; first = false) {
      page = await settle(io);
      const frame = await io.shoot();
      try {
        scale = frame.width / page.innerWidth;
        const region = cropRect(page.region, scale, frame.width, frame.height);
        if (first) width = region.w;
        else if (region.w !== width) {
          reason = 'resized'; // rows of another width cannot join the image
          break;
        }
        const fresh = freshRows(Math.round(page.y * scale), region.h, covered);
        if (fresh?.gap) throw new Error('The page moved while it was being captured. Try again.');
        if (fresh) {
          await emitCrop(io, frame, { x: region.x, y: region.y + fresh.skip, w: region.w, h: fresh.rows });
          covered += fresh.rows;
        }
      } finally {
        frame.close();
      }
      const bottom = page.y + page.viewport;
      io.progress?.(Math.min(1, bottom / page.extent));
      if (bottom >= page.extent - 1) break;
      if (bottom >= maxHeight) { reason = 'limit'; break; }
      if (io.stopped?.()) { reason = 'stopped'; break; }
      const before = page.y;
      if (first) await io.page('pin', true); // from here nothing pinned to the window belongs
      page = await io.page('to', Math.floor(before + page.viewport * (1 - OVERLAP)));
      if (page.y <= before) break; // it says there is more but will not go there
    }
  } finally {
    await io.page('restore').catch(() => {});
  }
  return { scale, reason };
}

/** Let the page paint and images in view arrive, within reason. */
async function settle(io) {
  await io.painted();
  const deadline = io.now() + IMAGE_WAIT;
  let page = await io.page('state');
  while (page.pending > 0 && io.now() < deadline) {
    await io.wait(100);
    page = await io.page('state');
  }
  return page;
}
