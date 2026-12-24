import assert from "node:assert/strict";
import test from "node:test";

import { parse, parseSync } from "../../packages/toolchain/dist/parser.js";
import { parseModule } from "../../packages/tsrx-core-compat/dist/index.js";
import { COMPONENT_SYNTAX_CASES } from "./fixtures/component-syntax.mjs";

// `component` declarations and `renders` types (tsrx-org/tsrx#1648). Every expected value here and
// in `fixtures/component-syntax.mjs` is what @tsrx/core returns for the same source on tsrx main at
// 6385b53, which no @tsrx/core release has yet, so a difference here is a difference from the
// reference parser.

// `@tsrx/core` keeps each parenthesized type, as this parser does with `preserveParens`.
const PARENS = { preserveParens: true };

const files = ["App.ts", "App.tsx", "App.js", "App.jsx", "App.mts", "App.cts"];

// A line for each node of a tree: its key in the node above, type, span and scalar fields. As the
// compat parser and @tsrx/core write the defaults of most nodes in different ways (`optional:
// false` or no field), a null, false or empty field is left out, except on a component's own nodes.
function outline(node, key = "", depth = 0, lines = []) {
  const own = /^Component(?:Declaration|Parameter)$/.test(node.type);
  const nested = [];
  let line = `${"  ".repeat(depth)}${key}${node.type} ${node.start}-${node.end}`;
  for (const name of Object.keys(node).sort()) {
    const value = node[name];
    if (/^(?:type|start|end|loc|metadata|.*[cC]omments)$/.test(name) || value === undefined)
      continue;
    if (value !== null && typeof value === "object") {
      if (!Array.isArray(value)) nested.push([`${name}: `, value]);
      else if (value.length > 0)
        value.forEach((item, index) => nested.push([`${name}[${index}]: `, item]));
      else if (own) line += ` ${name}=[]`;
    } else if (own || (value !== null && value !== false))
      line += ` ${name}=${JSON.stringify(value)}`;
  }
  lines.push(line);
  for (const [name, child] of nested) outline(child, name, depth + 1, lines);
  return lines;
}

// Core throws a repeated parameter at the first one of its name, and this parser, for a function
// too, at the second. Both record the two of them.
const THROWN_LATER = "Names that clash: two parameters";

// The shape `fixtures/component-syntax.mjs` describes a node with.
function shape(source, node) {
  const text = ({ start, end }) => source.slice(start, end);
  switch (node.type) {
    case "ComponentDeclaration":
      return {
        type: node.type,
        text: text(node),
        name: text(node.id),
        typeParameters: node.typeParameters === null ? null : text(node.typeParameters),
        params: node.params.map((param) => shape(source, param)),
        rendersType: node.rendersType === null ? null : shape(source, node.rendersType),
        body: node.body.type,
      };
    case "ComponentParameter":
      return {
        type: node.type,
        text: text(node),
        name: text(node.name),
        local: node.local.type,
        localText: text(node.local),
        shorthand: node.shorthand,
      };
    case "TSTypeOperator":
      return {
        type: node.type,
        operator: node.operator,
        text: text(node),
        operand: node.typeAnnotation.type,
      };
    default:
      return { type: node.type, text: text(node) };
  }
}

function thrown(source, filename, options) {
  try {
    parseModule(source, filename, options);
  } catch (error) {
    return error;
  }
  return undefined;
}

const withoutPosition = (message) => message.replace(/ \(\d+:\d+\)$/u, "");

const reported = ({ code, message, pos, end, raisedAt }) => ({
  code,
  message: withoutPosition(message),
  start: pos,
  end: end ?? raisedAt,
});

for (const {
  name,
  source,
  filename = "App.tsrx",
  locate,
  expected,
  errors = [],
} of COMPONENT_SYNTAX_CASES) {
  test(`component syntax: ${name}`, () => {
    const shapes = (ast) => locate(ast).map((node) => shape(source, node));

    const first = thrown(source, filename, PARENS);
    if (errors.length === 0) {
      assert.equal(first, undefined);
      assert.deepEqual(shapes(parseModule(source, filename, PARENS)), expected);
    } else {
      // `raisedAt` of a thrown error is past the end that a recorded one has.
      const { code, message, start } = reported(first);
      const error = errors[name === THROWN_LATER ? 1 : 0];
      assert.deepEqual([code, message, start], [error.code, error.message, error.start]);
    }

    const recorded = [];
    const comments = [];
    const options = { ...PARENS, collect: true, errors: recorded, comments };
    if (expected) {
      assert.deepEqual(shapes(parseModule(source, filename, options)), expected);
      assert.deepEqual(recorded.map(reported), errors);
    } else {
      assert.deepEqual(reported(thrown(source, filename, options)), errors.at(-1));
      // This parser records the error it throws too.
      assert.deepEqual(recorded.map(reported).slice(0, -1), errors.slice(0, -1));
      assert.equal(recorded.length, errors.length);
    }
  });

  if (expected && errors.length === 0) {
    test(`component syntax, native parser: ${name}`, () => {
      const { program, errors: found } = parseSync(filename, source, { astType: "ts" });
      assert.deepEqual(found, []);
      assert.deepEqual(
        locate(program).map((node) => shape(source, node)),
        expected,
      );
    });
  }
}

test("a component's whole tree is core's, with each position", () => {
  // [source, outline of core's tree]
  const cases = [
    [
      "export component Field<T extends renders? A = B>(\n\tlabel: string,\n\t'aria-label' as ariaLabel?: string,\n\trange as { min, max = 1 }: Range = {},\n\t...rest: InputProps\n) renders* (ui.Row | T | 'svg') @{\n\tconst x = renders(label);\n\t<p title={x}>{label}</p>\n}",
      `
Program 0-253 sourceType="module"
  body[0]: ExportNamedDeclaration 0-253 exportKind="value"
    declaration: ComponentDeclaration 7-253
      body: JSXCodeBlock 196-253
        body[0]: VariableDeclaration 200-225 kind="const"
          declarations[0]: VariableDeclarator 206-224
            id: Identifier 206-207 name="x"
            init: CallExpression 210-224
              arguments[0]: Identifier 218-223 name="label"
              callee: Identifier 210-217 name="renders"
        render: JSXElement 227-251
          children[0]: JSXExpressionContainer 240-247
            expression: Identifier 241-246 name="label"
          closingElement: JSXClosingElement 247-251
            name: JSXIdentifier 249-250 name="p"
          openingElement: JSXOpeningElement 227-240
            attributes[0]: JSXAttribute 230-239
              name: JSXIdentifier 230-235 name="title"
              value: JSXExpressionContainer 236-239
                expression: Identifier 237-238 name="x"
            name: JSXIdentifier 228-229 name="p"
      id: Identifier 17-22 name="Field"
      params[0]: ComponentParameter 51-64 shorthand=true
        local: Identifier 51-64 name="label"
          typeAnnotation: TSTypeAnnotation 56-64
            typeAnnotation: TSStringKeyword 58-64
        name: Identifier 51-56 name="label"
      params[1]: ComponentParameter 67-101 shorthand=false
        local: Identifier 83-101 name="ariaLabel" optional=true
          typeAnnotation: TSTypeAnnotation 93-101
            typeAnnotation: TSStringKeyword 95-101
        name: Literal 67-79 raw="'aria-label'" value="aria-label"
      params[2]: ComponentParameter 104-141 shorthand=false
        local: AssignmentPattern 113-141
          left: ObjectPattern 113-136
            properties[0]: Property 115-118 kind="init" shorthand=true
              key: Identifier 115-118 name="min"
              value: Identifier 115-118 name="min"
            properties[1]: Property 120-127 kind="init" shorthand=true
              key: Identifier 120-123 name="max"
              value: AssignmentPattern 120-127
                left: Identifier 120-123 name="max"
                right: Literal 126-127 raw="1" value=1
            typeAnnotation: TSTypeAnnotation 129-136
              typeAnnotation: TSTypeReference 131-136
                typeName: Identifier 131-136 name="Range"
          right: ObjectExpression 139-141
        name: Identifier 104-109 name="range"
      params[3]: RestElement 144-163
        argument: Identifier 147-151 name="rest"
        typeAnnotation: TSTypeAnnotation 151-163
          typeAnnotation: TSTypeReference 153-163
            typeName: Identifier 153-163 name="InputProps"
      rendersType: TSTypeOperator 166-195 operator="renders*"
        typeAnnotation: TSParenthesizedType 175-195
          typeAnnotation: TSUnionType 176-194
            types[0]: TSTypeReference 176-182
              typeName: TSQualifiedName 176-182
                left: Identifier 176-178 name="ui"
                right: Identifier 179-182 name="Row"
            types[1]: TSTypeReference 185-186
              typeName: Identifier 185-186 name="T"
            types[2]: TSLiteralType 189-194
              literal: Literal 189-194 raw="'svg'" value="svg"
      typeParameters: TSTypeParameterDeclaration 22-48
        params[0]: TSTypeParameter 23-47
          constraint: TSTypeOperator 33-43 operator="renders?"
            typeAnnotation: TSTypeReference 42-43
              typeName: Identifier 42-43 name="A"
          default: TSTypeReference 46-47
            typeName: Identifier 46-47 name="B"
          name: Identifier 23-24 name="T"`,
    ],
    [
      "export default component Card(a\\u0062: renders 'svg', 'c\\x64' as cd: T,) { return <a />; }",
      `
Program 0-90 sourceType="module"
  body[0]: ExportDefaultDeclaration 0-90 exportKind="value"
    declaration: ComponentDeclaration 15-90 rendersType=null typeParameters=null
      body: BlockStatement 73-90
        body[0]: ReturnStatement 75-88
          argument: JSXElement 82-87
            openingElement: JSXOpeningElement 82-87 selfClosing=true
              name: JSXIdentifier 83-84 name="a"
      id: Identifier 25-29 name="Card"
      params[0]: ComponentParameter 30-52 shorthand=true
        local: Identifier 30-52 name="ab"
          typeAnnotation: TSTypeAnnotation 37-52
            typeAnnotation: TSTypeOperator 39-52 operator="renders"
              typeAnnotation: TSLiteralType 47-52
                literal: Literal 47-52 raw="'svg'" value="svg"
        name: Identifier 30-37 name="ab"
      params[1]: ComponentParameter 54-70 shorthand=false
        local: Identifier 65-70 name="cd"
          typeAnnotation: TSTypeAnnotation 67-70
            typeAnnotation: TSTypeReference 69-70
              typeName: Identifier 69-70 name="T"
        name: Literal 54-61 raw="'c\\\\x64'" value="cd"`,
    ],
    [
      "const s = '😀é'; component Ünit('é😀' as é?: string = '😀') renders Élan { return '😀'; }",
      `
Program 0-89 sourceType="module"
  body[0]: VariableDeclaration 0-16 kind="const"
    declarations[0]: VariableDeclarator 6-15
      id: Identifier 6-7 name="s"
      init: Literal 10-15 raw="'😀é'" value="😀é"
  body[1]: ComponentDeclaration 17-89 typeParameters=null
    body: BlockStatement 73-89
      body[0]: ReturnStatement 75-87
        argument: Literal 82-86 raw="'😀'" value="😀"
    id: Identifier 27-31 name="Ünit"
    params[0]: ComponentParameter 32-58 shorthand=false
      local: AssignmentPattern 41-58
        left: Identifier 41-51 name="é" optional=true
          typeAnnotation: TSTypeAnnotation 43-51
            typeAnnotation: TSStringKeyword 45-51
        right: Literal 54-58 raw="'😀'" value="😀"
      name: Literal 32-37 raw="'é😀'" value="é😀"
    rendersType: TSTypeOperator 60-72 operator="renders"
      typeAnnotation: TSTypeReference 68-72
        typeName: Identifier 68-72 name="Élan"`,
    ],
    [
      "type T = X extends (renders? A) ? renders B : (renders?: 1) => renders; let y = z as renders* C;",
      `
Program 0-96 sourceType="module"
  body[0]: TSTypeAliasDeclaration 0-71
    id: Identifier 5-6 name="T"
    typeAnnotation: TSConditionalType 9-70
      checkType: TSTypeReference 9-10
        typeName: Identifier 9-10 name="X"
      extendsType: TSParenthesizedType 19-31
        typeAnnotation: TSTypeOperator 20-30 operator="renders?"
          typeAnnotation: TSTypeReference 29-30
            typeName: Identifier 29-30 name="A"
      falseType: TSFunctionType 46-70
        parameters[0]: Identifier 47-58 name="renders" optional=true
          typeAnnotation: TSTypeAnnotation 55-58
            typeAnnotation: TSLiteralType 57-58
              literal: Literal 57-58 raw="1" value=1
        typeAnnotation: TSTypeAnnotation 60-70
          typeAnnotation: TSTypeReference 63-70
            typeName: Identifier 63-70 name="renders"
      trueType: TSTypeOperator 34-43 operator="renders"
        typeAnnotation: TSTypeReference 42-43
          typeName: Identifier 42-43 name="B"
  body[1]: VariableDeclaration 72-96 kind="let"
    declarations[0]: VariableDeclarator 76-95
      id: Identifier 76-77 name="y"
      init: TSAsExpression 80-95
        expression: Identifier 80-81 name="z"
        typeAnnotation: TSTypeOperator 85-95 operator="renders*"
          typeAnnotation: TSTypeReference 94-95
            typeName: Identifier 94-95 name="C"`,
    ],
    [
      "const component = renders < 1; component\nFoo(renders ? a : b, renders * (c));",
      `
Program 0-77 sourceType="module"
  body[0]: VariableDeclaration 0-30 kind="const"
    declarations[0]: VariableDeclarator 6-29
      id: Identifier 6-15 name="component"
      init: BinaryExpression 18-29 operator="<"
        left: Identifier 18-25 name="renders"
        right: Literal 28-29 raw="1" value=1
  body[1]: ExpressionStatement 31-40
    expression: Identifier 31-40 name="component"
  body[2]: ExpressionStatement 41-77
    expression: CallExpression 41-76
      arguments[0]: ConditionalExpression 45-60
        alternate: Identifier 59-60 name="b"
        consequent: Identifier 55-56 name="a"
        test: Identifier 45-52 name="renders"
      arguments[1]: BinaryExpression 62-75 operator="*"
        left: Identifier 62-69 name="renders"
        right: ParenthesizedExpression 72-75
          expression: Identifier 73-74 name="c"
      callee: Identifier 41-44 name="Foo"`,
    ],
  ];
  for (const [source, expected] of cases) {
    const ast = parseModule(source, "App.tsrx", PARENS);
    assert.equal(`\n${outline(ast).join("\n")}`, expected, source);
  }
});

test("each node of a component has a loc over its span, as core gives it", () => {
  const source =
    "\n\ncomponent Foo(\n\ta as b: T,\n\t'c' as { d }: U\n)\n\trenders? A { return null; }";
  const lines = source.split("\n");
  const position = (offset) => {
    let line = 0;
    let start = 0;
    while (offset > start + lines[line].length) start += lines[line++].length + 1;
    return { line: line + 1, column: offset - start };
  };
  const [component] = parseModule(source, "App.tsrx").body;
  let nodes = 0;
  const visit = (node) => {
    if (node === null || typeof node !== "object") return;
    if (Array.isArray(node)) return node.forEach(visit);
    if (typeof node.type === "string") {
      nodes += 1;
      const { start, end } = node.loc;
      assert.deepEqual(
        { start: { ...start }, end: { ...end } },
        { start: position(node.start), end: position(node.end) },
        node.type,
      );
    }
    for (const [key, value] of Object.entries(node))
      if (key !== "loc" && key !== "metadata") visit(value);
  };
  visit(component);
  assert.equal(nodes, 23);
});

test("the first mistake throws acorn's SyntaxError, at core's position", () => {
  const cases = [
    [
      "component foo() {}",
      {
        code: "TSRX4004",
        message: "A component's name starts with a capital letter, and 'foo' doesn't. (1:10)",
        pos: 10,
        raisedAt: 14,
        loc: { line: 1, column: 10 },
      },
    ],
    [
      "component Foo(a) {}",
      {
        code: "TSRX4005",
        message: "A component parameter needs a type. (1:14)",
        pos: 14,
        raisedAt: 16,
        loc: { line: 1, column: 14 },
      },
    ],
    [
      "component Foo(a = 1) {}",
      {
        code: "TSRX4005",
        message: "A component parameter needs a type. (1:14)",
        pos: 14,
        raisedAt: 17,
        loc: { line: 1, column: 14 },
      },
    ],
    [
      "component Foo(...rest) {}",
      {
        code: "TSRX4005",
        message: "A component parameter needs a type. (1:14)",
        pos: 14,
        raisedAt: 22,
        loc: { line: 1, column: 14 },
      },
    ],
    [
      "component Foo(a: T, a as b: T = 1) {}",
      {
        code: "TSRX4005",
        message: "The component already has a prop named 'a'. (1:20)",
        pos: 20,
        raisedAt: 34,
        loc: { line: 1, column: 20 },
      },
    ],
    [
      "component Foo(a as { b }?: T) {}",
      {
        code: "TS2463",
        message:
          "A binding pattern parameter cannot be optional in an implementation signature. (1:19)",
        pos: 19,
        raisedAt: 31,
        loc: { line: 1, column: 19 },
      },
    ],
    [
      "component Foo(a as { b }?: T, c) renders null {}",
      {
        code: "TSRX4005",
        message: "A component parameter needs a type. (1:30)",
        pos: 30,
        raisedAt: 32,
        loc: { line: 1, column: 30 },
      },
    ],
    [
      "component Foo() renders null {}",
      {
        code: "TSRX4006",
        message:
          "'renders' takes a component's name, a type parameter, 'svg', or a union of these in parentheses. (1:24)",
        pos: 24,
        raisedAt: 30,
        loc: { line: 1, column: 24 },
      },
    ],
    [
      "type T =\n\trenders 'div';",
      {
        code: "TSRX4006",
        message:
          "'renders' takes a component's name, a type parameter, 'svg', or a union of these in parentheses. (2:9)",
        pos: 18,
        raisedAt: 24,
        loc: { line: 2, column: 9 },
      },
    ],
    [
      "async component Foo() {}",
      {
        code: "TSRX4004",
        message: "'async' can't be used on a component. (1:0)",
        pos: 0,
        raisedAt: 5,
        loc: { line: 1, column: 0 },
      },
    ],
    [
      "export default declare component Foo() {}",
      {
        code: "TSRX4004",
        message: "'declare' can't be used on a component. (1:15)",
        pos: 15,
        raisedAt: 22,
        loc: { line: 1, column: 15 },
      },
    ],
    [
      "component Foo(): Node {}",
      {
        code: "TSRX4004",
        message:
          "A component has no return type. To say what it renders, write 'renders Header' after its parameters, without a colon. (1:15)",
        pos: 15,
        raisedAt: 16,
        loc: { line: 1, column: 15 },
      },
    ],
    [
      "component Foo(\n\t{ a }: Props\n) {}",
      {
        code: "TSRX4005",
        message:
          "Each parameter of a component is one prop. Write 'title: string' for a 'title' prop, or 'range as { min, max }: Range' to destructure one. (2:1)",
        pos: 16,
        raisedAt: 17,
        loc: { line: 2, column: 1 },
      },
    ],
    [
      "component Foo('a-b': string) {}",
      {
        code: "TSRX4005",
        message:
          "'a-b' can't be a variable's name. Name the variable with 'as': 'a-b' as name. (1:14)",
        pos: 14,
        raisedAt: 20,
        loc: { line: 1, column: 14 },
      },
    ],
    [
      "component Foo() renders {}",
      {
        code: "TSRX4006",
        message:
          "'renders' takes a component's name, a type parameter, 'svg', or a union of these in parentheses. (1:16)",
        pos: 16,
        raisedAt: 23,
        loc: { line: 1, column: 16 },
      },
    ],
    [
      "component Foo() renders A | B {}",
      {
        code: "TSRX4006",
        message: "A union after 'renders' needs parentheses: renders (Header | Banner). (1:26)",
        pos: 26,
        raisedAt: 27,
        loc: { line: 1, column: 26 },
      },
    ],
    [
      "component Foo();",
      {
        code: "TS1012",
        message: "Unexpected token (1:15)",
        pos: 15,
        raisedAt: 16,
        loc: { line: 1, column: 15 },
      },
    ],
    [
      "const s = '😀';\ncomponent Foo(\n\tclass: '😀'\n) {}",
      {
        code: "TSRX4005",
        message:
          "'class' can't be a variable's name. Name the variable with 'as': class as name. (3:1)",
        pos: 32,
        raisedAt: 38,
        loc: { line: 3, column: 1 },
      },
    ],
  ];
  for (const [source, expected] of cases) {
    const error = thrown(source, "App.tsrx");
    assert.equal(error.constructor, SyntaxError, source);
    const { code, message, pos, raisedAt, loc } = error;
    assert.deepEqual({ code, message, pos, raisedAt, loc: { ...loc } }, expected, source);
  }
});

test("a mistake that ends the parse in both modes ends it while collecting", () => {
  const recorded = [];
  const source = "component foo(a, b as c = 1, { d }: P) renders null {}";
  const error = thrown(source, "App.tsrx", { collect: true, errors: recorded });
  assert.deepEqual([error.code, error.pos, error.raisedAt], ["TSRX4005", 29, 30]);
  assert.deepEqual(
    recorded.map(({ code, pos, end }) => [code, pos, end]),
    [
      ["TSRX4004", 10, 13],
      ["TSRX4005", 14, 15],
      ["TSRX4005", 22, 23],
      ["TSRX4005", 29, 30],
    ],
  );
});

test("a component's parts keep their comments", () => {
  const source =
    "component /*1*/ A /*2*/ ( /*3*/ a /*4*/ as /*5*/ b /*6*/ : T /*7*/ ) /*8*/ renders /*9*/ B {}";
  const comments = [];
  parseModule(source, "App.tsrx", { collect: true, comments });
  assert.deepEqual(
    comments.map(({ value }) => value),
    [..."123456789"],
  );
  assert.ok(
    comments.every(
      ({ type, value, start, end }) =>
        type === "Block" && source.slice(start, end) === `/*${value}*/`,
    ),
  );
  assert.deepEqual(
    parseSync("App.tsrx", source).comments.map(({ value }) => value),
    [..."123456789"],
  );
});

test("neither word is syntax outside a .tsrx file", () => {
  for (const file of files) {
    assert.ok(thrown("component Foo() { return null; }", file), file);
    assert.equal(thrown("component(x);\nrenders(component);", file), undefined, file);
  }
  for (const file of ["App.ts", "App.tsx", "App.mts", "App.cts"]) {
    assert.ok(thrown("type T = renders Header;", file), file);
    assert.equal(thrown("type T = renders; type U = component;", file), undefined, file);
  }
  assert.equal(parseSync("App.tsx", "component Foo() {}", { lang: "tsrx" }).errors.length, 1);
});

test("the native parser gives a component's nodes in every form of the tree", async () => {
  const source =
    "/* é */ export component Foo<T>('a-b' as b?: T = 1, c?: U, ...d: V) renders? A { return b; }";
  const ts = parseSync("App.tsrx", source, { astType: "ts", range: true });
  assert.deepEqual(ts.errors, []);
  const [{ declaration }] = ts.program.body;
  assert.deepEqual(Object.keys(declaration), [
    "type",
    "start",
    "end",
    "range",
    "id",
    "typeParameters",
    "params",
    "rendersType",
    "body",
  ]);
  for (const node of [
    declaration,
    ...declaration.params,
    declaration.params[0].name,
    declaration.params[1].local,
    declaration.rendersType,
  ]) {
    assert.deepEqual(node.range, [node.start, node.end], node.type);
  }
  assert.equal(source.slice(declaration.params[1].start, declaration.params[1].end), "c?: U");
  assert.equal(declaration.params[1].local.optional, true);

  // A JavaScript-shaped tree has no types, and its names end before a `?`, as a function's do.
  const js = parseSync("App.tsrx", source, { astType: "js" }).program.body[0].declaration;
  assert.deepEqual(Object.keys(js), ["type", "start", "end", "id", "params", "body"]);
  assert.equal(source.slice(js.params[1].start, js.params[1].end), "c");
  assert.equal(js.params[0].local.type, "AssignmentPattern");

  const later = await parse("App.tsrx", source, { astType: "ts", range: true });
  assert.deepEqual(later.program, ts.program);
});

test("an exported component is in the module record under its authored span", () => {
  const source =
    "export component Foo(a: T) @{ <a /> }\nexport default component Bar() {}\nexport type R = renders Foo;";
  const { module } = parseSync("App.tsrx", source);
  assert.deepEqual(
    module.staticExports.map(({ entries: [{ start, end, exportName, localName, isType }] }) => [
      source.slice(start, end),
      exportName.name ?? exportName.kind,
      localName.name,
      isType,
    ]),
    [
      ["component Foo(a: T) @{ <a /> }", "Foo", "Foo", false],
      ["component Bar() {}", "Default", "Bar", false],
      ["type R = renders Foo;", "R", "R", true],
    ],
  );
});

test("an editor snapshot of an unfinished component keeps its tree and its errors", () => {
  const source = "component foo(a) renders null @{ <div> }";
  const { program, errors } = parseSync("App.tsrx", source, { astType: "ts", recovery: "editor" });
  assert.equal(program.body[0].type, "ComponentDeclaration");
  assert.deepEqual(
    errors.map(({ labels: [{ start, end }] }) => source.slice(start, end)).slice(1),
    ["foo", "a", "null"],
  );
});
