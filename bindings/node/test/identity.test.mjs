import test from 'node:test';
import assert from 'node:assert/strict';
import { createSession } from '../index.js';

test('identity overrides accept browser identities and reject unsafe header values', async () => {
  const session = await createSession();
  try {
    const page = await session.newPage();
    await page.setIdentity({ languages: ['fr-FR', 'fr'], platform: 'Win32' });
    assert.deepEqual(
      await page.evaluate('[navigator.language, navigator.languages, navigator.platform]'),
      ['fr-FR', ['fr-FR', 'fr'], 'Win32'],
    );
    await page.setIdentity({ userAgent: 'Mozilla/5.0 (X11) Firefox/1' });
    assert.equal(await page.evaluate('navigator.userAgent'), 'Mozilla/5.0 (X11) Firefox/1');
    await assert.rejects(page.setIdentity({ userAgent: 'bad\r\nheader' }));
  } finally {
    await session.close();
  }
});

test('impersonate presets require a matching identity family', async () => {
  const agent =
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 ' +
    '(KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36';
  const session = await createSession({
    impersonate: 'chrome150',
    identity: { userAgent: agent },
    plugins: [],
  });
  try {
    const page = await session.newPage();
    await assert.rejects(
      page.get('http://127.0.0.1:9/', { impersonate: 'safari270' }),
      /does not match user agent/,
    );
  } finally {
    await session.close();
  }
  await assert.rejects(createSession({ impersonate: 'chrome150', plugins: [] }), /user agent/);
});
