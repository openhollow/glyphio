// Where a capture lands when the Glyphio app isn't there to take it.
const api = globalThis.browser ?? globalThis.chrome;
const $ = (id) => document.getElementById(id);
/** Browsers stop drawing a canvas beyond about this; a longer page becomes several images. */
const TALLEST = 16000;

const kept = await api.runtime.sendMessage({ type: 'result' });
const blobs = [];

async function join(group) {
  const canvas = document.createElement('canvas');
  canvas.width = group[0].w;
  canvas.height = group.reduce((sum, part) => sum + part.h, 0);
  let y = 0;
  for (const part of group) {
    const bytes = Uint8Array.from(atob(part.png), (c) => c.charCodeAt(0));
    const bitmap = await createImageBitmap(new Blob([bytes], { type: 'image/png' }));
    canvas.getContext('2d').drawImage(bitmap, 0, y);
    bitmap.close();
    y += part.h;
  }
  return new Promise((done) => canvas.toBlob(done, 'image/png'));
}

if (kept) {
  document.title = kept.title;
  let group = [];
  let height = 0;
  for (const part of kept.parts) {
    if (group.length && height + part.h > TALLEST) {
      blobs.push(await join(group));
      group = [];
      height = 0;
    }
    group.push(part);
    height += part.h;
  }
  if (group.length) blobs.push(await join(group));
  for (const blob of blobs) $('images').append(Object.assign(new Image(), { src: URL.createObjectURL(blob), alt: '' }));
  if (blobs.length > 1) {
    $('note').textContent = `A very long page, saved as ${blobs.length} images. The Glyphio app joins them into one.`;
    $('copy').disabled = true;
  }
} else {
  $('note').textContent = 'This capture is no longer available. Take it again.';
  $('save').disabled = true;
  $('copy').disabled = true;
}

$('save').addEventListener('click', () => {
  const name = (kept.title.replace(/[^\p{L}\p{N} ._-]+/gu, ' ').trim() || 'page').slice(0, 80);
  blobs.forEach((blob, i) => {
    Object.assign(document.createElement('a'), {
      href: URL.createObjectURL(blob),
      download: blobs.length > 1 ? `${name} ${i + 1}.png` : `${name}.png`,
    }).click();
  });
});
$('copy').addEventListener('click', async () => {
  await navigator.clipboard.write([new ClipboardItem({ 'image/png': blobs[0] })]);
  $('note').textContent = 'Copied.';
});
