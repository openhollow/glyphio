// settings/personal-sync.mjs — what Settings → Sync says about syncing the user's own snippets.
// Pure, so every state can be tested; settings.js draws it and runs the actions.

const setUp = (label) => ({ id: 'start', label, style: 'primary' });
const enterKey = { id: 'join', label: 'Enter sync key…', style: 'primary' };
const startOver = { id: 'restart', label: 'I lost the key…', style: 'ghost' };
const turnOff = { id: 'stop', label: 'Turn off…', style: 'ghost' };

/**
 * @param {object} status The `sync-status` payload.
 * @param {{computer: string}} words Platform words.
 * @returns {null | {label: string, tone: string, text: string, notes: string[], actions: object[]}}
 *   `null` while nobody is signed in: there is no account to sync with yet.
 */
export function personalSyncView(status, words) {
  if (!status?.identity || status.state === 'signedOut' || status.state === 'disabled') return null;
  const p = status.personal || { state: 'off' };
  // Another of the user's devices has it on already, so this one needs that key.
  const elsewhere = !!status.identity.personal?.keyId;
  const view = (label, tone, text, actions, notes = []) => ({ label, tone, text, actions, notes });

  switch (p.state) {
    case 'on': {
      const notes = [];
      if (p.tooLarge) notes.push(`${count(p.tooLarge, 'snippet is', 'snippets are')} too large for this server and only on this ${words.computer}.`);
      if (p.unreadable) notes.push(`${count(p.unreadable, 'record', 'records')} couldn’t be read. Update Glyphio on this ${words.computer} if another device has a newer version.`);
      return view('On', 'ok',
        'Your own snippets and groups are the same on every device with your sync key. The server only holds them encrypted.',
        [{ id: 'device', label: 'Add a device…', style: 'secondary' }, turnOff], notes);
    }
    case 'error':
      return view('Not syncing', 'error', 'Glyphio will try again by itself.', [turnOff], p.error ? [p.error] : []);
    case 'reset':
      return elsewhere
        ? view('Paused', 'error', 'This was set up again on another device, with a new sync key. Your snippets here are untouched.', [enterKey, turnOff])
        : view('Paused', 'error', 'The copy on the server was deleted from another device. Your snippets here are untouched.', [setUp('Turn on again…'), turnOff]);
    case 'needsKey':
      return view('Paused', 'error', `The sync key is missing from this ${words.computer}. Enter it again from one of your other devices.`, [enterKey, startOver, turnOff]);
    case 'otherAccount':
      return view('Paused', 'error', 'This was turned on for a different server or account, so nothing is being sent to this one.', [turnOff]);
    case 'unsupported':
      return view('Paused', 'error', 'This server doesn’t offer it any more. Your snippets here are untouched.', [turnOff]);
    default:
      if (!status.identity.personal) {
        return view('Not available', 'muted', 'This server doesn’t offer syncing your own snippets. Its operator may need to update it.', []);
      }
      return elsewhere
        ? view('Off', 'muted', 'Another of your devices already syncs your own snippets. Enter its sync key to have them here too.', [enterKey, startOver])
        : view('Off', 'muted', `Keep your own snippets and groups the same on all your devices. They are encrypted on this ${words.computer} first, with a key the server never gets.`, [setUp('Turn on…')]);
  }
}

function count(n, one, many) {
  return `${n} ${n === 1 ? one : many}`;
}
