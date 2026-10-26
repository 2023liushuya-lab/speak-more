// @ts-nocheck — exercise the actual leave guard independent of the browser dialog.
import assert from 'node:assert/strict';
import { createPromptLeaveGuard } from './singlePrompt';
let dirty = false,
  busy = false,
  shown = false,
  saves = 0,
  discards = 0;
let saveResult = true;
const guard = createPromptLeaveGuard({
  hasChanges: () => dirty,
  isBusy: () => busy,
  show: (value) => {
    shown = value;
  },
  save: async () => {
    saves++;
    return saveResult;
  },
  discard: () => {
    discards++;
    dirty = false;
  },
});
assert.equal(await guard.requestLeave(), true);
assert.equal(shown, false);
dirty = true;
const stay = guard.requestLeave();
assert.equal(shown, true);
assert.equal(guard.requestLeave(), stay);
await guard.choose('stay');
assert.equal(await stay, false);
assert.equal(dirty, true);
const discard = guard.requestLeave();
await guard.choose('discard');
assert.equal(await discard, true);
assert.equal(discards, 1);
assert.equal(saves, 0);
dirty = true;
saveResult = false;
const conflict = guard.requestLeave();
await guard.choose('save');
assert.equal(await conflict, false);
assert.equal(dirty, true);
saveResult = true;
const saved = guard.requestLeave();
await guard.choose('save');
assert.equal(await saved, true);
assert.equal(saves, 2);
busy = true;
assert.equal(await guard.requestLeave(), false);
busy = false;
const disposed = guard.requestLeave();
guard.dispose();
assert.equal(await disposed, false);
console.log('Prompt save/discard/stay leave tests passed');
