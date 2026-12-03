// SPDX-License-Identifier: GPL-3.0-or-later
// Open the actual HTTP page with Chromium's normal CSP enforcement.
const [port, url] = process.argv.slice(2);
const version = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
const ws = new WebSocket(version.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
let id = 0;
const pending = new Map();
ws.onmessage = event => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    const { resolve, reject } = pending.get(message.id);
    pending.delete(message.id);
    message.error ? reject(new Error(message.error.message)) : resolve(message.result);
  }
};
const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
  const requestId = ++id;
  pending.set(requestId, { resolve, reject });
  ws.send(JSON.stringify({ id: requestId, method, params, ...(sessionId ? { sessionId } : {}) }));
});
try {
  const { targetId } = await send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
  const violations = [];
  ws.addEventListener('message', event => {
    const message = JSON.parse(event.data);
    if (message.method === 'Runtime.exceptionThrown') violations.push('uncaught page exception');
    if (message.method === 'Runtime.consoleAPICalled' && message.params.type === 'error') {
      const text = (message.params.args || []).map(arg => arg.value || '').join(' ');
      if (/content security policy|refused to/i.test(text)) violations.push(text);
    }
    if (message.method === 'Runtime.bindingCalled' && message.params.name === 'cspViolation') violations.push(message.params.payload);
  });
  await send('Runtime.enable', {}, sessionId);
  await send('Runtime.addBinding', { name: 'cspViolation' }, sessionId);
  await send('Page.enable', {}, sessionId);
  await send('Page.addScriptToEvaluateOnNewDocument', { source: `addEventListener('securitypolicyviolation', e => cspViolation(e.violatedDirective + ': ' + e.blockedURI));` }, sessionId);
  await send('Page.navigate', { url }, sessionId);
  await new Promise(resolve => setTimeout(resolve, 2500));
  await send('Target.closeTarget', { targetId });
  if (violations.length) throw new Error(violations.join('\n'));
  process.stdout.write('CSP smoke passed: zero violations on main page load\n');
} finally { ws.close(); }
