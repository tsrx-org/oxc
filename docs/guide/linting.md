---
title: Linting
description: How @tsrx/oxc runs real OXC lint rules on .tsrx files and reports errors at your actual code.
---

# Linting

`@tsrx/oxc` lints `.tsrx` files, and ordinary JS/TS files too, with OXC's real
lint rules. The code you wrote goes through the same rule engine Oxlint uses. If
a diagnostic or a fix would land on the placeholder code the tool generates
instead of on yours, it is dropped rather than shown.

## How a lint run works

<!-- pipeline:lint -->

Four steps:

1. **Scan.** Read the file once and find the TSRX-only syntax.
2. **Copy.** Build a valid TSX copy in memory, the *projection*. Your code is
   copied over unchanged, and only the TSRX controls become placeholders.
3. **Lint.** OXC parses and lints that copy, once.
4. **Map back.** Move every error onto your file, so the line and column point
   at what you wrote.

Step 2 also records which piece of the copy came from which piece of your file,
and that record is what makes step 4 exact.

Ordinary `.js`, `.jsx`, `.ts`, and `.tsx` files skip steps 1 and 2 entirely.
They go straight to OXC, exactly like running `oxlint` yourself.

Here is one real file at each of those stages, with the actual copy the tool
built and the actual diagnostics it returned:

<!-- projection-explorer -->

## Usage

<!-- terminal-demo:linting-usage -->

CLI severity flags (`--allow`/`-A`, `--warn`/`-W`, `--deny`/`-D`) override
whatever the config file says for that rule. Exit codes: `0` clean, `1` when
there are errors (or the configured warning policy fails), `2` for usage or
engine errors.

## Why you never see errors in code you didn't write

The copy OXC reads contains placeholder code you never typed, and now and then a
rule fires on a placeholder instead of on your code.

When that happens the diagnostic is dropped rather than shown, and the run
counts it so nothing disappears silently. The rule is simple: if an error does
not sit entirely inside code you wrote, you never see it.

## Safe fixes

`--fix` applies fixes directly to your original TSRX file, but only fixes
that touch purely your own code. After applying, the tool re-scans and
re-parses the result to confirm it's still valid before writing anything. A
fix that would touch the TSRX control syntax or span a placeholder boundary
is rejected.

## Configuration

Your `.oxlintrc.json` works as usual. `@tsrx/oxc` searches upward from the
current directory to find it, or takes a `--config` path, and the ordinary
Oxlint fields all apply: rules, plugins, `env`, `globals`, `settings`,
`extends`, `overrides`, and `ignorePatterns`.

Three things behave differently here:

- **The config has to be JSON or JSONC.** A `.js` or `.ts` config is rejected up
  front rather than half-working.
- **Your own JavaScript lint plugins do run on `.tsrx`**, but they see the TSX
  copy rather than the code you wrote. Read
  [Custom JavaScript plugins](/integrations/custom-js-plugins) before relying on
  them.
- **Type-aware lint is opt-in** and needs `oxlint-tsgolint` 7.0.2002 or a
  later 7.0 release. A missing or older version fails loudly instead of
  quietly switching itself off.
- **Each `.tsrx` file is type-checked with the tsconfig that owns it**, the
  same one a `.ts` file next to it would use, so `jsx`, `jsxImportSource`,
  `paths`, and `types` all apply. `--tsconfig PATH` names one tsconfig for
  every `.tsrx` file instead.
- **A `.tsrx` import resolves even when that file is not being linted.**
  Linting one file, or only the files a change touched, still gives type-aware
  rules the real types of every `.tsrx` module those files import, without
  reporting anything in the imported files. That includes `.ts`, `.tsx`, and
  `.js` files: the `oxlint` command (and `vp lint`, which runs it) lints them
  with canonical Oxlint, and the tsgolint that Oxlint starts is handed the
  same read-only `.tsrx` projections. A `.tsrx` module reached through an
  ordinary barrel (`export * from "./label.tsrx"`) resolves too. Only relative
  specifiers are followed; [Limitations](/reference/limitations) lists what is
  not.

[Configuration](/integrations/configuration) lists every supported field.

## Component declarations

A rule sees a [`component` declaration](/guide/tsrx-syntax#component-declarations)
as a function that takes one props object, which is also what it compiles to:

```tsrx no-playground
component Card(title: string, size: number = 1) renders Header { … }
function Card({ title, size = 1 }: { title: string; size?: number }) { … }
```

So `max-params` counts one parameter, `default-param-last` has nothing to say
about a prop with a default, and an unused prop is an unused variable. The rules
for hooks and for React components treat it as a function component. Rules that
only ask for another form of function, or for a return type, don't apply:
`func-style`, `react/function-component-definition`,
`typescript/explicit-function-return-type`, and
`typescript/explicit-module-boundary-types`.

Reports and fixes are on the source you wrote. A disable comment covers what is
on its line or the next line there, in a header over several lines too. A fix
that would have to change a prop's name, or remove its default, is left out,
because it would change the component's props.

The `jsdoc` rules document a prop as they do for a function that takes a props
object, so with `@param props.title`.

In a type-aware run, `<Card title="a" />` is checked against the props, also
from another file. A `renders` type is checked as far as a lint rule can use it:
it is an element (or nothing, or a list, with `renders?` and `renders*`), and the
names in it have to exist. Whether it is an element *of that component* is for
`tsrx-tsc` and the editor to say, which run the full check.

## What is tested

Tests prove that `no-debugger` and `no-unused-vars` report at the right line and
column in your file, and that `no-var` fixes apply correctly, inside every
control-flow form (`@if`, `@for`, `@switch`, `@try`). Type-aware linting has its
own suite covering the same ground.

What is *not* claimed: that every OXC rule behaves identically around the
placeholders. That stays unclaimed until it is proven.
