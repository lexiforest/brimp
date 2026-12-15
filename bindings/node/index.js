import { encode, decode, referenceValue } from './values.js';
export { HostFunction } from './values.js';
import { Readable } from 'node:stream';
import { Locator, Frame } from './automation.js';
export { Locator, Frame } from './automation.js';
import { callbackContext, configurePlugins, browserPlugins } from './plugins.js';
export {
  Plugin,
  HostContext,
  browserPlugins,
  pluginCatalog,
  hostStoragePlugin,
  canvasPlugin,
  environmentPlugin,
  permissionsPlugin,
  devicesPlugin,
  mediaPlugin,
  workersPlugin,
  trustedTypesPlugin,
  extractionPlugin,
  graphicsPlugin,
  audioPlugin,
  rtcPlugin,
} from './plugins.js';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const platformPackages = {
  'darwin arm64': '@brimp/brimp-darwin-arm64',
  'linux x64': '@brimp/brimp-linux-x64-gnu',
  'linux arm64': '@brimp/brimp-linux-arm64-gnu',
  'win32 x64': '@brimp/brimp-win32-x64',
};
function loadNative() {
  const platformPackage = platformPackages[`${process.platform} ${process.arch}`];
  if (platformPackage) {
    try {
      return require(platformPackage);
    } catch (error) {
      if (error.code !== 'MODULE_NOT_FOUND') throw error;
    }
  }
  try {
    return require('./brimp.node');
  } catch (error) {
    if (error.code !== 'MODULE_NOT_FOUND') throw error;
    throw new Error(`@brimp/brimp has no native build for ${process.platform}-${process.arch}`);
  }
}
const native = loadNative();
const eventNames = {
  requestFinished: 'request_finished',
  requestFailed: 'request_failed',
  webSocket: 'websocket',
  eventSource: 'eventsource',
};
const publicEventNames = Object.fromEntries(
  Object.entries(eventNames).map(([publicName, nativeName]) => [nativeName, publicName]),
);
function eventRecord(wire) {
  const raw = JSON.parse(wire);
  const value = Object.fromEntries(
    Object.entries(raw).map(([key, value]) => [
      key.replace(/_([a-z])/g, (_, char) => char.toUpperCase()),
      value,
    ]),
  );
  value.event = publicEventNames[value.event] ?? value.event;
  if (value.event === 'request' && value.request.body != null)
    value.request.body = Buffer.from(value.request.body);
  if (value.event === 'webSocket') value.data = Buffer.from(value.data);
  return value;
}
const requestRecord = (record) => ({
  ...record,
  body: record.body == null ? null : Buffer.from(record.body),
});
const pairs = (headers) => (Array.isArray(headers) ? headers : Object.entries(headers ?? {}));

export class RuntimeError extends Error {
  constructor(message, code = 'internal') {
    super(message);
    this.name = this.constructor.name;
    this.code = code;
  }
}
export class JavaScriptError extends RuntimeError {}
export class StaleHandle extends RuntimeError {}
export class Closed extends RuntimeError {}
export class Timeout extends RuntimeError {}
export class Reentry extends RuntimeError {}
export class HTTPError extends RuntimeError {
  constructor(page) {
    super(`HTTP ${page.statusCode} ${page.reason} for url: ${page.url}`, 'http_status');
    this.page = page;
    this.statusCode = page.statusCode;
    this.url = page.url;
  }
}
function nativeError(error) {
  const code = error.message.split(':', 1)[0];
  const Type =
    {
      javascript: JavaScriptError,
      stale_handle: StaleHandle,
      closed: Closed,
      timeout: Timeout,
      reentry: Reentry,
    }[code] ?? RuntimeError;
  return new Type(error.message, code);
}
async function invoke(operation, pageId) {
  if (pageId !== undefined && callbackContext.getStore()?.pageId === pageId)
    throw new Reentry('callback cannot reenter the same page', 'reentry');
  try {
    return await operation();
  } catch (error) {
    throw nativeError(error);
  }
}
function authHeaders(headers, auth) {
  let entries = pairs(headers);
  if (auth)
    entries = [
      ...entries.filter(([k]) => k.toLowerCase() !== 'authorization'),
      ['Authorization', 'Basic ' + Buffer.from(`${auth[0]}:${auth[1]}`).toString('base64')],
    ];
  return entries;
}
class Requests {
  get(url, options) {
    return this.request('GET', url, options);
  }
  post(url, options) {
    return this.request('POST', url, options);
  }
  put(url, options) {
    return this.request('PUT', url, options);
  }
  patch(url, options) {
    return this.request('PATCH', url, options);
  }
  delete(url, options) {
    return this.request('DELETE', url, options);
  }
  head(url, options) {
    return this.request('HEAD', url, options);
  }
  options(url, options) {
    return this.request('OPTIONS', url, options);
  }
}
export async function createSession({
  headers,
  timeout = 30000,
  proxy,
  auth,
  plugins,
  identity = {},
  profile = null,
  clock = {},
  diagnostics = null,
  storagePath = null,
  engine = 'rust',
  executablePath,
  impersonate,
  headless,
} = {}) {
  const token = {};
  const { descriptors, dispatch, dispose } = await configurePlugins(
    plugins ?? (engine === 'rust' ? browserPlugins() : []),
    token,
  );
  try {
    if (['webkit', 'webkit-wpe'].includes(engine) && executablePath == null) {
      let enginePackage;
      try {
        enginePackage = require('@brimp/webkit');
      } catch (cause) {
        if (cause.code !== 'MODULE_NOT_FOUND') throw cause;
        throw new Error(
          'The required @brimp/webkit dependency is missing; reinstall @brimp/brimp with dependencies',
          { cause },
        );
      }
      executablePath = enginePackage.executablePath(engine);
    }
    return new Session(
      await invoke(() =>
        native.createNativeSession(
          authHeaders(headers, auth),
          timeout,
          proxy,
          descriptors,
          dispatch,
          identity,
          profile,
          clock,
          diagnostics,
          storagePath,
          engine,
          executablePath,
          impersonate == null || impersonate === '' ? null : String(impersonate),
          headless,
        ),
      ),
      token,
      dispose,
      timeout,
    );
  } catch (error) {
    await dispose();
    throw error;
  }
}
export class Session extends Requests {
  constructor(inner, token, dispose, timeout) {
    super();
    this._inner = inner;
    this._pluginToken = token;
    this._disposePlugins = dispose;
    this._timeout = timeout;
    this._pages = new Set();
  }
  _checkCallback() {
    if (callbackContext.getStore()?.session === this._pluginToken)
      throw new Reentry(
        'cannot create pages or close the session from its host callback',
        'reentry',
      );
  }
  async newPage() {
    this._checkCallback();
    return this._wrapPage(await invoke(() => this._inner.newPage()));
  }
  _wrapPage(inner) {
    for (const page of this._pages) if (page._pageId === inner.id) return page;
    const page = new Page(inner, this);
    this._pages.add(page);
    return page;
  }
  get pages() {
    return this._inner.pages().map((inner) => this._wrapPage(inner));
  }
  async request(method, url, options) {
    const page = await this.newPage();
    try {
      return await page.request(method, url, options);
    } catch (error) {
      await page.close();
      throw error;
    }
  }
  setCookie(url, name, value) {
    this._inner.setCookie(url, name, value);
  }
  get cookies() {
    return this._inner.cookies().map(({ host_only, http_only, same_site, ...cookie }) => ({
      ...cookie,
      hostOnly: host_only,
      httpOnly: http_only,
      sameSite: same_site,
    }));
  }
  clearCookies() {
    this._inner.clearCookies();
  }
  async close() {
    this._checkCallback();
    for (const page of this._pages) page._notifyClosed();
    this._pages.clear();
    try {
      await invoke(() => this._inner.close());
    } finally {
      await this._disposePlugins();
    }
  }
}
const BUTTONS = ['left', 'right', 'middle'];

/** Pointer input at viewport coordinates: `page.mouse.move/down/up/click/wheel`. */
export class Mouse {
  constructor(page) {
    this._page = page;
    this._x = 0;
    this._y = 0;
  }

  get position() {
    return [this._x, this._y];
  }

  async move(x, y, { steps = 1 } = {}) {
    if (steps < 1) throw new RangeError('steps must be at least 1');
    await invoke(() => this._page._inner.mouseMove(x, y, steps), this._page._pageId);
    this._x = x;
    this._y = y;
    return this;
  }

  async down({ button = 'left', clickCount = 1, modifiers = 0 } = {}) {
    if (!BUTTONS.includes(button)) throw new RangeError(`unsupported button: ${button}`);
    await invoke(
      () => this._page._inner.mouseDown(this._x, this._y, button, clickCount, modifiers),
      this._page._pageId,
    );
    return this;
  }

  async up({ button = 'left', clickCount = 1, modifiers = 0 } = {}) {
    if (!BUTTONS.includes(button)) throw new RangeError(`unsupported button: ${button}`);
    await invoke(
      () => this._page._inner.mouseUp(this._x, this._y, button, clickCount, modifiers),
      this._page._pageId,
    );
    return this;
  }

  async click(x, y, { button = 'left', clickCount = 1, modifiers = 0, delay = 0 } = {}) {
    if (!BUTTONS.includes(button)) throw new RangeError(`unsupported button: ${button}`);
    if (x !== undefined || y !== undefined) {
      if (x === undefined || y === undefined) throw new TypeError('click requires both x and y');
      await this.move(x, y);
    }
    await invoke(
      () => this._page._inner.mouseDown(this._x, this._y, button, clickCount, modifiers),
      this._page._pageId,
    );
    if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay));
    await invoke(
      () => this._page._inner.mouseUp(this._x, this._y, button, clickCount, modifiers),
      this._page._pageId,
    );
    return this;
  }

  async wheel(deltaX, deltaY, { x, y } = {}) {
    if (x !== undefined || y !== undefined) {
      if (x === undefined || y === undefined) throw new TypeError('wheel requires both x and y');
      await this.move(x, y);
    }
    await invoke(
      () => this._page._inner.mouseWheel(this._x, this._y, deltaX, deltaY),
      this._page._pageId,
    );
    return this;
  }
}

export class Page extends Requests {
  #response = null;

  #httpResponse() {
    if (this.#response === null)
      throw new RuntimeError('page has no HTTP response', 'invalid_input');
    return this.#response;
  }

  advanceTime(milliseconds, { maxTasks = 10000 } = {}) {
    return invoke(() => this._inner.advanceTime(milliseconds, maxTasks), this._pageId);
  }
  runPendingTasks({ maxTasks = 10000 } = {}) {
    return invoke(() => this._inner.runPendingTasks(maxTasks), this._pageId);
  }
  profileContract() {
    return invoke(() => this._inner.profileContract(), this._pageId);
  }
  shapeManifest() {
    return invoke(() => this._inner.shapeManifest(), this._pageId);
  }
  profileReport() {
    return invoke(() => this._inner.profileReport(), this._pageId);
  }
  takeDiagnostics() {
    return invoke(() => this._inner.takeDiagnostics(), this._pageId);
  }
  peekDiagnostics() {
    return invoke(() => this._inner.peekDiagnostics(), this._pageId);
  }
  summarizeDiagnostics() {
    return invoke(() => this._inner.summarizeDiagnostics(), this._pageId);
  }

  constructor(inner, session) {
    super();
    this._inner = inner;
    this._session = session;
    this._pageId = inner.id;
    this._subscriptions = new Set();
    this._routes = new Set();
    this._expectations = new Set();
    this._closed = false;
    this._closeListener = this.on('close', () => this._notifyClosed());
  }
  _notifyClosed() {
    this._closed = true;
    this._session._pages.delete(this);
    for (const reject of this._expectations)
      reject(new Closed('page closed while waiting for event', 'closed'));
  }
  locator(selector) {
    return new Locator(this, [selector]);
  }
  currentUrl() {
    return invoke(() => this._inner.currentUrl(), this._pageId);
  }
  async waitForPopup(options) {
    const record = await this.waitForEvent('popup', options);
    return this._session._wrapPage(this._session._inner.page(String(record.pageId)));
  }
  frameLocator(selector) {
    return new Frame(this, [selector]);
  }
  frames() {
    return new Frame(this, []).frames();
  }
  async _cancellable(operation, { signal } = {}) {
    const token = new native.NativeCancellation();
    const abort = () => token.cancel();
    signal?.addEventListener('abort', abort, { once: true });
    if (signal?.aborted) abort();
    try {
      return await invoke(() => operation(token), this._pageId);
    } finally {
      signal?.removeEventListener('abort', abort);
    }
  }
  async _automate(command, options = {}) {
    return decode(
      JSON.parse(
        await this._cancellable(
          (token) => this._inner.automate(command, options.timeout, token),
          options,
        ),
      ),
    );
  }
  waitForSelector(selector, options) {
    return this.locator(selector).waitFor(options);
  }
  waitForFunction(source, options) {
    return new Frame(this, []).waitForFunction(source, options);
  }
  waitForLoadState(state = 'load', options) {
    return new Frame(this, []).waitForLoadState(state, options);
  }
  waitForNetworkIdle({ quiet = 500, ...options } = {}) {
    return this._cancellable(
      (token) => this._inner.waitForNetworkIdle(quiet, options.timeout, token),
      options,
    );
  }
  waitForEvent(event, { predicate, timeout = this._session._timeout, signal } = {}) {
    this._checkCallback();
    if (this._closed) return Promise.reject(new Closed('page is closed', 'closed'));
    if (!Number.isFinite(timeout) || timeout < 0)
      throw new TypeError('timeout must be finite and nonnegative');
    return new Promise((resolve, reject) => {
      let remove = () => {};
      let timer;
      const finish = (error, value) => {
        remove();
        clearTimeout(timer);
        signal?.removeEventListener('abort', abort);
        this._expectations.delete(closed);
        if (error) reject(error);
        else resolve(value);
      };
      const closed = (error) => finish(error);
      const abort = () => finish(new RuntimeError('event wait cancelled', 'cancelled'));
      this._expectations.add(closed);
      try {
        remove = this.on(event, (record) => {
          try {
            if (!predicate || predicate(record)) finish(null, record);
          } catch (error) {
            finish(error);
          }
        });
      } catch (error) {
        finish(error);
        return;
      }
      if (timeout)
        timer = setTimeout(() => finish(new Timeout('event wait timed out', 'timeout')), timeout);
      signal?.addEventListener('abort', abort, { once: true });
      if (signal?.aborted) abort();
    });
  }
  waitForResponse(url, options = {}) {
    return this.waitForEvent('response', {
      ...options,
      predicate: (record) => record.response.url === url,
    });
  }
  waitForNavigation({ waitUntil = 'load', ...options } = {}) {
    if (!['load', 'domcontentloaded'].includes(waitUntil))
      throw new TypeError('waitUntil must be load or domcontentloaded');
    const name = waitUntil === 'load' ? 'load' : 'dom_content_loaded';
    return this.waitForEvent('lifecycle', {
      ...options,
      predicate: (record) => record.name === name,
    });
  }
  _checkCallback() {
    if (callbackContext.getStore()?.pageId === this._pageId)
      throw new Reentry('callback cannot reenter the same page', 'reentry');
  }
  on(event, handler) {
    this._checkCallback();
    const subscription = this._inner.on(eventNames[event] ?? event, (wire) => {
      callbackContext.run(
        { pageId: this._pageId, session: this._session._pluginToken },
        async () => {
          try {
            await handler(eventRecord(wire));
          } catch (error) {
            process.emitWarning(String(error));
          }
        },
      );
    });
    this._subscriptions.add(subscription);
    return () => {
      subscription.unsubscribe();
      this._subscriptions.delete(subscription);
    };
  }
  route(pattern, handler, { stage = 'request' } = {}) {
    this._checkCallback();
    const registration = this._inner.route(pattern, stage, (inner) => {
      if (!inner.pending) return;
      callbackContext.run(
        { pageId: this._pageId, session: this._session._pluginToken },
        async () => {
          try {
            await handler(new Route(inner));
          } catch (error) {
            if (inner.pending) inner.fail(String(error));
          } finally {
            if (inner.pending) inner.fail('route handler returned without completing the route');
          }
        },
      );
    });
    this._routes.add(registration);
    return () => {
      registration.remove();
      this._routes.delete(registration);
    };
  }
  setIdentity(identity) {
    return invoke(() => this._inner.setIdentity(identity), this._pageId);
  }
  configureNetwork({
    offline = false,
    latency = 0,
    bypassCache = false,
    maxRetainedBytes = 32 * 1024 * 1024,
    maxRetainedBodyBytes = 8 * 1024 * 1024,
    bufferedDownloadBytesPerSecond,
  } = {}) {
    return invoke(
      () =>
        this._inner.configureNetwork(
          offline,
          latency,
          bypassCache,
          maxRetainedBytes,
          maxRetainedBodyBytes,
          bufferedDownloadBytesPerSecond,
        ),
      this._pageId,
    );
  }
  setExtraHeaders(headers) {
    this._checkCallback();
    this._inner.setExtraHeaders(pairs(headers));
  }
  clearCache() {
    this._checkCallback();
    this._inner.clearCache();
  }
  responseBody(requestId) {
    this._checkCallback();
    return this._inner.responseBody(requestId);
  }
  async stream(
    method,
    url,
    {
      headers,
      body,
      timeout,
      allowRedirects = true,
      maxRedirects = 20,
      auth,
      signal,
      impersonate,
    } = {},
  ) {
    const token = new native.NativeCancellation();
    let inner;
    const abort = () => {
      token.cancel();
      inner?.cancel();
    };
    signal?.addEventListener('abort', abort, { once: true });
    if (signal?.aborted) abort();
    try {
      inner = await invoke(
        () =>
          this._inner.stream(
            method,
            url,
            authHeaders(headers, auth),
            body == null ? undefined : Buffer.from(body),
            timeout,
            allowRedirects,
            maxRedirects,
            token,
            impersonate == null || impersonate === '' ? null : String(impersonate),
          ),
        this._pageId,
      );
      const page = this;
      const readable = Readable.from(
        (async function* () {
          try {
            for (;;) {
              const chunk = await invoke(() => inner.nextChunk(), page._pageId);
              if (chunk == null) break;
              yield chunk;
            }
          } finally {
            inner.cancel();
            signal?.removeEventListener('abort', abort);
          }
        })(),
        { objectMode: false, highWaterMark: 64 * 1024 },
      );
      readable.once('close', () => {
        inner.cancel();
        signal?.removeEventListener('abort', abort);
      });
      return {
        ...inner.metadata,
        body: readable,
        cancel() {
          inner.cancel();
          readable.destroy();
        },
      };
    } catch (error) {
      signal?.removeEventListener('abort', abort);
      throw error;
    }
  }
  async request(
    method,
    url,
    {
      headers,
      body,
      timeout,
      allowRedirects = true,
      maxRedirects = 20,
      auth,
      signal,
      waitUntil,
      impersonate,
    } = {},
  ) {
    const token = new native.NativeCancellation();
    const abort = () => token.cancel();
    signal?.addEventListener('abort', abort, { once: true });
    if (signal?.aborted) token.cancel();
    try {
      const result = await invoke(
        () =>
          this._inner.request(
            method,
            url,
            authHeaders(headers, auth),
            body == null ? undefined : Buffer.from(body),
            timeout,
            allowRedirects,
            maxRedirects,
            token,
            waitUntil,
            impersonate == null || impersonate === '' ? null : String(impersonate),
          ),
        this._pageId,
      );
      this.#response = new ResponseSnapshot(result);
      return this;
    } finally {
      signal?.removeEventListener('abort', abort);
    }
  }
  get statusCode() {
    return this.#httpResponse().statusCode;
  }
  get reason() {
    return this.#httpResponse().reason;
  }
  get content() {
    return this.#httpResponse().content;
  }
  get text() {
    return this.#httpResponse().text;
  }
  get url() {
    return this.#httpResponse().url;
  }
  get headers() {
    return this.#httpResponse().headers;
  }
  get cookies() {
    return this.#httpResponse().cookies;
  }
  get history() {
    return this.#httpResponse().history;
  }
  get requestInfo() {
    return this.#httpResponse().request;
  }
  get elapsed() {
    return this.#httpResponse().elapsed;
  }
  get httpVersion() {
    return this.#httpResponse().httpVersion;
  }
  get downloadedBytes() {
    return this.#httpResponse().downloadedBytes;
  }
  get uploadedBytes() {
    return this.#httpResponse().uploadedBytes;
  }
  get headerBytes() {
    return this.#httpResponse().headerBytes;
  }
  json() {
    return this.#httpResponse().json();
  }
  raiseForStatus() {
    if (this.statusCode >= 400 && this.statusCode < 600) throw new HTTPError(this);
  }
  async evaluate(source, options) {
    return this._automate({ op: 'evaluate', source }, options);
  }
  async evaluateHandle(source) {
    return new JSHandle(
      await invoke(() => this._inner.evaluateHandle(source), this._pageId),
      this._pageId,
    );
  }
  async querySelector(selector) {
    const inner = await invoke(() => this._inner.querySelector(selector), this._pageId);
    return inner == null ? null : new ElementHandle(inner, this._pageId);
  }
  async querySelectorAll(selector) {
    return (await invoke(() => this._inner.querySelectorAll(selector), this._pageId)).map(
      (inner) => new ElementHandle(inner, this._pageId),
    );
  }
  addInitScript(source) {
    return invoke(() => this._inner.addInitScript(source), this._pageId);
  }
  get mouse() {
    return (this._mouse ??= new Mouse(this));
  }
  click(selector) {
    return invoke(() => this._inner.click(selector), this._pageId);
  }
  hover(selector) {
    return invoke(() => this._inner.hover(selector), this._pageId);
  }
  tap(selector) {
    return invoke(() => this._inner.tap(selector), this._pageId);
  }
  focus(selector) {
    return invoke(() => this._inner.focus(selector), this._pageId);
  }
  typeText(selector, text) {
    return invoke(() => this._inner.typeText(selector, text), this._pageId);
  }
  fill(selector, text) {
    return invoke(() => this._inner.fill(selector, text), this._pageId);
  }
  press(selector, key, { modifiers = 0 } = {}) {
    return invoke(() => this._inner.press(selector, key, modifiers), this._pageId);
  }
  dragTo(source, destination) {
    return invoke(() => this._inner.dragTo(source, destination), this._pageId);
  }
  setInputFiles(selector, files) {
    return invoke(() => this._inner.setInputFiles(selector, fileRecords(files)), this._pageId);
  }
  extract(options = {}) {
    return invoke(() => this._inner.extract(options), this._pageId);
  }
  html() {
    return invoke(() => this._inner.html(), this._pageId);
  }
  async loadHtml(html, url = 'about:blank') {
    const result = await invoke(() => this._inner.loadHtml(html, url), this._pageId);
    this.#response = null;
    return result;
  }
  close() {
    this._notifyClosed();
    this._session._pages.delete(this);
    return invoke(() => this._inner.close(), this._pageId);
  }
}
class ResponseSnapshot {
  constructor({ metadata, content }) {
    this.statusCode = metadata.status_code;
    this.reason = metadata.reason;
    this.url = metadata.url;
    this.headers = metadata.headers;
    this.history = metadata.history.map(({ status_code, request, ...hop }) => ({
      ...hop,
      statusCode: status_code,
      request: requestRecord(request),
    }));
    this.request = requestRecord(metadata.request);
    this.cookies = metadata.cookies;
    this.elapsed = metadata.elapsed.secs * 1000 + metadata.elapsed.nanos / 1e6;
    this.httpVersion = metadata.http_version;
    this.downloadedBytes = metadata.downloaded_bytes;
    this.uploadedBytes = metadata.uploaded_bytes;
    this.headerBytes = metadata.header_bytes;
    this.content = content;
  }
  get text() {
    return this.content.toString('utf8');
  }
  json() {
    return JSON.parse(this.text);
  }
}
export class JSHandle {
  constructor(inner, pageId) {
    this._inner = inner;
    this._pageId = pageId;
  }
  [referenceValue]() {
    try {
      return JSON.parse(this._inner.reference());
    } catch (error) {
      throw nativeError(error);
    }
  }
  _fromReference(token) {
    return new JSHandle(this._inner.bindReference(JSON.stringify(token)), this._pageId);
  }
  async _command(command) {
    command.callback = callbackContext.getStore()?.pageId === this._pageId;
    return decode(
      JSON.parse(await invoke(() => this._inner.command(JSON.stringify(command)))),
      (token) => this._fromReference(token),
    );
  }
  value() {
    return this._command({ op: 'value' });
  }
  async jsonValue() {
    return JSON.parse(await this._command({ op: 'json' }));
  }
  async call(source, ...args) {
    return this._command({
      op: 'call',
      source,
      args: args.map((arg) => encode(arg)),
      handle: true,
    });
  }
  async invoke(args = [], { thisArg } = {}) {
    return this._command({
      op: 'invoke',
      args: args.map((arg) => encode(arg)),
      receiver: encode(thisArg),
      handle: true,
    });
  }
  property(name) {
    return this._command({ op: 'property', name, handle: true });
  }
  async setProperty(name, value) {
    return this._command({ op: 'set', name, args: [encode(value)] });
  }
  deleteProperty(name) {
    return this._command({ op: 'delete', name });
  }
  propertyNames() {
    return this._command({ op: 'names' });
  }
  dispose() {
    return invoke(() => this._inner.dispose());
  }
}
const fileRecords = (files) =>
  files.map(({ name, content, mimeType = '', lastModified = 0 }) => ({
    name,
    bytes: [...content],
    mimeType,
    lastModified,
  }));
export class ElementHandle extends JSHandle {
  focus() {
    return invoke(() => this._inner.focus(), this._pageId);
  }
  click() {
    return invoke(() => this._inner.click(), this._pageId);
  }
  setInputFiles(files) {
    return invoke(() => this._inner.setInputFiles(fileRecords(files)), this._pageId);
  }
  async _value(source, ...args) {
    const handle = await this.call(source, ...args);
    try {
      return await handle.jsonValue();
    } finally {
      await handle.dispose();
    }
  }
  getAttribute(name) {
    return this._value('(node, name) => node.getAttribute(name)', name);
  }
  setAttribute(name, value) {
    return this._value(
      '(node, name, value) => { node.setAttribute(name, value); return null; }',
      name,
      value,
    );
  }
  textContent() {
    return this._value('node => node.textContent');
  }
  boundingBox() {
    return this._value(
      'node => { if (node.getClientRects().length === 0) return null; const box = node.getBoundingClientRect(); return { x: box.x, y: box.y, width: box.width, height: box.height }; }',
    );
  }
  html() {
    return this._value('node => node.outerHTML');
  }
  setTextContent(text) {
    return this._value('(node, text) => { node.textContent = text; return null; }', text);
  }
  remove() {
    return this._value('node => { node.remove(); return null; }');
  }
  async querySelector(selector) {
    const inner = await invoke(() => this._inner.querySelector(selector), this._pageId);
    return inner == null ? null : new ElementHandle(inner, this._pageId);
  }
  async querySelectorAll(selector) {
    return (await invoke(() => this._inner.querySelectorAll(selector), this._pageId)).map(
      (inner) => new ElementHandle(inner, this._pageId),
    );
  }
}

export class Route {
  constructor(inner) {
    this._inner = inner;
    Object.assign(this, inner.info);
    this.request = {
      ...this.request,
      body: this.request.body == null ? null : Buffer.from(this.request.body),
    };
  }
  get pending() {
    return this._inner.pending;
  }
  body() {
    return this._inner.body();
  }
  continueRequest({ headers, body, ...overrides } = {}) {
    this._inner.continueRequest({
      ...overrides,
      ...(headers === undefined ? {} : { headers: pairs(headers) }),
      ...(body === undefined ? {} : { body: [...Buffer.from(body)] }),
    });
  }
  fulfill({ status = 200, headers, body = Buffer.alloc(0) } = {}) {
    this._inner.fulfill(status, pairs(headers), Buffer.from(body));
  }
  fail(message = 'request aborted by route') {
    this._inner.fail(message);
  }
  authenticate(username, password) {
    this._inner.authenticate(username, password);
  }
}
