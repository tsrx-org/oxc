---
title: TSRX Syntax Support
description: The TSRX grammar slice the native overlay recognizes today, and how unsupported grammar fails.
---

# TSRX Syntax Support

The native scanner (`tsrx_syntax::scan`) reads your `.tsrx` file once, byte by
byte, and records where every piece of TSRX-only syntax starts and ends. That
record is called the overlay.

This page lists exactly which syntax the overlay recognizes today. Anything
outside this list **fails closed**: instead of guessing what your code means
and possibly producing wrong output, the command stops and reports an error
that tells you what it found and where.

## Control flow

### Statement containers

`@{ }` is a statement container, the successor and extension of JSX expression
containers: where JSX's `{ }` holds a single expression, `@{ }` holds ordinary
statements.

```tsrx
@{
  const doubled = count * 2;
}
```

### Conditionals

```tsrx
@if (user.isAdmin) {
  <AdminPanel />
} @else if (user.isMember) {
  <MemberPanel />
} @else {
  <SignIn />
}
```

### Loops

`@for` supports `for await`, declaration and assignment bindings, and
`index`/`key` annotations. `@empty` renders when the iterable produces
nothing:

```tsrx
@for (const item of items; index i; key item.id) {
  <Row item={item} position={i} />
} @empty {
  <EmptyState />
}
```

### Switch

```tsrx
@switch (status) {
  @case 'loading': { <Spinner /> }
  @case 'error': { <ErrorBanner /> }
  @default: { <Content /> }
}
```

### Try / pending / catch

Catch clauses support the headerless, error-binding, and
error-plus-reset-binding forms:

```tsrx
@try {
  <Profile user={await loadUser()} />
} @pending {
  <Skeleton />
} @catch (error, reset) {
  <Retry error={error} onRetry={reset} />
}
```

## Positions

Every control form is recognized in statement, direct JSX-child, nested, and
expression positions.

## Dynamic JSX tags

Matched dynamic opening/closing tags are recognized and validated against the
real expression AST from the single official OXC parse, with no lexical
approximation and no second parser:

```tsrx
<{props.as} prop={value}>
  children
</{props.as}>
```

As in `@tsrx/core` 0.5, a tag expression is one of three forms: an identifier
(`Tag`), a member access (`props.as`, `this.tag`, `registry[name]`,
`items[0]`), or a string literal (`'section'`). Anything else, such as
`c ? A : B`, `tag as any`, `props?.as`, or a call, still parses, but it is
reported with the code `TSRX2014`, as `@tsrx/core` reports it. A normal parse
throws that error, and `collect` and `loose` mode record it and keep the tree.
`oxc-tsrx lint` and the editor report it as an error on the expression, and
still lint and format the rest of the file. To fix it, compute the tag above the
element (`const Tag = c ? A : B;`) and write `<{Tag} />`.

Identities are structurally normalized (enclosing parentheses and trivia are
stripped; edge comments are retained), so equivalent opening and closing
expressions match. Dynamic tag expressions containing *nested dynamic JSX* are
not yet supported.

## Component declarations

A `component` declaration names a component and its props, and can say what it
renders. Each parameter is one prop and needs a type:

```tsrx no-playground
export component Panel<T>(
  title: string,
  'data-id' as id?: string,
  items as [first, second]: [T, T],
  open: boolean = false,
  ...rest: PanelProps
) renders? Header @{
  <Header {title} {id} />
}
```

The body is a `{ }` block or an `@{ }` container. A declaration can follow
`export` and `export default`.

`renders` is also a type operator, wherever a type can start: `renders Header`,
`renders? Header`, and `renders* Header`. It takes a component's name, a type
parameter, `'svg'`, or a union of these in parentheses. The `?` or `*` touches
the word, and the operand is on the same line, except in a component's own
clause.

`component` and `renders` are names everywhere else, so
`const component = renders(a);` means what it did before. Neither word is special
in a `.ts`, `.tsx`, `.js`, or `.jsx` file.

Mistakes have the codes of `@tsrx/core`'s parser: `TSRX4004` for the
declaration, `TSRX4005` for its parameters, and `TSRX4006` for `renders`. A
normal parse throws the first error, and `collect` and `loose` mode record it
and keep the tree. The rules that `@tsrx/core` checks after parsing, such as a
component declared in another component, are not reported here.

Only the parser reads this syntax so far. The linter and the formatter stop at
the first `component` declaration or `renders` type in a file and leave the file
as it is. See [Limitations](/reference/limitations#syntax).

## Raw style elements

Lowercase raw `<style>` elements are recognized with opaque payload spans. The
CSS bytes are preserved exactly: carried through lint and format untouched,
never CSS-formatted or CSS-validated.

## Comments in JSX text

As in `@tsrx/core` 0.5, anything that looks like a JavaScript comment in JSX
text is a comment, not text. A `/* ... */` is a comment anywhere in the text.
A `//` is a comment up to the end of its line when a space, a tab, or a line
break comes right before it, or when it starts the text right after a tag, a
`{...}` child, or a block. A `//` touching other text, as in `https://` or
`a//b`, is text:

```tsrx
<div>
  Visible text // a note after a space is a comment
  // <Debug /> is commented out, and so is {value} here
  /* a block comment can span lines and hold tags or braces */
  see https://tsrx.dev, this is text
</div>
```

The comment is read before tags and braces, so it can hold a whole element, a
`{...}` child, a `}`, or a `<`. In the tree, an element's children look exactly
as they would in TSX if you had written each comment as `{/* ... */}`: every
comment is an empty `{}` child that spans just the comment, and all the text
around it is kept as written, whitespace included. `oxc-tsrx lint` reads it as
a comment too, so a variable mentioned only inside one is still unused.
`oxc-tsrx fmt` formats each comment the way Oxfmt formats a `{/* ... */}`
child, then writes it back without the braces.

To write the characters as text, escape one of them: `&#47;*` or `&#47;&#47;`.
A comment that runs over its element's closing tag, such as `<p>// note</p>`,
leaves the element open until the `}` that closes the template, which is
reported as `Unclosed tag '<p>'` (code `TSRX1001`).

## Protected regions

The scanner protects strings, comments, regex literals, template text and
interpolation, JSX text and attributes, and multi-byte Unicode. An `@if`
inside a string literal is just text.

## Failing closed

The scanner rejects:

- orphan or reordered clauses (an `@else` without an `@if`, `@case` outside
  `@switch`);
- mismatched static or dynamic JSX closing tags;
- stale same-length overlays, by source fingerprint; and
- unsupported or incomplete grammar, including malformed editor states.

Failing closed is a deliberate contract: a fast path must not achieve its
numbers by silently dropping requested behavior.
