const api = globalThis.browser ?? globalThis.chrome;
const $ = (id) => document.getElementById(id);
const EVERYWHERE = { origins: ['<all_urls>'] };

for (const button of document.querySelectorAll('[data-mode]')) {
  button.addEventListener('click', async () => {
    // Unticked means "however Glyphio is set up", not "never".
    await api.runtime.sendMessage({ type: 'capture', mode: button.dataset.mode, silent: $('silent').checked || null });
    window.close();
  });
}
$('silent').addEventListener('change', (e) => api.storage.local.set({ silent: e.target.checked }));
$('everywhere').addEventListener('change', async (e) => {
  // Asked for straight from the click: browsers refuse the question any later.
  if (e.target.checked) e.target.checked = await api.permissions.request(EVERYWHERE);
  else await api.permissions.remove(EVERYWHERE);
});

const { silent = false, problem } = await api.storage.local.get(['silent', 'problem']);
$('silent').checked = silent;
if (problem) {
  $('problem').textContent = problem;
  $('problem').hidden = false;
  api.storage.local.remove('problem');
}
$('everywhere').checked = await api.permissions.contains(EVERYWHERE);

const status = await api.runtime.sendMessage({ type: 'status' });
const known = status?.app || status?.absent;
document.querySelector('[data-mode="window"]').disabled = !known;
$('silent').disabled = !known;
$('everywhere').disabled = !known;
$('status').textContent = status?.app
  ? `Connected to Glyphio ${status.version}.`
  : status?.absent
    ? 'Glyphio isn’t running. Taking a capture starts it.'
    : 'Glyphio isn’t connected, so captures open in a tab to save. To connect it, open Glyphio and choose Settings › Capture › Connect browsers.';
