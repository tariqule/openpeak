// Drives the built interface in Chrome against the real service, with made-up data only.
// The bridge below stands in for the desktop shell and exists only in this test.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { AxeBuilder } from '@axe-core/playwright';
import { chromium } from 'playwright';
import { preview } from 'vite';

const shots = process.env.SHOTS;
const home = realpathSync(mkdtempSync(join(tmpdir(), 'openpeak-e2e-')));
const data = join(home, 'openpeak');
const shop = join(home, 'code/shop');
const line = (o) => `${JSON.stringify(o)}\n`;

mkdirSync(shop, { recursive: true });
const git = (...a) => execFileSync('git', ['-C', shop, '-c', 'user.name=T', '-c', 'user.email=t@example.test', ...a]);
git('init', '-q', '-b', 'main');
git('commit', '-q', '--allow-empty', '-m', 'first');
const claude = join(home, '.claude/projects/shop');
mkdirSync(claude, { recursive: true });
const turn = (id, i, role, text) =>
  line({ type: role, uuid: `${id}-${i}`, cwd: shop, gitBranch: 'main', version: '2.1.0', timestamp: `2026-12-${10 + (i % 9)}T10:00:0${i % 10}Z`, message: { role, content: text } });
writeFileSync(
  join(claude, 'stripe.jsonl'),
  turn('a', 0, 'user', 'Webhooks from Stripe arrive twice and customers get two emails. <img src=x onerror=alert(1)>') +
    turn('a', 1, 'assistant', 'The root cause was a missing idempotency key on the webhook handler.') +
    Array.from({ length: 230 }, (_, i) => turn('a', i + 2, i % 2 ? 'assistant' : 'user', `Step ${i}. ${'More detail about the change. '.repeat(i % 7)}`)).join('') +
    turn('a', 300, 'assistant', 'We decided to store processed event numbers in the zanzibar table.'),
);
writeFileSync(
  join(claude, 'footer.jsonl'),
  turn('b', 0, 'user', 'Add a darker footer color') +
    turn('c', 0, 'assistant', [{ type: 'tool_use', name: 'Edit', input: { file: 'footer.css' } }]) +
    turn('d', 0, 'user', [{ type: 'tool_result', content: 'Changed footer.css' }]) +
    turn('b', 1, 'assistant', '**Done.** See [the docs](https://example.com/x).\n\n![pixel](https://example.com/pixel.png)'));
const codex = join(home, '.codex/sessions/2026/12/12');
mkdirSync(codex, { recursive: true });
const cx = (type, payload) => line({ timestamp: '2026-12-12T09:00:00Z', type, payload });
writeFileSync(
  join(codex, 'rollout-2026-12-12T09-00-00-019b2ea4-aaaa-bbbb-cccc-58208e1f0000.jsonl'),
  cx('session_meta', { id: 'x', cwd: shop, cli_version: '0.106.0', git: { branch: 'main' } }) +
    cx('response_item', { type: 'message', role: 'user', content: [{ type: 'input_text', text: 'Review the checkout tests' }] }) +
    cx('event_msg', { type: 'token_count', info: { last_token_usage: { input_tokens: 1200, cached_input_tokens: 800, output_tokens: 90 } } }),
);

const copilot = join(home, '.copilot/session-state/0b7c-1');
mkdirSync(copilot, { recursive: true });
writeFileSync(join(copilot, 'events.jsonl'), line({ id: '1', type: 'user.message', timestamp: '2026-12-01T09:00:00Z', data: { content: 'Explain the tax rounding' } }));

const cursor = join(home, '.cursor/projects/1700000000/agent-transcripts/c-1');
mkdirSync(cursor, { recursive: true });
writeFileSync(join(cursor, 'c-1.jsonl'), line({ role: 'user', message: { content: [{ type: 'text', text: '<user_query>Sort the invoice list</user_query>' }] } }));
utimesSync(join(cursor, 'c-1.jsonl'), new Date('2026-11-30'), new Date('2026-11-30'));

// A model server with fixed answers, so the suggestions on screen are the same every time.
const model = createServer((q, r) => {
  let body = '';
  q.on('data', (d) => (body += d));
  q.on('end', () => {
    if (q.url === '/v1/models') return r.end(JSON.stringify({ data: [{ id: 'test-model' }] }));
    const ask = JSON.parse(body);
    const text = ask.messages.at(-1).content;
    const form = JSON.stringify(ask.response_format ?? {});
    const say = (content, logprobs) => r.end(JSON.stringify({ choices: [{ message: { content }, logprobs }] }));
    if (form.includes('unfinished')) return say(JSON.stringify({ title: 'Stop double webhook emails', category: 'Debugging', unfinished: text.includes('Stripe') ? 'The old emails still need an apology.' : '' }));
    if (form.includes('notes')) {
      const quote = 'The root cause was a missing idempotency key on the webhook handler.';
      const notes = text.includes(quote) ? [{ message: 1, type: 'solution', quote, note: 'Double emails came from a missing idempotency key.' }] : [];
      return say(JSON.stringify({ notes }));
    }
    say('A', { content: [{ top_logprobs: [{ token: 'A', logprob: -0.1 }, { token: 'Q', logprob: -2.35 }] }] });
  });
});
await new Promise((r) => model.listen(0, '127.0.0.1', r));

const bin = new URL('../../../target/debug/openpeak', import.meta.url).pathname;
const env = { PATH: process.env.PATH, HOME: home, OPENPEAK_HOME: data };
const service = spawn(bin, ['daemon'], { env, stdio: 'inherit' });

function rpc(body) {
  return new Promise((ok, fail) => {
    const token = readFileSync(join(data, 'run/token'), 'utf8');
    const s = connect(join(data, 'run/openpeak.sock'));
    let out = '';
    s.on('error', fail);
    s.on('data', (d) => {
      out += d;
      if (out.endsWith('\n')) {
        s.end();
        ok(out);
      }
    });
    s.write(line({ api: 1, token, ...JSON.parse(body) }));
  });
}
const bridge = {
  name: 'bridge',
  configurePreviewServer(server) {
    server.middlewares.use('/rpc', (q, r) => {
      let body = '';
      q.on('data', (d) => (body += d));
      q.on('end', () =>
        rpc(body).then(
          (x) => r.end(x),
          () => r.end('{"error":{"code":"INTERNAL","message":"The OpenPeak service is not reachable"}}'),
        ),
      );
    });
  },
};
// The same policy the desktop app enforces, except that the test bridge is reached over HTTP.
const { csp } = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url))).app.security;
const headers = { 'Content-Security-Policy': csp.replace(/connect-src [^;]+/, "connect-src 'self'") };
const server = await preview({ plugins: [bridge], preview: { headers, port: 5189, host: '127.0.0.1' }, logLevel: 'error' });
const browser = await chromium.launch({ channel: 'chrome' });
const context = await browser.newContext({ viewport: { width: 1180, height: 780 }, colorScheme: 'light', reducedMotion: 'reduce' });
const page = await context.newPage();
page.setDefaultTimeout(8000);
const problems = [];
page.on('pageerror', (e) => problems.push(e.message));
page.on('console', (m) => m.text().includes('Content Security Policy') && problems.push(m.text()));
page.on('console', (m) => m.text().includes('Content Security Policy') && problems.push(m.text()));
page.on('dialog', (d) => {
  problems.push('imported text ran as code');
  d.dismiss();
});

const button = (name) => page.getByRole('button', { name, exact: true });
async function check(name) {
  for (const scheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme: scheme });
    const { violations } = await new AxeBuilder({ page }).analyze();
    for (const v of violations) problems.push(`${name} (${scheme}): ${v.id} ${v.nodes.map((n) => n.target).join(' ')}`);
    if (shots) await page.screenshot({ path: join(shots, `${name}-${scheme}.png`) });
  }
  await page.emulateMedia({ colorScheme: 'light' });
}

try {
  await page.goto('http://127.0.0.1:5189');
  await check('1-welcome');
  await page.getByLabel(/passphrase instead/).check();
  await page.getByLabel('Passphrase', { exact: false }).last().fill('a long test phrase');
  await button('Create workspace').click();
  // The first screen offers everything found, and reads nothing before the answer.
  await page.getByRole('heading', { name: 'Import your conversations' }).waitFor();
  await page.getByText('2 files, ').waitFor();
  assert.equal(await page.getByRole('checkbox', { checked: true }).count(), 4);
  assert.equal(JSON.parse(await rpc('{"method":"source.list"}')).ok.length, 0);
  await check('2-first-import');
  await page.getByRole('checkbox', { name: /Codex/ }).uncheck();
  await page.getByRole('checkbox', { name: /Copilot/ }).uncheck();
  await button('Import 2 of 4').click();
  await page.getByRole('heading', { name: 'Pick up where you left off' }).waitFor();
  await page.locator('.latest').waitFor();
  await button('Agents').click();
  await page.getByText(/2 conversations from 2 files/).waitFor();
  await page.getByText(/1 conversation from 1 file\./).waitFor();
  await button('Review import of Codex').click();
  await page.getByText(/OpenPeak will read 1 file /).waitFor();
  await check('2-approve');
  await button('Approve and import').click();
  await page.getByText(/1 conversation from 1 file\./).nth(1).waitFor();
  await page.getByRole('button', { name: 'Review import of GitHub Copilot CLI' }).waitFor();
  await check('3-agents');

  // Find forgotten work from anywhere, by keyboard, and land on the exact message.
  await page.keyboard.press('Meta+k');
  await page.keyboard.type('zanzibar');
  await page.getByRole('option').first().waitFor();
  await page.waitForFunction(() => document.querySelector('.search mark')?.textContent === 'zanzibar');
  await check('4-search');
  await page.keyboard.press('Enter');
  await page.locator('.message.target').waitFor();
  // The message must really be on screen, not only in the page.
  await page.waitForFunction(() => {
    const m = document.querySelector('.message.target');
    const box = m.getBoundingClientRect();
    return box.top > 0 && box.bottom < innerHeight && m.innerText.includes('zanzibar table');
  });
  await check('5-conversation');

  await button('Resume').click();
  await page.getByText(`cd ${shop} && claude --resume stripe`).waitFor();
  await check('6-resume');
  await button('Close').click();
  await button('Hand off to another agent').click();
  await page.getByText('# Handoff:').waitFor();
  await button('Close').click();
  renameSync(shop, `${shop}-moved`);
  await button('Resume').click();
  await page.getByText(/no longer exists/).waitFor();
  assert.equal(await page.getByText('claude --resume').count(), 0);
  await button('Close').click();
  renameSync(`${shop}-moved`, shop);

  await page.getByLabel('Title').fill('Double webhook emails');
  await page.keyboard.press('Enter');
  await page.getByText('Conversation renamed').waitFor();
  await button('Undo').click();
  await page.getByText('Undone: rename conversation').waitFor();

  await button('Conversations').click();
  await page.locator('.rows .row').nth(2).waitFor();
  await page.getByRole('button', { name: /footer color/ }).click();
  // Replies are formatted, and nothing in them can be opened or loaded from the internet.
  await page.locator('.formatted strong', { hasText: 'Done.' }).waitFor();
  assert.equal(await page.locator('.message a, .message img').count(), 0);
  await page.getByText('2 steps: Edit').click();
  await page.getByText('Tool result').click();
  await page.getByText('Changed footer.css', { exact: true }).last().waitFor();
  await check('7-steps');
  await page.locator('summary', { hasText: 'More' }).click();
  await button('Pin to top').click();
  await page.getByText(/^Pinned/).waitFor();
  await button('Back').click();
  await page.getByRole('heading', { name: 'Pinned' }).waitFor();
  await check('7-conversations');
  await page.getByLabel('Source').selectOption('codex');
  await page.waitForFunction(() => document.querySelectorAll('.rows .row').length === 1);
  await page.getByLabel('Search', { exact: true }).fill('nothing-has-this');
  await page.getByText('No matches').waitFor();
  await button('Conversations').click();
  await button('Overview').click();
  await page.getByText('Pick up where you left off').waitFor();
  assert.match(await page.locator('.latest').innerText(), /Webhooks from Stripe/, 'a pinned conversation is not the latest one');
  await check('8-overview');
  await button('Projects').click();
  await page.getByText('3 conversations with').waitFor();
  await check('9-projects');
  await button('Memory').click();
  await button('Look for new items').click();
  await page.getByText('We decided to store').waitFor();
  await button('Confirm').first().click();
  await page.locator('.memories .confirmed').waitFor();
  await check('10-memory');
  await button('Resources').click();
  await page.getByText(/Pressure is/).waitFor();
  await page.getByText('1,200').waitFor();
  await check('11-resources');
  await button('Settings').click();
  await page.getByText('Recommended for this Mac').first().waitFor();
  // Nothing is chosen, so nothing may run or have been fetched.
  await check('12-settings');
  await page.getByLabel(/^Local-only mode/).click();
  await page.waitForFunction(() => [...document.querySelectorAll('button')].filter((b) => b.textContent === 'Download').every((b) => b.disabled));
  await page.getByText('Use a model server you already run').click();
  await page.getByLabel('Server address').fill('http://example.com:80');
  await button('Find models').click();
  await page.getByText('Use an address on this computer').waitFor();
  await page.getByLabel('Server address').fill(`http://127.0.0.1:${model.address().port}`);
  await button('Find models').click();
  await page.getByLabel('For understanding conversations').selectOption('test-model');
  await button('Save models').click();
  await button('Read them now').click();
  await page.getByText('All conversations have been read.').waitFor();
  await check('13-settings-model');

  // Suggestions show their source and certainty, and wait for a person.
  await button('Memory').click();
  await page.getByText('Found by a local model, 90% sure').waitFor();
  await page.locator('.memories blockquote').getByText('missing idempotency key on the webhook handler').waitFor();
  await check('14-memory-model');
  await page.locator('.memories li', { hasText: 'Double emails came from' }).getByRole('button', { name: 'Edit' }).click();
  await page.getByLabel('What should be remembered').fill('Webhook handlers need an idempotency key.');
  await check('15-edit');
  await button('Save and confirm').click();
  await page.locator('.memories .confirmed', { hasText: 'Webhook handlers need' }).waitFor();
  await button('Overview').click();
  await page.getByRole('heading', { name: 'Possibly unfinished' }).waitFor();
  await check('16-overview-model');
  await button('The old emails still need an apology.').click();
  await page.getByText('Title suggested by a local model.').waitFor();
  await check('17-suggested-title');
  await button('Mark as finished').click();
  await page.getByText('Marked as finished').waitFor();
  await button('Use the original').click();
  await page.getByText('Original title restored').waitFor();
  await page.getByText('Title suggested by a local model.').waitFor({ state: 'detached' });

  // New messages arrive while the app is open.
  appendFileSync(join(claude, 'footer.jsonl'), turn('b', 2, 'user', 'Also change the xylophone icon'));
  await button('Overview').click();
  await button('Import new conversations').click();
  await button('Import new conversations').waitFor();
  await page.keyboard.press('Meta+k');
  await page.keyboard.type('xylophone');
  await page.waitForFunction(() => document.querySelector('.search mark')?.textContent === 'xylophone');
  await page.keyboard.press('Escape');

  await button('Lock').click();
  await button('Unlock').waitFor();
  await page.getByLabel('Passphrase').fill('not the phrase');
  await button('Unlock').click();
  await page.getByText('Wrong passphrase or damaged key').waitFor();
  service.kill();
  await new Promise((r) => service.once('exit', r));
  await page.reload();
  await page.getByText('The OpenPeak service is not reachable').waitFor();
  await page.setViewportSize({ width: 480, height: 800 });
  assert.deepEqual(problems, []);
  console.log('PASS: full journey, 18 screens, light and dark, no accessibility violations');
} catch (e) {
  if (shots) await page.screenshot({ path: join(shots, 'failure.png') });
  console.error('Problems so far:', problems);
  throw e;
} finally {
  await browser.close();
  await server.close();
  model.close();
  service.kill();
  rmSync(home, { recursive: true, force: true });
}
