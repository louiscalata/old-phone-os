// SPDX-License-Identifier: GPL-3.0-or-later
// Execute the home calendar poller against stalled, failed, and late responses.
const assert = require('node:assert/strict');
const vm = require('node:vm');
const fs = require('node:fs');
const source = fs.readFileSync(0, 'utf8');
const nodes = new Map(), jobs = [], timers = [], timeouts = [];
class Element {
  constructor(tag) { this.tag = tag; this.children = []; this.text = ''; this.parentNode = null; }
  set textContent(value) { this.text = value; this.children = []; }
  get textContent() { return this.text; }
  appendChild(child) { this.children.push(child); child.parentNode = this; return child; }
  insertBefore(child) { this.children.push(child); child.parentNode = this; nodes.set(child.id, child); return child; }
  setAttribute() {}
}
const date = new Element('div');
new Element('section').appendChild(date);
nodes.set('lock-date', date);
const context = {
  document: {
    getElementById: id => nodes.get(id) || null,
    createElement: tag => new Element(tag),
    querySelector: () => ({content: 'fixture-token'}),
    querySelectorAll: () => [],
    documentElement: {setAttribute() {}},
  },
  window: {oposHooks: []},
  fetch: (path, options) => path === '/api/calendar'
    ? new Promise((resolve, reject) => jobs.push({resolve, reject, options}))
    : Promise.resolve({ok: false, json: () => Promise.resolve(null)}),
  setInterval: callback => timers.push(callback),
  setTimeout: callback => { const timer = {callback, cleared: false}; timeouts.push(timer); return timer; },
  clearTimeout: timer => { timer.cleared = true; },
  AbortController: class {
    constructor() { this.signal = {aborted: false}; }
    abort() { this.signal.aborted = true; }
  },
  URLSearchParams,
  location: {search: ''},
};
vm.createContext(context);
vm.runInContext(source, context);
const flush = async () => { for (let i = 0; i < 12; i++) await Promise.resolve(); };
const respond = (job, body) => job.resolve({ok: true, json: () => Promise.resolve(body)});

(async () => {
  const pollNext = timers[timers.length - 1];
  assert.equal(jobs.length, 1, 'the initial calendar poll starts');
  pollNext();
  assert.equal(jobs.length, 1, 'a pending poll prevents overlapping requests');

  respond(jobs[0], {clock_ok: true, next_lock: 'Next: base'});
  await flush();
  assert.equal(nodes.get('lock-next').textContent, 'Next: base');

  pollNext();
  assert.equal(jobs.length, 2);
  jobs[1].reject(new Error('temporary network failure'));
  await flush();
  assert.equal(nodes.get('lock-next').textContent, '', 'a failed latest request clears stale data');

  pollNext();
  respond(jobs[2], {clock_ok: true, next_lock: 'Next: newer'});
  await flush();
  assert.equal(nodes.get('lock-next').textContent, 'Next: newer');

  pollNext();
  const hung = jobs[3], timeout = timeouts[timeouts.length - 1];
  pollNext();
  assert.equal(jobs.length, 4, 'a pending poll cannot accumulate another request');
  timeout.callback();
  assert.equal(nodes.get('lock-next').textContent, '', 'the latest poll timeout clears stale data');
  assert.equal(hung.options.signal.aborted, true, 'the timeout aborts the network request');
  pollNext();
  assert.equal(jobs.length, 4, 'the timed-out request remains guarded until abort settles');
  respond(hung, {clock_ok: true, next_lock: 'Next: late'});
  await flush();
  assert.equal(nodes.get('lock-next').textContent, '', 'a late response cannot restore timed-out data');
  pollNext();
  assert.equal(jobs.length, 5, 'polling resumes after the aborted request settles');
  respond(jobs[4], {clock_ok: true, next_lock: 'Next: after abort'});
  await flush();

  context.AbortController = undefined;
  pollNext();
  const unabortable = jobs[5], fallbackTimeout = timeouts[timeouts.length - 1];
  fallbackTimeout.callback();
  assert.equal(nodes.get('lock-next').textContent, '', 'the unabortable timeout clears stale data');
  pollNext();
  assert.equal(jobs.length, 7, 'polling resumes after an unabortable request times out');
  respond(unabortable, {clock_ok: true, next_lock: 'Next: stale'});
  await flush();
  assert.equal(nodes.get('lock-next').textContent, '', 'a late unabortable response stays ignored');
  respond(jobs[6], {clock_ok: true, next_lock: 'Next: resumed'});
  await flush();
  assert.equal(nodes.get('lock-next').textContent, 'Next: resumed');
  console.log('home calendar poller checks passed');
})().catch(error => { console.error(error); process.exit(1); });
