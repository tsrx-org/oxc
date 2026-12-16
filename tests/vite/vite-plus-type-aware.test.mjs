import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { copyFile, mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import test from "node:test";
import { installPhysicalToolPackages } from "./physical-consumer.mjs";
import { resolveTsgolintExecutable } from "../helpers/tsgolint-path.mjs";

// Type-aware lint driven through the installed Vite+, which needs a Node release Vite+ supports.
const root = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.OXLINT_BIN ?? join(root, "target/release/oxc-tsrx"));
const tsgolint = resolveTsgolintExecutable(root);
if (!tsgolint) throw new Error("tsgolint is not installed for this host: run pnpm install");
const singleRoot = join(root, "tests/fixtures/type-aware/single");
const singleSource = join(singleRoot, "View.tsrx");

function run(cwd, args, env, executable) {
  return new Promise((resolvePromise, reject) => {
    const child = spawn(executable, args, {
      cwd,
      env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.once("error", reject);
    child.once("close", (code, signal) => {
      resolvePromise({ code, signal, stdout, stderr });
    });
  });
}

function parseJson(result) {
  assert.equal(result.signal, null);
  const start = result.stdout.indexOf("{");
  assert.notEqual(start, -1, result.stderr || result.stdout);
  return JSON.parse(result.stdout.slice(start));
}

test("the @tsrx/oxc lint bridge enables type awareness from resolved Vite+ config", async () => {
  const cwd = await mkdtemp(join(tmpdir(), "oxc-tsrx-type-vite-plus-"));
  const source = join(cwd, "View.tsrx");
  const modules = join(cwd, "node_modules");
  await mkdir(modules, { recursive: true });
  // installPhysicalToolPackages records `@tsrx/oxc` in the consumer's manifest,
  // so the consumer needs one. Every other caller copies a fixture that already
  // has it; this one builds its project by hand.
  await writeFile(
    join(cwd, "package.json"),
    `${JSON.stringify({ name: "oxc-tsrx-type-aware-consumer", private: true, type: "module" }, null, 2)}\n`,
  );
  await installPhysicalToolPackages(modules, "vite-plus-current");
  await copyFile(singleSource, source);
  await copyFile(join(singleRoot, "tsconfig.json"), join(cwd, "tsconfig.json"));
  await copyFile(join(singleRoot, "vite.config.ts"), join(cwd, "vite.config.ts"));
  const result = await run(
    cwd,
    ["--format=json", source],
    {
      ...process.env,
      OXC_TSRX_LINT_BIN: binary,
      OXLINT_TSGOLINT_PATH: tsgolint,
      NODE_PATH: [modules, join(root, "node_modules")].join(delimiter),
      VP_COMMAND: "lint",
      VP_VERSION: "1.10.0",
    },
    join(modules, "oxlint/bin/oxlint"),
  );

  assert.equal(result.code, 1, result.stderr || result.stdout);
  const output = parseJson(result);
  assert.ok(output.diagnostics.some((item) => item.rule === "no-floating-promises"));
  assert.equal(output.oxcTsrx.typeAware, true);
  assert.equal(output.oxcTsrx.typeAwareProcesses, 1);
});

// The shape a `vp create` scaffold really has: Vite+ writes
// `lint.options: { typeAware: true, typeCheck: true }` and a `jsPlugins` entry
// for its own Oxlint plugin into the same `lint` block, so a stock project asks
// for both lanes at once. Both lanes then ask the native binary for something:
// the type-aware lane lints, and the JavaScript plugin lane asks for each
// `.tsrx` file's TSX projection. The projection request used to be refused for
// carrying a type-aware config without the `--type-aware` opt-in, even though it
// starts no rule and prints no diagnostic, and that refusal took the whole batch
// down: a stock scaffold reported nothing at all on any run that contained a
// `.tsrx` file.
test("a stock scaffold's type-aware and jsPlugins lanes both report on .tsrx", async () => {
  const cwd = await mkdtemp(join(tmpdir(), "oxc-tsrx-type-stock-scaffold-"));
  const source = join(cwd, "View.tsrx");
  const modules = join(cwd, "node_modules");
  await mkdir(modules, { recursive: true });
  await writeFile(
    join(cwd, "package.json"),
    `${JSON.stringify({ name: "oxc-tsrx-stock-scaffold-consumer", private: true, type: "module" }, null, 2)}\n`,
  );
  await installPhysicalToolPackages(modules, "vite-plus-current");
  await copyFile(singleSource, source);
  await copyFile(join(singleRoot, "tsconfig.json"), join(cwd, "tsconfig.json"));
  // An ordinary Oxlint JavaScript plugin, in the project's own directory, the
  // way a scaffold's `jsPlugins` entry points at one.
  await writeFile(
    join(cwd, "house-rules.mjs"),
    `const noJsxMain = {
  meta: {
    type: "suggestion",
    docs: { description: "Prefer a section over a main element" },
    messages: { main: "Use <section> instead of <main>." },
    schema: [],
  },
  create(context) {
    return {
      JSXOpeningElement(node) {
        if (node.name?.name !== "main") return;
        context.report({ node, messageId: "main" });
      },
    };
  },
};

export default {
  meta: { name: "house-rules", version: "1.0.0" },
  rules: { "no-jsx-main": noJsxMain },
};
`,
  );
  await writeFile(
    join(cwd, "vite.config.ts"),
    `export default {
  lint: {
    plugins: ["typescript"],
    rules: {
      "typescript/no-floating-promises": "error",
      "house-rules/no-jsx-main": "warn",
    },
    options: {
      typeAware: true,
      typeCheck: true,
    },
    jsPlugins: [
      {
        name: "house-rules",
        specifier: "./house-rules.mjs",
      },
    ],
  },
};
`,
  );
  const result = await run(
    cwd,
    ["--format=json", source],
    {
      ...process.env,
      OXC_TSRX_LINT_BIN: binary,
      OXLINT_TSGOLINT_PATH: tsgolint,
      NODE_PATH: [modules, join(root, "node_modules")].join(delimiter),
      VP_COMMAND: "lint",
      VP_VERSION: "1.10.0",
    },
    join(modules, "oxlint/bin/oxlint"),
  );

  assert.equal(result.code, 1, result.stderr || result.stdout);
  const output = parseJson(result);
  assert.equal(output.oxcTsrx.typeAware, true);
  assert.equal(output.oxcTsrx.typeAwareProcesses, 1);
  const typeAware = output.diagnostics.filter((item) => item.rule === "no-floating-promises");
  assert.equal(typeAware.length, 1, result.stdout);
  assert.equal(typeAware[0].filename, source);
  const plugin = output.diagnostics.filter((item) =>
    String(item.code ?? "").startsWith("house-rules("),
  );
  assert.equal(plugin.length, 1, result.stdout);
  assert.equal(plugin[0].filename, source);
  assert.equal(output.oxcTsrx.jsPluginProjection.files, 1, result.stdout);
  assert.equal(output.oxcTsrx.jsPluginProjection.unmapped, 0, result.stdout);
});
