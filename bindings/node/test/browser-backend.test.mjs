import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { createSession, Timeout } from '../index.js';

test('the runtime engine name is rejected', async () => {
  await assert.rejects(
    createSession({ engine: 'runtime' }),
    /engine must be 'rust', 'webkit' or 'webkit-wpe'/,
  );
});

test('headed mode requires platform WebKit', async () => {
  await assert.rejects(createSession({ headless: false }), /headless=false/);
});

test(
  'macOS WebKit can open a headed page',
  { skip: process.platform !== 'darwin' || !process.env.BRIMP_WEBKIT_EXECUTABLE },
  async () => {
    const session = await createSession({
      engine: 'webkit',
      executablePath: process.env.BRIMP_WEBKIT_EXECUTABLE,
      headless: false,
    });
    try {
      const page = await session.newPage();
      assert.equal(await page.evaluate('6 * 7'), 42);
      await page.close();
    } finally {
      await session.close();
    }
  },
);

for (const engine of ['rust', 'webkit', 'webkit-wpe']) {
  const executable =
    engine === 'webkit-wpe'
      ? process.env.BRIMP_WEBKIT_WPE_EXECUTABLE
      : process.env.BRIMP_WEBKIT_EXECUTABLE;
  test(
    `${engine}: shared navigation, value, input and cancellation contract`,
    {
      skip: engine !== 'rust' && !executable,
    },
    async () => {
      const body = Buffer.from(
        '<meta charset=windows-1252><title>caf\xe9</title><input id=field style="width:150px;height:30px"><button id=go style="width:100px;height:40px">Go</button><script>document.querySelector("#go").onclick = e => window.clicked = e.isTrusted;</script>',
        'latin1',
      );
      const server = createServer((request, response) => {
        response.writeHead(201, { 'Content-Type': 'text/html; charset=windows-1252' });
        response.end(body);
      }).listen(0, '127.0.0.1');
      await once(server, 'listening');
      let session;
      try {
        session = await createSession({
          engine,
          plugins: [],
          timeout: 15000,
          executablePath: engine !== 'rust' ? executable : undefined,
        });
        const page = await session.newPage();
        await page.get(`http://127.0.0.1:${server.address().port}/`);
        assert.equal(page.statusCode, 201);
        assert.deepEqual(page.content, body);
        assert.equal(await page.evaluate('document.title'), 'caf\xe9');
        await page.locator('#field').fill('hello');
        assert.equal(await page.evaluate('document.querySelector("#field").value'), 'hello');
        await page.locator('#go').click();
        assert.equal(await page.evaluate('clicked'), true);
        await page.mouse.move(40, 100);
        await page.evaluate(`
          globalThis.moves = [];
          addEventListener('mousemove', event => {
            const sample = [event.clientX, event.clientY, event.isTrusted];
            if (JSON.stringify(moves.at(-1)) !== JSON.stringify(sample)) moves.push(sample);
          });
        `);
        await page.mouse.move(100, 100, { steps: 3 });
        assert.deepEqual(await page.evaluate('moves'), [
          [60, 100, true],
          [80, 100, true],
          [100, 100, true],
        ]);
        assert.equal(await page.evaluate('navigator.webdriver'), false);
        if (engine === 'webkit' && process.platform === 'darwin') {
          assert.equal(await page.evaluate('outerHeight > innerHeight'), true);
          assert.equal(await page.evaluate('document.visibilityState'), 'visible');
        }
        const handle = await page.evaluateHandle('({answer:42})');
        assert.deepEqual(await handle.jsonValue(), { answer: 42 });
        await handle.dispose();
        await assert.rejects(handle.jsonValue(), /stale/i);
        await assert.rejects(page.waitForSelector('#missing', { timeout: 50 }), Timeout);
        const abort = new AbortController();
        const pending = assert.rejects(
          page.waitForFunction('false', { signal: abort.signal, timeout: 0 }),
          /cancelled/,
        );
        setTimeout(() => abort.abort(), 50);
        await pending;
        assert.equal(await page.evaluate('6 * 7'), 42);
        assert.deepEqual(
          await page.evaluate(
            'Object.getOwnPropertyNames(window).filter(k => k.startsWith("__brimp"))',
          ),
          [],
        );
      } finally {
        await session?.close();
        server.closeAllConnections();
        await new Promise((resolve) => server.close(resolve));
      }
    },
  );
}
