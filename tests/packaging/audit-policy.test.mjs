import assert from "node:assert/strict";
import test from "node:test";
import { acceptedAdvisories, acceptedAdvisoriesPresent, blockingAdvisories } from "./audit-policy.mjs";

const retiredLaunchEditor = "https://github.com/advisories/GHSA-587h-7wmj-h5pm";
const vitePlusShellInjection = "https://github.com/advisories/GHSA-p79r-mf8q-r78h";
const vitePlusUnpinnedPnpm = "https://github.com/advisories/GHSA-5qr3-w62x-jmwx";

function advisory(severity, url, title = "advisory", range = "<=1.0.0") {
  return { source: 1, name: "vite-plus", dependency: "vite-plus", title, url, severity, range };
}

function reportOf(...via) {
  return { vulnerabilities: { "vite-plus": { severity: "high", via } } };
}

test("every accepted advisory does not block, and is recorded as present", () => {
  for (const url of acceptedAdvisories.keys()) {
    const report = reportOf("vitest", advisory("high", url));
    assert.deepEqual(blockingAdvisories(report), [], url);
    assert.deepEqual(acceptedAdvisoriesPresent(report), [url]);
  }
});

test("the retired launch-editor exception blocks again", () => {
  const report = reportOf(advisory("high", retiredLaunchEditor));
  assert.deepEqual(
    blockingAdvisories(report).map(({ url }) => url),
    [retiredLaunchEditor],
  );
  assert.deepEqual(acceptedAdvisoriesPresent(report), []);
});

test("the Vite+ advisories fixed in 1.5.1 block rather than being accepted", () => {
  const report = reportOf(
    advisory("high", vitePlusShellInjection, "vp env use shell injection", ">=0.3.3 <=1.5.0"),
    advisory("high", vitePlusUnpinnedPnpm, "pnpm download without a digest", "<=1.5.0"),
  );
  assert.deepEqual(
    blockingAdvisories(report).map(({ url }) => url),
    [vitePlusShellInjection, vitePlusUnpinnedPnpm],
  );
  assert.deepEqual(acceptedAdvisoriesPresent(report), []);
});

test("any other high or critical advisory blocks, and moderate ones do not", () => {
  const report = {
    vulnerabilities: {
      "vite-plus": {
        severity: "critical",
        via: [
          "vitest",
          advisory("critical", "https://example.test/c", "new"),
          advisory("moderate", "https://example.test/m"),
        ],
      },
      other: { severity: "high", via: [advisory("high", "https://example.test/h", "other")] },
      vitest: { severity: "moderate", via: [advisory("moderate", "https://example.test/v")] },
    },
  };
  assert.deepEqual(
    blockingAdvisories(report).map(({ name, severity, url }) => ({ name, severity, url })),
    [
      { name: "vite-plus", severity: "critical", url: "https://example.test/c" },
      { name: "other", severity: "high", url: "https://example.test/h" },
    ],
  );
});

test("a clean report has nothing blocking or accepted", () => {
  assert.deepEqual(blockingAdvisories({ vulnerabilities: {} }), []);
  assert.deepEqual(acceptedAdvisoriesPresent({ vulnerabilities: {} }), []);
});
