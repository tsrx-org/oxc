import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { PassThrough } from "node:stream";
import test from "node:test";
import { applyTextEdits, LspClient, pathToFileUri } from "./lsp-client.mjs";
import {
  createOxlintLspMultiplexer,
  isProviderDocumentMessage,
  providerLspSessions,
  readLspMessages,
  registrationRequest,
  runOxlintLspMultiplexer,
  writeLspMessage,
} from "../../packages/toolchain/dist/oxlint-lsp-multiplexer.js";

const repositoryRoot = resolve(import.meta.dirname, "../..");
const toolchainRoot = join(repositoryRoot, "packages/toolchain");

class FakeChild extends EventEmitter {
  constructor() {
    super();
    this.stdin = new PassThrough();
    this.stdout = new PassThrough();
    this.stderr = new PassThrough();
    this.messages = [];
    readLspMessages(this.stdin, (message) => this.messages.push(message));
  }
}

function providerEndpoint(id, extensions, starts) {
  return {
    id,
    extensions,
    start() {
      const child = new FakeChild();
      starts.push({ id, child });
      return child;
    },
  };
}

async function waitFor(read, predicate, label, timeout = 2000) {
  const started = Date.now();
  for (;;) {
    const value = read();
    const match = value.find(predicate);
    if (match !== undefined) return match;
    if (Date.now() - started >= timeout) {
      throw new Error(`Timed out waiting for ${label}: ${JSON.stringify(value)}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

function harness(providers) {
  const clientInput = new PassThrough();
  const clientOutput = new PassThrough();
  const clientError = new PassThrough();
  const canonical = new FakeChild();
  const clientMessages = [];
  let errors = "";
  readLspMessages(clientOutput, (message) => clientMessages.push(message));
  clientError.setEncoding("utf8");
  clientError.on("data", (chunk) => (errors += chunk));
  const multiplexer = createOxlintLspMultiplexer({
    clientInput,
    clientOutput,
    clientError,
    canonical,
    providers,
  });
  return {
    multiplexer,
    canonical,
    clientMessages,
    clientInput,
    errors: () => errors,
    sendClient: (message) => writeLspMessage(clientInput, message),
    sendCanonical: (message) => writeLspMessage(canonical.stdout, message),
    close() {
      multiplexer.dispose();
      canonical.emit("close", 0, null);
      clientInput.end();
    },
  };
}

test("document routing follows the discovered extensions, not a fixed language", () => {
  const extensions = [".tsrx", ".demo"];
  assert.equal(
    isProviderDocumentMessage(
      {
        method: "textDocument/didOpen",
        params: { textDocument: { uri: "file:///tmp/View.TSRX" } },
      },
      extensions,
    ),
    true,
  );
  assert.equal(
    isProviderDocumentMessage(
      {
        method: "textDocument/formatting",
        params: { textDocument: { uri: "file:///tmp/a%20b/Widget.demo" } },
      },
      { ".demo": {} },
    ),
    true,
  );
  for (const uri of [
    "file:///tmp/View.tsx",
    "file:///tmp/main.ts",
    "file:///tmp/app.js",
    "file:///tmp/data.json",
  ]) {
    assert.equal(
      isProviderDocumentMessage(
        { method: "textDocument/didOpen", params: { textDocument: { uri } } },
        extensions,
      ),
      false,
      `${uri} must stay on canonical Oxlint`,
    );
  }
  assert.equal(
    isProviderDocumentMessage(
      { method: "workspace/executeCommand", params: { uri: "file:///tmp/View.tsrx" } },
      extensions,
    ),
    false,
  );
  assert.equal(isProviderDocumentMessage({ method: "textDocument/didOpen" }, extensions), false);
  assert.equal(
    isProviderDocumentMessage(
      { method: "textDocument/didOpen", params: { textDocument: { uri: "file:///a/View.tsrx" } } },
      [],
    ),
    false,
  );
});

test("the document selector is derived from the discovered extensions", () => {
  assert.deepEqual(
    registrationRequest([".tsrx", ".demo"]).params.registrations[0].registerOptions
      .documentSelector,
    [
      { scheme: "file", pattern: "**/*.demo" },
      { scheme: "file", pattern: "**/*.tsrx" },
    ],
  );
});

test("an empty index leaves the session a pure passthrough that spawns nothing", async () => {
  const harnessed = harness([]);
  const { sendClient, sendCanonical, canonical, clientMessages, multiplexer } = harnessed;

  sendClient({ jsonrpc: "2.0", id: 1, method: "initialize", params: { capabilities: {} } });
  await waitFor(() => canonical.messages, (message) => message.id === 1, "canonical initialize");
  sendCanonical({ jsonrpc: "2.0", id: 1, result: { serverInfo: { name: "oxlint" } } });
  await waitFor(() => clientMessages, (message) => message.id === 1, "initialize response");
  sendClient({ jsonrpc: "2.0", method: "initialized", params: {} });
  await waitFor(
    () => canonical.messages,
    (message) => message.method === "initialized",
    "canonical initialized",
  );
  sendClient({
    jsonrpc: "2.0",
    method: "textDocument/didOpen",
    params: { textDocument: { uri: "file:///w/View.tsrx", version: 1, text: "" } },
  });
  await waitFor(
    () => canonical.messages,
    (message) => message.method === "textDocument/didOpen",
    "unclaimed document stays canonical",
  );

  assert.deepEqual(multiplexer.extensions, []);
  assert.deepEqual(multiplexer.startedProviders(), []);
  assert.equal(
    clientMessages.some((message) => message.method === "client/registerCapability"),
    false,
  );
  assert.equal(harnessed.errors(), "");
  harnessed.close();
});

test("a provider server starts only at the first document it claims", async () => {
  const starts = [];
  const harnessed = harness([providerEndpoint("demo", [".demo"], starts)]);
  const { sendClient, sendCanonical, canonical, clientMessages, multiplexer } = harnessed;

  sendClient({ jsonrpc: "2.0", id: 1, method: "initialize", params: { capabilities: {} } });
  await waitFor(() => canonical.messages, (message) => message.id === 1, "canonical initialize");
  sendCanonical({ jsonrpc: "2.0", id: 1, result: {} });
  sendClient({ jsonrpc: "2.0", method: "initialized", params: {} });
  const registration = await waitFor(
    () => clientMessages,
    (message) => message.method === "client/registerCapability",
    "eager registration",
  );
  sendClient({ jsonrpc: "2.0", id: registration.id, result: null });

  // A whole ordinary session: nothing the provider claims is ever opened.
  for (const uri of ["file:///w/main.ts", "file:///w/App.tsx", "file:///w/util.js"]) {
    sendClient({
      jsonrpc: "2.0",
      method: "textDocument/didOpen",
      params: { textDocument: { uri, version: 1, text: "" } },
    });
  }
  sendClient({
    jsonrpc: "2.0",
    id: 2,
    method: "textDocument/formatting",
    params: { textDocument: { uri: "file:///w/main.ts" }, options: {} },
  });
  await waitFor(() => canonical.messages, (message) => message.id === 2, "canonical formatting");
  assert.deepEqual(starts, []);
  assert.deepEqual(multiplexer.startedProviders(), []);

  sendClient({
    jsonrpc: "2.0",
    method: "textDocument/didOpen",
    params: { textDocument: { uri: "file:///w/Widget.demo", version: 1, text: "" } },
  });
  await waitFor(() => starts, () => true, "lazy provider spawn");
  assert.deepEqual(
    starts.map(({ id }) => id),
    ["demo"],
  );
  const provider = starts[0].child;
  const initialize = await waitFor(
    () => provider.messages,
    (message) => message.method === "initialize",
    "provider initialize",
  );
  assert.equal(initialize.id, "$/oxc-tsrx/provider/demo/initialize");
  assert.equal(
    provider.messages.some((message) => message.method === "textDocument/didOpen"),
    false,
    "documents wait until the provider finished initializing",
  );

  writeLspMessage(provider.stdout, {
    jsonrpc: "2.0",
    id: "$/oxc-tsrx/provider/demo/initialize",
    result: {},
  });
  await waitFor(
    () => provider.messages,
    (message) => message.method === "initialized",
    "provider initialized",
  );
  const opened = await waitFor(
    () => provider.messages,
    (message) => message.method === "textDocument/didOpen",
    "queued document flushed",
  );
  assert.equal(opened.params.textDocument.uri, "file:///w/Widget.demo");
  assert.equal(
    canonical.messages.some(
      (message) => message.params?.textDocument?.uri === "file:///w/Widget.demo",
    ),
    false,
  );
  assert.equal(
    provider.messages.some((message) => message.params?.textDocument?.uri?.endsWith(".ts")),
    false,
  );
  assert.deepEqual(multiplexer.startedProviders(), ["demo"]);
  assert.equal(harnessed.errors(), "");

  multiplexer.dispose();
  canonical.emit("close", 0, null);
  provider.emit("close", 0, null);
  harnessed.clientInput.end();
});

test("the multiplexer isolates traffic and request IDs across two providers", async () => {
  const starts = [];
  const harnessed = harness([
    providerEndpoint("alpha", [".alpha"], starts),
    providerEndpoint("beta", [".beta"], starts),
  ]);
  const { sendClient, sendCanonical, canonical, clientMessages, multiplexer } = harnessed;
  const alphaUri = "file:///workspace/View.alpha";
  const betaUri = "file:///workspace/View.beta";
  const tsUri = "file:///workspace/main.ts";

  assert.deepEqual(multiplexer.extensions, [".alpha", ".beta"]);

  sendClient({
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: { rootUri: "file:///workspace", capabilities: {} },
  });
  assert.equal(
    (
      await waitFor(
        () => canonical.messages,
        (message) => message.method === "initialize",
        "canonical initialize",
      )
    ).id,
    1,
  );
  assert.deepEqual(starts, []);

  sendCanonical({ jsonrpc: "2.0", id: 1, result: { serverInfo: { name: "oxlint" } } });
  await waitFor(() => clientMessages, (message) => message.id === 1, "initialize response");
  sendClient({ jsonrpc: "2.0", method: "initialized", params: {} });
  await waitFor(
    () => canonical.messages,
    (message) => message.method === "initialized",
    "canonical initialized",
  );
  const registration = await waitFor(
    () => clientMessages,
    (message) => message.method === "client/registerCapability",
    "dynamic registrations",
  );
  assert.deepEqual(
    registration.params.registrations.map(({ method }) => method),
    [
      "textDocument/didOpen",
      "textDocument/didChange",
      "textDocument/didSave",
      "textDocument/didClose",
      "textDocument/formatting",
      "textDocument/codeAction",
    ],
  );
  assert.deepEqual(
    registration.params.registrations[0].registerOptions.documentSelector,
    [
      { scheme: "file", pattern: "**/*.alpha" },
      { scheme: "file", pattern: "**/*.beta" },
    ],
  );
  sendClient({ jsonrpc: "2.0", id: registration.id, result: null });

  sendClient({
    jsonrpc: "2.0",
    method: "textDocument/didOpen",
    params: { textDocument: { uri: tsUri, version: 1, text: "debugger;" } },
  });
  sendClient({
    jsonrpc: "2.0",
    method: "textDocument/didOpen",
    params: { textDocument: { uri: alphaUri, version: 1, text: "var count = 0;" } },
  });
  await waitFor(
    () => canonical.messages,
    (message) => message.method === "textDocument/didOpen",
    "ordinary didOpen",
  );
  await waitFor(() => starts, () => true, "alpha spawn");
  assert.deepEqual(
    starts.map(({ id }) => id),
    ["alpha"],
    "only the claiming provider starts",
  );
  const alpha = starts[0].child;
  writeLspMessage(alpha.stdout, {
    jsonrpc: "2.0",
    id: "$/oxc-tsrx/provider/alpha/initialize",
    result: {},
  });
  await waitFor(
    () => alpha.messages,
    (message) => message.method === "textDocument/didOpen",
    "alpha didOpen",
  );
  assert.equal(
    canonical.messages.some((message) => message.params?.textDocument?.uri === alphaUri),
    false,
  );
  assert.equal(
    alpha.messages.some((message) => message.params?.textDocument?.uri === tsUri),
    false,
  );

  sendClient({
    jsonrpc: "2.0",
    method: "workspace/didChangeConfiguration",
    params: { settings: {} },
  });
  await Promise.all([
    waitFor(
      () => canonical.messages,
      (message) => message.method === "workspace/didChangeConfiguration",
      "canonical configuration",
    ),
    waitFor(
      () => alpha.messages,
      (message) => message.method === "workspace/didChangeConfiguration",
      "alpha configuration",
    ),
  ]);

  sendClient({
    jsonrpc: "2.0",
    id: 2,
    method: "textDocument/formatting",
    params: { textDocument: { uri: alphaUri }, options: {} },
  });
  sendClient({
    jsonrpc: "2.0",
    id: 3,
    method: "textDocument/formatting",
    params: { textDocument: { uri: tsUri }, options: {} },
  });
  sendClient({
    jsonrpc: "2.0",
    id: 6,
    method: "textDocument/formatting",
    params: { textDocument: { uri: betaUri }, options: {} },
  });
  await waitFor(() => alpha.messages, (message) => message.id === 2, "alpha formatting");
  await waitFor(() => canonical.messages, (message) => message.id === 3, "canonical formatting");
  await waitFor(() => starts, ({ id }) => id === "beta", "beta spawn");
  const beta = starts.find(({ id }) => id === "beta").child;
  writeLspMessage(beta.stdout, {
    jsonrpc: "2.0",
    id: "$/oxc-tsrx/provider/beta/initialize",
    result: {},
  });
  await waitFor(() => beta.messages, (message) => message.id === 6, "beta formatting");
  assert.equal(canonical.messages.some((message) => message.id === 2), false);
  assert.equal(alpha.messages.some((message) => message.id === 3), false);
  assert.equal(alpha.messages.some((message) => message.id === 6), false);

  writeLspMessage(alpha.stdout, { jsonrpc: "2.0", id: 2, result: [{ newText: "formatted" }] });
  sendCanonical({ jsonrpc: "2.0", id: 3, result: [] });
  assert.deepEqual(
    (
      await waitFor(
        () => clientMessages,
        (message) => message.id === 2,
        "alpha formatting response",
      )
    ).result,
    [{ newText: "formatted" }],
  );
  await waitFor(() => clientMessages, (message) => message.id === 3, "canonical response");

  sendClient({
    jsonrpc: "2.0",
    id: 4,
    method: "textDocument/codeAction",
    params: { textDocument: { uri: alphaUri }, range: {}, context: {} },
  });
  await waitFor(() => alpha.messages, (message) => message.id === 4, "alpha code action");
  sendClient({ jsonrpc: "2.0", method: "$/cancelRequest", params: { id: 4 } });
  await waitFor(
    () => alpha.messages,
    (message) => message.method === "$/cancelRequest" && message.params.id === 4,
    "alpha cancellation",
  );
  assert.equal(
    canonical.messages.some(
      (message) => message.method === "$/cancelRequest" && message.params.id === 4,
    ),
    false,
  );

  writeLspMessage(alpha.stdout, {
    jsonrpc: "2.0",
    method: "textDocument/publishDiagnostics",
    params: { uri: alphaUri, diagnostics: [{ source: "alpha" }] },
  });
  await waitFor(
    () => clientMessages,
    (message) =>
      message.method === "textDocument/publishDiagnostics" && message.params.uri === alphaUri,
    "alpha diagnostics",
  );

  writeLspMessage(alpha.stdout, {
    jsonrpc: "2.0",
    id: 17,
    method: "workspace/configuration",
    params: { items: [] },
  });
  const providerRequest = await waitFor(
    () => clientMessages,
    (message) =>
      message.method === "workspace/configuration" &&
      String(message.id).startsWith("$/oxc-tsrx/provider/alpha/request/"),
    "remapped provider server request",
  );
  sendClient({ jsonrpc: "2.0", id: providerRequest.id, result: [] });
  assert.deepEqual(
    (
      await waitFor(
        () => alpha.messages,
        (message) => message.id === 17 && message.method === undefined,
        "restored provider server request ID",
      )
    ).result,
    [],
  );
  assert.equal(
    canonical.messages.some(
      (message) => message.id === providerRequest.id && message.method === undefined,
    ),
    false,
  );

  sendCanonical({
    jsonrpc: "2.0",
    id: 17,
    method: "workspace/configuration",
    params: { items: [{ section: "oxc_language_server" }] },
  });
  const canonicalRequest = await waitFor(
    () => clientMessages,
    (message) =>
      message.method === "workspace/configuration" &&
      String(message.id).startsWith("$/oxc-tsrx/canonical-request/"),
    "remapped canonical server request",
  );
  assert.notEqual(canonicalRequest.id, providerRequest.id);
  sendClient({ jsonrpc: "2.0", id: canonicalRequest.id, result: [{ lint: true }] });
  assert.deepEqual(
    (
      await waitFor(
        () => canonical.messages,
        (message) => message.id === 17 && message.method === undefined,
        "restored canonical server request ID",
      )
    ).result,
    [{ lint: true }],
  );
  assert.equal(
    alpha.messages.some(
      (message) => message.id === canonicalRequest.id && message.method === undefined,
    ),
    false,
  );

  sendClient({ jsonrpc: "2.0", id: 5, method: "shutdown", params: null });
  await waitFor(() => canonical.messages, (message) => message.id === 5, "canonical shutdown");
  await waitFor(
    () => alpha.messages,
    (message) => message.id === "$/oxc-tsrx/provider/alpha/shutdown",
    "alpha shutdown",
  );
  writeLspMessage(alpha.stdout, {
    jsonrpc: "2.0",
    id: "$/oxc-tsrx/provider/alpha/shutdown",
    result: null,
  });
  assert.equal(
    clientMessages.some((message) => message.id === "$/oxc-tsrx/provider/alpha/shutdown"),
    false,
  );
  sendClient({ jsonrpc: "2.0", method: "exit", params: {} });
  await Promise.all([
    waitFor(() => canonical.messages, (message) => message.method === "exit", "canonical exit"),
    waitFor(() => alpha.messages, (message) => message.method === "exit", "alpha exit"),
  ]);

  assert.equal(harnessed.errors(), "");
  multiplexer.dispose();
  canonical.emit("close", 0, null);
  alpha.emit("close", 0, null);
  beta.emit("close", 0, null);
  harnessed.clientInput.end();
});

test("a provider that cannot start fails its requests instead of the session", async () => {
  const harnessed = harness([
    {
      id: "broken",
      extensions: [".broken"],
      start() {
        throw new Error("no executable");
      },
    },
  ]);
  const { sendClient, sendCanonical, canonical, clientMessages } = harnessed;

  sendClient({ jsonrpc: "2.0", id: 1, method: "initialize", params: { capabilities: {} } });
  await waitFor(() => canonical.messages, (message) => message.id === 1, "canonical initialize");
  sendCanonical({ jsonrpc: "2.0", id: 1, result: {} });
  sendClient({ jsonrpc: "2.0", method: "initialized", params: {} });
  sendClient({
    jsonrpc: "2.0",
    id: 9,
    method: "textDocument/formatting",
    params: { textDocument: { uri: "file:///w/View.broken" }, options: {} },
  });
  const failure = await waitFor(
    () => clientMessages,
    (message) => message.id === 9,
    "failed provider request",
  );
  assert.equal(failure.error.code, -32002);
  assert.match(harnessed.errors(), /broken language server could not start/u);

  sendClient({
    jsonrpc: "2.0",
    id: 10,
    method: "textDocument/formatting",
    params: { textDocument: { uri: "file:///w/main.ts" }, options: {} },
  });
  await waitFor(
    () => canonical.messages,
    (message) => message.id === 10,
    "canonical still serves ordinary files",
  );
  harnessed.close();
});

test("only providers with an lsp capability become startable sessions", () => {
  const spawns = [];
  const spawnProcess = (command, args) => {
    spawns.push({ command, args });
    return new FakeChild();
  };
  const index = {
    root: "/w",
    providers: [
      {
        name: "demo-language",
        id: "demo",
        root: "/store/demo-language",
        languages: [
          {
            id: "demo",
            extensions: [".demo"],
            capabilities: { lsp: { kind: "bin", bin: "demo-lsp", path: "/store/demo-language/bin/demo-lsp" } },
          },
        ],
      },
      {
        name: "parse-only-language",
        id: "parseonly",
        root: "/store/parse-only-language",
        languages: [
          {
            id: "parseonly",
            extensions: [".parseonly"],
            capabilities: { parse: { kind: "module", specifier: "parse-only-language", path: "/x" } },
          },
        ],
      },
    ],
    extensions: {
      ".demo": { package: "demo-language" },
      ".parseonly": { package: "parse-only-language" },
    },
    diagnostics: [],
  };

  const sessions = providerLspSessions(index, spawnProcess, { cwd: "/w" });
  assert.deepEqual(
    sessions.map(({ id, extensions, command }) => ({ id, extensions, command })),
    [{ id: "demo", extensions: [".demo"], command: "/store/demo-language/bin/demo-lsp" }],
  );
  assert.deepEqual(spawns, [], "building sessions must not spawn anything");
  sessions[0].start();
  assert.deepEqual(spawns, [
    { command: "/store/demo-language/bin/demo-lsp", args: ["--stdio"] },
  ]);
  assert.deepEqual(providerLspSessions({ providers: [] }, spawnProcess, {}), []);
});

test("the real entry point discovers the index and still starts only canonical Oxlint", async (context) => {
  const require = createRequire(join(toolchainRoot, "dist/oxlint-lsp-multiplexer.js"));
  try {
    require.resolve("oxlint-current/package.json");
  } catch {
    context.skip("the canonical Oxlint delegate is not installed");
    return;
  }

  const project = await mkdtemp(join(tmpdir(), "oxc-tsrx-lsp-host-"));
  context.after(() => rm(project, { recursive: true, force: true }));
  await writeFile(
    join(project, "package.json"),
    `${JSON.stringify({ name: "host", private: true, dependencies: { "@tsrx/oxc": "0.26.0" } })}\n`,
  );
  await mkdir(join(project, "node_modules/@tsrx"), { recursive: true });
  await symlink(toolchainRoot, join(project, "node_modules/@tsrx/oxc"), "dir");

  const spawns = [];
  const clientInput = new PassThrough();
  const clientOutput = new PassThrough();
  const clientError = new PassThrough();
  let errors = "";
  clientError.setEncoding("utf8");
  clientError.on("data", (chunk) => (errors += chunk));
  let canonical = null;

  const finished = runOxlintLspMultiplexer(["--lsp"], {
    cwd: project,
    clientInput,
    clientOutput,
    clientError,
    spawn: (command, args) => {
      spawns.push({ command, args });
      canonical = new FakeChild();
      return canonical;
    },
  });

  await waitFor(() => spawns, () => true, "canonical Oxlint spawn");
  assert.equal(spawns.length, 1, "no provider process may start before a provider document");
  assert.equal(spawns[0].command, process.execPath);
  assert.match(spawns[0].args[0], /oxlint/u);
  assert.deepEqual(spawns[0].args.slice(1), ["--lsp"]);
  assert.equal(errors, "");

  canonical.emit("close", 0, null);
  assert.equal(await finished, 0);
});

test("a folder with no package.json above it still formats .tsrx through the installing project", async (context) => {
  // tsrx-org/oxc#240. The editor opened a plain folder and the package lives in
  // `frontend/`; with no project root the session used to serve no `.tsrx`.
  const require = createRequire(join(toolchainRoot, "dist/oxlint-lsp-multiplexer.js"));
  try {
    require.resolve("oxlint-current/package.json");
  } catch {
    context.skip("the canonical Oxlint delegate is not installed");
    return;
  }

  const opened = await realpath(await mkdtemp(join(tmpdir(), "oxc-tsrx-lsp-bare-")));
  context.after(() => rm(opened, { recursive: true, force: true }));
  for (let directory = opened; ; directory = dirname(directory)) {
    assert.equal(existsSync(join(directory, "package.json")), false, `${directory}/package.json`);
    if (dirname(directory) === directory) break;
  }
  const frontend = join(opened, "frontend");
  await mkdir(join(frontend, "node_modules/@tsrx"), { recursive: true });
  await writeFile(
    join(frontend, "package.json"),
    `${JSON.stringify({ name: "frontend", private: true, devDependencies: { "@tsrx/oxc": "0.26.0" } })}\n`,
  );
  await symlink(toolchainRoot, join(frontend, "node_modules/@tsrx/oxc"), "dir");
  const sourcePath = join(frontend, "Hello.tsrx");
  const source = "export function Hello( ) @{ <p>Hello</p> }\n";
  await writeFile(sourcePath, source);

  const client = new LspClient(process.execPath, {
    args: [join(frontend, "node_modules/@tsrx/oxc/bin/oxlint"), "--lsp"],
    cwd: opened,
    env: {
      ...process.env,
      OXC_TSRX_LSP_BIN: resolve(
        process.env.OXC_TSRX_LSP_BIN ?? join(repositoryRoot, "target/release/oxc-tsrx"),
      ),
    },
  });
  try {
    const rootUri = pathToFileUri(opened);
    await client.initialize(rootUri, [
      { workspaceUri: rootUri, options: { fmt: { experimental: true } } },
    ]);
    const uri = pathToFileUri(sourcePath);
    client.notify("textDocument/didOpen", {
      textDocument: { uri, languageId: "tsrx", version: 1, text: source },
    });
    const edits = await client.request(
      "textDocument/formatting",
      { textDocument: { uri }, options: { tabSize: 2, insertSpaces: true } },
      10000,
    );
    assert.ok(Array.isArray(edits) && edits.length > 0, `${JSON.stringify(edits)}\n${client.stderr}`);
    assert.equal(
      applyTextEdits(source, edits),
      "export function Hello() @{\n  <p>Hello</p>;\n}\n",
    );
    assert.match(client.stderr, /has no package\.json at or above it, so discovery used the project/u);
    assert.doesNotMatch(client.stderr, /continuing with canonical Oxlint only/u);
  } finally {
    client.terminate();
  }
});

test("a project's own official Oxlint is the canonical upstream when the launcher says so", async (context) => {
  // tsrx-org/oxc#69. A project that declares the official `oxlint` package
  // directly keeps the command name, and before this the launcher handed
  // `--lsp` to that package too, so the editor served no `.tsrx` at all. Now
  // the launcher names that binary as the canonical upstream: ordinary files
  // stay on the exact Oxlint the project pinned, `.tsrx` goes native, and the
  // session says so once on stderr.
  const project = await mkdtemp(join(tmpdir(), "oxc-tsrx-lsp-direct-"));
  context.after(() => rm(project, { recursive: true, force: true }));
  await writeFile(
    join(project, "package.json"),
    `${JSON.stringify({ name: "host", private: true, dependencies: { "@tsrx/oxc": "0.26.0", oxlint: "1.81.0" } })}\n`,
  );
  await mkdir(join(project, "node_modules/@tsrx"), { recursive: true });
  await symlink(toolchainRoot, join(project, "node_modules/@tsrx/oxc"), "dir");
  const official = join(project, "node_modules/oxlint/bin/oxlint");

  const spawns = [];
  const clientInput = new PassThrough();
  const clientOutput = new PassThrough();
  const clientError = new PassThrough();
  let errors = "";
  clientError.setEncoding("utf8");
  clientError.on("data", (chunk) => (errors += chunk));
  let canonical = null;

  const finished = runOxlintLspMultiplexer(["--lsp"], {
    cwd: project,
    clientInput,
    clientOutput,
    clientError,
    canonical: { binPath: official, version: "1.81.0" },
    spawn: (command, args) => {
      spawns.push({ command, args });
      canonical = new FakeChild();
      return canonical;
    },
  });

  await waitFor(() => spawns, () => true, "canonical Oxlint spawn");
  assert.equal(spawns.length, 1);
  assert.equal(spawns[0].command, process.execPath);
  assert.deepEqual(spawns[0].args, [official, "--lsp"]);
  assert.match(errors, /official oxlint 1\.81\.0 this project declares/u);
  assert.match(errors, /\.tsrx documents by the native server/u);

  canonical.emit("close", 0, null);
  assert.equal(await finished, 0);
});

test("canonical Oxlint's tsgolint is the native proxy that resolves .tsrx imports", async (context) => {
  // tsrx-org/oxc#223. An ordinary file served by canonical Oxlint imports
  // `.tsrx` modules its tsgolint cannot read, so the canonical server runs the
  // native executable as its tsgolint, which overlays their projections and
  // hands the payload on to the tsgolint Oxlint would have run.
  const project = await mkdtemp(join(tmpdir(), "oxc-tsrx-lsp-tsgolint-"));
  context.after(() => rm(project, { recursive: true, force: true }));
  const tsgolint = join(project, "tsgolint");
  await writeFile(tsgolint, "");
  const saved = {
    OXC_TSRX_LINT_BIN: process.env.OXC_TSRX_LINT_BIN,
    OXLINT_TSGOLINT_PATH: process.env.OXLINT_TSGOLINT_PATH,
  };
  context.after(() => {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  });
  // Any executable file stands in for the native binary; it is never started.
  process.env.OXC_TSRX_LINT_BIN = process.execPath;
  process.env.OXLINT_TSGOLINT_PATH = tsgolint;

  const spawns = [];
  let canonical = null;
  const finished = runOxlintLspMultiplexer(["--lsp"], {
    cwd: project,
    clientInput: new PassThrough(),
    clientOutput: new PassThrough(),
    clientError: new PassThrough(),
    canonical: { binPath: join(project, "node_modules/oxlint/bin/oxlint") },
    index: { root: project, providers: [], extensions: {}, diagnostics: [] },
    spawn: (command, args, options) => {
      spawns.push({ command, args, options });
      canonical = new FakeChild();
      return canonical;
    },
  });

  await waitFor(() => spawns, () => true, "canonical Oxlint spawn");
  assert.equal(spawns[0].options.env.OXLINT_TSGOLINT_PATH, process.execPath);
  assert.equal(spawns[0].options.env.OXC_TSRX_TSGOLINT_PROXY, tsgolint);
  // A configured tsgolint is every root's, as it is for Oxlint itself.
  assert.equal(spawns[0].options.env.OXC_TSRX_TSGOLINT_PROXY_SEARCH, undefined);
  assert.equal(spawns[0].options.env.NO_COLOR, "1");
  // The process's own environment, which the native server inherits, is untouched.
  assert.equal(process.env.OXLINT_TSGOLINT_PATH, tsgolint);
  assert.equal(process.env.OXC_TSRX_TSGOLINT_PROXY, undefined);

  canonical.emit("close", 0, null);
  assert.equal(await finished, 0);
});

test("with no configured tsgolint the proxy looks one up from each root it serves", async (context) => {
  // Oxlint's server looks a tsgolint up from each workspace root, so a second
  // root with its own `node_modules/.bin/tsgolint` must not be handed the one
  // found from the editor's directory. The proxy is told to search per
  // payload, and stands in even when the editor's directory has no tsgolint.
  const project = await mkdtemp(join(tmpdir(), "oxc-tsrx-lsp-tsgolint-roots-"));
  context.after(() => rm(project, { recursive: true, force: true }));
  const saved = {
    OXC_TSRX_LINT_BIN: process.env.OXC_TSRX_LINT_BIN,
    OXLINT_TSGOLINT_PATH: process.env.OXLINT_TSGOLINT_PATH,
    PATH: process.env.PATH,
  };
  context.after(() => {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  });
  process.env.OXC_TSRX_LINT_BIN = process.execPath;
  delete process.env.OXLINT_TSGOLINT_PATH;
  process.env.PATH = "";

  const spawns = [];
  let canonical = null;
  const finished = runOxlintLspMultiplexer(["--lsp"], {
    cwd: project,
    clientInput: new PassThrough(),
    clientOutput: new PassThrough(),
    clientError: new PassThrough(),
    canonical: { binPath: join(project, "node_modules/oxlint/bin/oxlint") },
    index: { root: project, providers: [], extensions: {}, diagnostics: [] },
    spawn: (command, args, options) => {
      spawns.push({ command, args, options });
      canonical = new FakeChild();
      return canonical;
    },
  });

  await waitFor(() => spawns, () => true, "canonical Oxlint spawn");
  assert.equal(spawns[0].options.env.OXLINT_TSGOLINT_PATH, process.execPath);
  assert.equal(spawns[0].options.env.OXC_TSRX_TSGOLINT_PROXY, "");
  assert.equal(spawns[0].options.env.OXC_TSRX_TSGOLINT_PROXY_SEARCH, "1");

  canonical.emit("close", 0, null);
  assert.equal(await finished, 0);
});
