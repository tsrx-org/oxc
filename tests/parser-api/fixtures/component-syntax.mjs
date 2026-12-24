/**
 * Table-driven parser spec for `component` declarations and `renders` types, in the style of
 * `@tsrx/core`'s `style-syntax.js`. Every TSRX parser can replay it, so it has no dependencies:
 * a case is plain data plus a `locate(ast)` that takes the described nodes out of the `Program`.
 *
 * A source is a `.tsrx` file unless the case has a `filename`.
 *
 * Shape vocabulary. The text of a node is its authored source, from its `start` to its `end`, so
 * comparing texts compares spans too:
 *
 * - `{ type: 'ComponentDeclaration', text, name, typeParameters, params, rendersType, body }`
 *   - `name`: the text of `id`.
 *   - `typeParameters`: the text of the declaration's `typeParameters`, `<` and `>` included, or
 *     `null`, which the field itself is without them.
 *   - `params`: a `ParameterShape` for each of `params`, in order.
 *   - `rendersType`: a `RendersShape`, or `null`, which the field itself is without a clause.
 *   - `body`: the type of `body`, a `BlockStatement` or a `JSXCodeBlock`.
 * - `{ type: 'ComponentParameter', text, name, local, localText, shorthand }`
 *   - `name`: the text of `name`: an `Identifier`, or a string `Literal` when it is quoted.
 *   - `local`: the type of `local`, and `localText` its text, with its type, `?` and default.
 *     With a default, `local` is an `AssignmentPattern`.
 * - `{ type: 'RestElement', text }`: `...rest: Type`.
 * - `{ type: 'TSTypeOperator', operator, text, operand }`: a `renders` type.
 *   - `operand`: the type of `typeAnnotation`. Parentheses are a `TSParenthesizedType`.
 *
 * `locate` returns a list, which `expected` describes in order: `components(ast)` finds each
 * `ComponentDeclaration`, and `renders_types(ast)` each render type, both in source order.
 * `expected: []` says that the source parses and that the words in it are names.
 *
 * Negative cases carry `errors`, a list of `{ code, message, start, end }` with the offsets of each
 * reported range in `source`. A parse that throws its first error throws the first of the list,
 * with the same code and start. A parse that collects its errors records them in this order, and:
 *
 * - With `expected`, it reads on after them, and `expected` is the tree that it returns.
 * - Without `expected`, it stops at the last one, which it throws, and returns no tree.
 *
 * @typedef {{
 *   type: 'ComponentParameter',
 *   text: string,
 *   name: string,
 *   local: 'Identifier' | 'ObjectPattern' | 'ArrayPattern' | 'AssignmentPattern',
 *   localText: string,
 *   shorthand: boolean,
 * } | { type: 'RestElement', text: string }} ParameterShape
 * @typedef {{
 *   type: 'TSTypeOperator',
 *   operator: 'renders' | 'renders?' | 'renders*',
 *   text: string,
 *   operand: string,
 * }} RendersShape
 * @typedef {{
 *   type: 'ComponentDeclaration',
 *   text: string,
 *   name: string,
 *   typeParameters: string | null,
 *   params: ParameterShape[],
 *   rendersType: RendersShape | null,
 *   body: 'BlockStatement' | 'JSXCodeBlock',
 * }} ComponentShape
 *
 * The parsed `Program` is walked untyped on purpose: the table must not depend on one parser's AST
 * typings.
 * @typedef {(ast: any) => any[]} Locate
 * @typedef {{ code: string, message: string, start: number, end: number }} ExpectedError
 * @typedef {{
 *   name: string,
 *   source: string,
 *   filename?: string,
 *   locate: Locate,
 *   expected: ComponentShape[] | RendersShape[],
 *   errors?: undefined,
 * }} PositiveCase
 * @typedef {{
 *   name: string,
 *   source: string,
 *   filename?: string,
 *   locate: Locate,
 *   errors: ExpectedError[],
 *   expected?: ComponentShape[] | RendersShape[],
 * }} NegativeCase
 * @typedef {PositiveCase | NegativeCase} ComponentSyntaxCase
 */

/**
 * Every node of `ast` that `match` accepts, by where it starts.
 *
 * @param {any} ast
 * @param {(node: any) => boolean} match
 * @returns {any[]}
 */
function find_all(ast, match) {
	/** @type {any[]} */
	const found = [];
	/** @param {any} value */
	const visit = (value) => {
		if (value === null || typeof value !== 'object') return;
		if (Array.isArray(value)) return value.forEach(visit);
		if (typeof value.type === 'string' && match(value)) found.push(value);
		for (const key of Object.keys(value)) {
			if (key !== 'metadata' && key !== 'loc' && key !== 'parent') visit(value[key]);
		}
	};
	visit(ast.body);
	return found.sort((a, b) => a.start - b.start);
}

/** @type {Locate} */
const components = (ast) => find_all(ast, (node) => node.type === 'ComponentDeclaration');

/** @type {Locate} */
const renders_types = (ast) =>
	find_all(ast, (node) => node.type === 'TSTypeOperator' && /^renders[?*]?$/.test(node.operator));

/**
 * @param {string} text
 * @param {{
 *   name: string,
 *   typeParameters?: string | null,
 *   params?: ParameterShape[],
 *   rendersType?: RendersShape | null,
 *   body: 'BlockStatement' | 'JSXCodeBlock',
 * }} shape
 * @returns {ComponentShape}
 */
const component = (
	text,
	{ name, typeParameters = null, params = [], rendersType = null, body },
) => ({
	type: 'ComponentDeclaration',
	text,
	name,
	typeParameters,
	params,
	rendersType,
	body,
});

/**
 * A prop the body reads by its own name: `name: Type`.
 *
 * @param {string} text
 * @param {string} name
 * @param {'Identifier' | 'AssignmentPattern'} [local]
 * @returns {ParameterShape}
 */
const prop = (text, name, local = 'Identifier') => ({
	type: 'ComponentParameter',
	text,
	name,
	local,
	localText: text,
	shorthand: true,
});

/**
 * A prop with `as`: `name as local: Type`.
 *
 * @param {string} text
 * @param {string} name
 * @param {string} localText
 * @param {'Identifier' | 'ObjectPattern' | 'ArrayPattern' | 'AssignmentPattern'} [local]
 * @returns {ParameterShape}
 */
const prop_as = (text, name, localText, local = 'Identifier') => ({
	type: 'ComponentParameter',
	text,
	name,
	local,
	localText,
	shorthand: false,
});

/**
 * @param {string} text
 * @returns {ParameterShape}
 */
const rest = (text) => ({ type: 'RestElement', text });

/**
 * @param {'renders' | 'renders?' | 'renders*'} operator
 * @param {string} text
 * @param {string} [operand]
 * @returns {RendersShape}
 */
const renders = (operator, text, operand = 'TSTypeReference') => ({
	type: 'TSTypeOperator',
	operator,
	text,
	operand,
});

/**
 * @param {string} code
 * @param {string} message
 * @param {number} start
 * @param {number} end
 * @returns {ExpectedError}
 */
const error = (code, message, start, end) => ({ code, message, start, end });

/** @param {string} name */
const small_letter = (name) =>
	`A component's name starts with a capital letter, and '${name}' doesn't.`;
const RETURN_TYPE =
	"A component has no return type. To say what it renders, write 'renders Header' after its parameters, without a colon.";
const NOT_A_PROP =
	"Each parameter of a component is one prop. Write 'title: string' for a 'title' prop, or 'range as { min, max }: Range' to destructure one.";
const NO_TYPE = 'A component parameter needs a type.';
const OPERAND =
	"'renders' takes a component's name, a type parameter, 'svg', or a union of these in parentheses.";

/** @type {ComponentSyntaxCase[]} */
export const COMPONENT_SYNTAX_CASES = [
	// Declarations.
	{
		name: 'Declarations: each kind of parameter',
		source:
			"component Field(\n\tlabel: string,\n\thint?: string,\n\tsize: 'm' | 'l' = 'm',\n\t'aria-label' as ariaLabel?: string,\n\tclass as className: string = '',\n\trange as { min, max }: Range,\n\tpair as [first, second]: Pair = [1, 2],\n\t...rest: InputProps\n) { return null; }",
		locate: components,
		expected: [
			component(
				"component Field(\n\tlabel: string,\n\thint?: string,\n\tsize: 'm' | 'l' = 'm',\n\t'aria-label' as ariaLabel?: string,\n\tclass as className: string = '',\n\trange as { min, max }: Range,\n\tpair as [first, second]: Pair = [1, 2],\n\t...rest: InputProps\n) { return null; }",
				{
					name: 'Field',
					params: [
						prop('label: string', 'label'),
						prop('hint?: string', 'hint'),
						prop("size: 'm' | 'l' = 'm'", 'size', 'AssignmentPattern'),
						prop_as("'aria-label' as ariaLabel?: string", "'aria-label'", 'ariaLabel?: string'),
						prop_as(
							"class as className: string = ''",
							'class',
							"className: string = ''",
							'AssignmentPattern',
						),
						prop_as(
							'range as { min, max }: Range',
							'range',
							'{ min, max }: Range',
							'ObjectPattern',
						),
						prop_as(
							'pair as [first, second]: Pair = [1, 2]',
							'pair',
							'[first, second]: Pair = [1, 2]',
							'AssignmentPattern',
						),
						rest('...rest: InputProps'),
					],
					body: 'BlockStatement',
				},
			),
		],
	},
	{
		name: 'Declarations: no parameters and a `@{ … }` body',
		source: 'component A() @{ <a /> }',
		locate: components,
		expected: [component('component A() @{ <a /> }', { name: 'A', body: 'JSXCodeBlock' })],
	},
	{
		name: 'Declarations: a `{ … }` body',
		source: 'component A() { return <a />; }',
		locate: components,
		expected: [component('component A() { return <a />; }', { name: 'A', body: 'BlockStatement' })],
	},
	{
		name: 'Declarations: a clause before `{`',
		source: 'component A() renders B { return <B />; }',
		locate: components,
		expected: [
			component('component A() renders B { return <B />; }', {
				name: 'A',
				rendersType: renders('renders', 'renders B'),
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Declarations: a clause before `@{`',
		source: 'component A() renders B @{ <B /> }',
		locate: components,
		expected: [
			component('component A() renders B @{ <B /> }', {
				name: 'A',
				rendersType: renders('renders', 'renders B'),
				body: 'JSXCodeBlock',
			}),
		],
	},
	{
		name: 'Declarations: type parameters',
		source: 'component A<const T extends B, U = T,>(a: T[], b?: U,) renders T { return a; }',
		locate: components,
		expected: [
			component('component A<const T extends B, U = T,>(a: T[], b?: U,) renders T { return a; }', {
				name: 'A',
				typeParameters: '<const T extends B, U = T,>',
				params: [prop('a: T[]', 'a'), prop('b?: U', 'b')],
				rendersType: renders('renders', 'renders T'),
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Declarations: an export',
		source: 'export component A() @{ <a /> }',
		locate: components,
		expected: [component('component A() @{ <a /> }', { name: 'A', body: 'JSXCodeBlock' })],
	},
	{
		name: 'Declarations: a default export',
		source: 'export default component A() @{ <a /> }',
		locate: components,
		expected: [component('component A() @{ <a /> }', { name: 'A', body: 'JSXCodeBlock' })],
	},
	{
		name: 'Declarations: a component in a function',
		source: 'function f() { component A() @{ <a /> } return A; }',
		locate: components,
		expected: [component('component A() @{ <a /> }', { name: 'A', body: 'JSXCodeBlock' })],
	},
	{
		name: 'Declarations: a component in a component',
		source: 'component F() @{ component A(b: T) @{ <a /> } <A b={1} /> }',
		locate: components,
		expected: [
			component('component F() @{ component A(b: T) @{ <a /> } <A b={1} /> }', {
				name: 'F',
				body: 'JSXCodeBlock',
			}),
			component('component A(b: T) @{ <a /> }', {
				name: 'A',
				params: [prop('b: T', 'b')],
				body: 'JSXCodeBlock',
			}),
		],
	},
	{
		name: 'Declarations: a component in a `case`',
		source: 'switch (x) { case 1: component A() @{ <a /> } }',
		locate: components,
		expected: [component('component A() @{ <a /> }', { name: 'A', body: 'JSXCodeBlock' })],
	},
	{
		name: 'Declarations: a component in a namespace',
		source: 'namespace N { export component A() @{ <a /> } }',
		locate: components,
		expected: [component('component A() @{ <a /> }', { name: 'A', body: 'JSXCodeBlock' })],
	},
	{
		name: 'Declarations: an optional parameter before a required one',
		source: 'component A(b?: T, c: U) {}',
		locate: components,
		expected: [
			component('component A(b?: T, c: U) {}', {
				name: 'A',
				params: [prop('b?: T', 'b'), prop('c: U', 'c')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Declarations: a capital letter outside ASCII',
		source: 'component Élan() {}',
		locate: components,
		expected: [component('component Élan() {}', { name: 'Élan', body: 'BlockStatement' })],
	},
	{
		name: 'Declarations: a comment between any two tokens',
		source:
			'component /*1*/ A /*2*/ ( /*3*/ a /*4*/ as /*5*/ b /*6*/ ? /*7*/ : T /*8*/ = /*9*/ 1 /*a*/ ) /*b*/ renders /*c*/ B /*d*/ {}',
		locate: components,
		expected: [
			component(
				'component /*1*/ A /*2*/ ( /*3*/ a /*4*/ as /*5*/ b /*6*/ ? /*7*/ : T /*8*/ = /*9*/ 1 /*a*/ ) /*b*/ renders /*c*/ B /*d*/ {}',
				{
					name: 'A',
					params: [
						prop_as(
							'a /*4*/ as /*5*/ b /*6*/ ? /*7*/ : T /*8*/ = /*9*/ 1',
							'a',
							'b /*6*/ ? /*7*/ : T /*8*/ = /*9*/ 1',
							'AssignmentPattern',
						),
					],
					rendersType: renders('renders', 'renders /*c*/ B'),
					body: 'BlockStatement',
				},
			),
		],
	},
	{
		name: 'Declarations: a byte order mark before it',
		source: '\uFEFFcomponent A() @{ <a /> }',
		locate: components,
		expected: [component('component A() @{ <a /> }', { name: 'A', body: 'JSXCodeBlock' })],
	},
	{
		name: 'Declarations: a space outside ASCII between other tokens',
		source:
			'export\u00A0component A(a\u00A0as\u00A0b?\u00A0:\u00A0T,\u00A0c: U)\u00A0renders B\u00A0{}',
		locate: components,
		expected: [
			component('component A(a\u00A0as\u00A0b?\u00A0:\u00A0T,\u00A0c: U)\u00A0renders B\u00A0{}', {
				name: 'A',
				params: [
					prop_as('a\u00A0as\u00A0b?\u00A0:\u00A0T', 'a', 'b?\u00A0:\u00A0T'),
					prop('c: U', 'c'),
				],
				rendersType: renders('renders', 'renders B'),
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Declarations: a property with the name of a declaration before it',
		source: 'a.let\ncomponent A() {}\na.import\ncomponent B() {}',
		locate: components,
		expected: [
			component('component A() {}', { name: 'A', body: 'BlockStatement' }),
			component('component B() {}', { name: 'B', body: 'BlockStatement' }),
		],
	},
	{
		name: 'Declarations: a comment that ends in a word before it',
		source: 'a // import\ntype\ncomponent A() {}',
		locate: components,
		expected: [component('component A() {}', { name: 'A', body: 'BlockStatement' })],
	},
	{
		name: 'Declarations: line breaks after the parameters',
		source: 'component A()\n\trenders\n\tB\n@{ <B /> }',
		locate: components,
		expected: [
			component('component A()\n\trenders\n\tB\n@{ <B /> }', {
				name: 'A',
				rendersType: renders('renders', 'renders\n\tB'),
				body: 'JSXCodeBlock',
			}),
		],
	},
	{
		name: 'Declarations: text outside ASCII before and in it',
		source:
			"const s = '😀é'; component Ünit('é😀' as é?: string = '😀') renders Élan { return '😀'; }",
		locate: components,
		expected: [
			component("component Ünit('é😀' as é?: string = '😀') renders Élan { return '😀'; }", {
				name: 'Ünit',
				params: [
					prop_as("'é😀' as é?: string = '😀'", "'é😀'", "é?: string = '😀'", 'AssignmentPattern'),
				],
				rendersType: renders('renders', 'renders Élan'),
				body: 'BlockStatement',
			}),
		],
	},
	// Parameters.
	{
		name: 'Parameters: every reserved word as a prop, with `as`',
		source:
			'component A(class as a: T, for as b: T, default as c: T, new as d?: T, null as e: T) {}',
		locate: components,
		expected: [
			component(
				'component A(class as a: T, for as b: T, default as c: T, new as d?: T, null as e: T) {}',
				{
					name: 'A',
					params: [
						prop_as('class as a: T', 'class', 'a: T'),
						prop_as('for as b: T', 'for', 'b: T'),
						prop_as('default as c: T', 'default', 'c: T'),
						prop_as('new as d?: T', 'new', 'd?: T'),
						prop_as('null as e: T', 'null', 'e: T'),
					],
					body: 'BlockStatement',
				},
			),
		],
	},
	{
		name: 'Parameters: `as`, `renders` and `component` as props',
		source: 'component A(as: T, renders: T, component: T) {}',
		locate: components,
		expected: [
			component('component A(as: T, renders: T, component: T) {}', {
				name: 'A',
				params: [
					prop('as: T', 'as'),
					prop('renders: T', 'renders'),
					prop('component: T', 'component'),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: `as as as`',
		source: 'component A(as as as: T) {}',
		locate: components,
		expected: [
			component('component A(as as as: T) {}', {
				name: 'A',
				params: [prop_as('as as as: T', 'as', 'as: T')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: `as` as a prop and a pattern',
		source: 'component A(as as { b }: T, renders as [c]: T) {}',
		locate: components,
		expected: [
			component('component A(as as { b }: T, renders as [c]: T) {}', {
				name: 'A',
				params: [
					prop_as('as as { b }: T', 'as', '{ b }: T', 'ObjectPattern'),
					prop_as('renders as [c]: T', 'renders', '[c]: T', 'ArrayPattern'),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: `async`, `of`, `type` and `readonly` as props',
		source: 'component A(async: T, of: T, type: T, readonly: T) {}',
		locate: components,
		expected: [
			component('component A(async: T, of: T, type: T, readonly: T) {}', {
				name: 'A',
				params: [
					prop('async: T', 'async'),
					prop('of: T', 'of'),
					prop('type: T', 'type'),
					prop('readonly: T', 'readonly'),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: quotes of either kind',
		source: 'component A("data-id" as id: string, \'b\' as b: T) {}',
		locate: components,
		expected: [
			component('component A("data-id" as id: string, \'b\' as b: T) {}', {
				name: 'A',
				params: [
					prop_as('"data-id" as id: string', '"data-id"', 'id: string'),
					prop_as("'b' as b: T", "'b'", 'b: T'),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: an escape in a name',
		source: "component A(a\\u0062: T, 'c\\x64' as cd: T) {}",
		locate: components,
		expected: [
			component("component A(a\\u0062: T, 'c\\x64' as cd: T) {}", {
				name: 'A',
				params: [
					prop('a\\u0062: T', 'a\\u0062'),
					prop_as("'c\\x64' as cd: T", "'c\\x64'", 'cd: T'),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: defaults that hold brackets, commas and arrows',
		source: 'component A(a: F = (x, y) => ({ x, y }), b: T = [1, 2][0], c: G = <T,>(z: T) => z) {}',
		locate: components,
		expected: [
			component(
				'component A(a: F = (x, y) => ({ x, y }), b: T = [1, 2][0], c: G = <T,>(z: T) => z) {}',
				{
					name: 'A',
					params: [
						prop('a: F = (x, y) => ({ x, y })', 'a', 'AssignmentPattern'),
						prop('b: T = [1, 2][0]', 'b', 'AssignmentPattern'),
						prop('c: G = <T,>(z: T) => z', 'c', 'AssignmentPattern'),
					],
					body: 'BlockStatement',
				},
			),
		],
	},
	{
		name: 'Parameters: a default after a type that ends in `>`',
		source: 'component A(a: Map<K, V>= x, b: Set<Array<T>>= y) {}',
		locate: components,
		expected: [
			component('component A(a: Map<K, V>= x, b: Set<Array<T>>= y) {}', {
				name: 'A',
				params: [
					prop('a: Map<K, V>= x', 'a', 'AssignmentPattern'),
					prop('b: Set<Array<T>>= y', 'b', 'AssignmentPattern'),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: a function type, a conditional type and an object type',
		source: 'component A(a: (b: T) => U, c: X extends Y ? P : Q, d: { e: T; f?: U }) {}',
		locate: components,
		expected: [
			component('component A(a: (b: T) => U, c: X extends Y ? P : Q, d: { e: T; f?: U }) {}', {
				name: 'A',
				params: [
					prop('a: (b: T) => U', 'a'),
					prop('c: X extends Y ? P : Q', 'c'),
					prop('d: { e: T; f?: U }', 'd'),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: a default inside a pattern',
		source: 'component A(a as { b = 1, c: { d } = {}, ...e }: T) {}',
		locate: components,
		expected: [
			component('component A(a as { b = 1, c: { d } = {}, ...e }: T) {}', {
				name: 'A',
				params: [
					prop_as(
						'a as { b = 1, c: { d } = {}, ...e }: T',
						'a',
						'{ b = 1, c: { d } = {}, ...e }: T',
						'ObjectPattern',
					),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: a rest parameter that is a pattern',
		source: 'component A(a: T, ...{ b, ...c }: P) {}',
		locate: components,
		expected: [
			component('component A(a: T, ...{ b, ...c }: P) {}', {
				name: 'A',
				params: [prop('a: T', 'a'), rest('...{ b, ...c }: P')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Parameters: a trailing comma',
		source: 'component A(a: T,) {}',
		locate: components,
		expected: [
			component('component A(a: T,) {}', {
				name: 'A',
				params: [prop('a: T', 'a')],
				body: 'BlockStatement',
			}),
		],
	},
	// `component` as a name.
	{
		name: '`component` as a name: a call',
		source: 'component(x);',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a call with type arguments',
		source: 'component<T>(x);',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a call before a block',
		source: 'component(x)\n{}',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a variable',
		source: 'const component = 1; component = 2; component++;',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a function, a class and a type',
		source:
			'function component() {} class C { component() {} } type T = component; interface I { component: 1 }',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: the end of a line',
		source: 'component\nFoo(a);',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: an operand of `as` and `satisfies`',
		source: 'component as Foo; component satisfies Foo;',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: an operand of `in` and `instanceof`',
		source: 'component in x; component instanceof X;',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: the binding of a `for`',
		source: 'for (component of x) {} for (component in x) {}',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a label',
		source: 'component: for (;;) { break component; }',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a member',
		source: 'a.component; ({ component, b: component }); component.Foo; component`x`;',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a tag and an attribute',
		source: '<component.Foo component={1}><component /></component.Foo>;',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: text',
		source: 'function F() @{ <p>component Foo(a: string)</p> }',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a string, a template and a comment',
		source: "'component Foo() {}'; `component Foo() {}`; // component Foo() {}",
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a default export',
		source: 'export default component;',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a default export of a call',
		source: 'export default component(x);',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: an import and an export',
		source: "import component from 'a'; import { component as b } from 'a'; export { component };",
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: an escaped `component`',
		source: 'c\\u006fmponent;',
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: the binding of an import on the next line',
		source: "import type\ncomponent from 'a';",
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: a comment before the binding of an import',
		source: "import /* a */ type // b\ncomponent from 'a';",
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: the binding of a namespace import on the next line',
		source: "import * as\ncomponent from 'a';",
		locate: components,
		expected: [],
	},
	{
		name: '`component` as a name: the name of a class on the next line',
		source: 'class\ncomponent implements A {}',
		locate: components,
		expected: [],
	},
	// Other files.
	{
		name: 'Other files: a call in a `.tsx` file',
		source: 'component(x);',
		filename: 'App.tsx',
		locate: components,
		expected: [],
	},
	{
		name: 'Other files: a type in a `.ts` file',
		source: 'type T = renders; type U = component;',
		filename: 'App.ts',
		locate: components,
		expected: [],
	},
	// Render types.
	{
		name: 'Render types: a component',
		source: 'type T = renders A;',
		locate: renders_types,
		expected: [renders('renders', 'renders A')],
	},
	{
		name: 'Render types: a member name',
		source: 'type T = renders ui.Header;',
		locate: renders_types,
		expected: [renders('renders', 'renders ui.Header')],
	},
	{
		name: 'Render types: none or one',
		source: 'type T = renders? A;',
		locate: renders_types,
		expected: [renders('renders?', 'renders? A')],
	},
	{
		name: 'Render types: any number',
		source: 'type T = renders* A;',
		locate: renders_types,
		expected: [renders('renders*', 'renders* A')],
	},
	{
		name: 'Render types: a union',
		source: 'type T = renders (A | B);',
		locate: renders_types,
		expected: [renders('renders', 'renders (A | B)', 'TSParenthesizedType')],
	},
	{
		name: 'Render types: a union with a leading `|`',
		source: "type T = renders* (| A | ui.B | 'svg');",
		locate: renders_types,
		expected: [renders('renders*', "renders* (| A | ui.B | 'svg')", 'TSParenthesizedType')],
	},
	{
		name: 'Render types: parentheses in parentheses',
		source: 'type T = renders ((A) | (B | C));',
		locate: renders_types,
		expected: [renders('renders', 'renders ((A) | (B | C))', 'TSParenthesizedType')],
	},
	{
		name: 'Render types: a `(` straight after it',
		source: 'type T = renders*(A | B); type U = renders?(A); type V = renders(A);',
		locate: renders_types,
		expected: [
			renders('renders*', 'renders*(A | B)', 'TSParenthesizedType'),
			renders('renders?', 'renders?(A)', 'TSParenthesizedType'),
			renders('renders', 'renders(A)', 'TSParenthesizedType'),
		],
	},
	{
		name: 'Render types: an `<svg>`',
		source: 'type T = renders \'svg\'; type U = renders? "svg";',
		locate: renders_types,
		expected: [
			renders('renders', "renders 'svg'", 'TSLiteralType'),
			renders('renders?', 'renders? "svg"', 'TSLiteralType'),
		],
	},
	{
		name: 'Render types: one side of a union',
		source: 'type T = renders A | B | renders? C;',
		locate: renders_types,
		expected: [renders('renders', 'renders A'), renders('renders?', 'renders? C')],
	},
	{
		name: 'Render types: one side of an intersection',
		source: 'type T = renders A & B;',
		locate: renders_types,
		expected: [renders('renders', 'renders A')],
	},
	{
		name: 'Render types: the test of a condition',
		source: 'type T = renders A extends B ? 1 : 2;',
		locate: renders_types,
		expected: [renders('renders', 'renders A')],
	},
	{
		name: 'Render types: a type argument',
		source: 'type T = Array<renders? A>; let x: Map<renders A, renders* B>;',
		locate: renders_types,
		expected: [
			renders('renders?', 'renders? A'),
			renders('renders', 'renders A'),
			renders('renders*', 'renders* B'),
		],
	},
	{
		name: 'Render types: a parenthesized type',
		source: 'type T = (renders? A)[];',
		locate: renders_types,
		expected: [renders('renders?', 'renders? A')],
	},
	{
		name: 'Render types: what a condition tests for, in parentheses',
		source: 'type T = X extends (renders? A) ? 1 : 2;',
		locate: renders_types,
		expected: [renders('renders?', 'renders? A')],
	},
	{
		name: 'Render types: what a condition tests for, without `?`',
		source: 'type T = X extends renders A ? 1 : 2; type U = X extends renders* A ? 1 : 2;',
		locate: renders_types,
		expected: [renders('renders', 'renders A'), renders('renders*', 'renders* A')],
	},
	{
		name: 'Render types: a branch of a condition',
		source: 'type T = X extends Y ? renders? A : renders* B;',
		locate: renders_types,
		expected: [renders('renders?', 'renders? A'), renders('renders*', 'renders* B')],
	},
	{
		name: 'Render types: a property, an index signature and a method',
		source: 'type P = { a?: renders* A; [k: string]: renders B; c(): renders? C };',
		locate: renders_types,
		expected: [
			renders('renders*', 'renders* A'),
			renders('renders', 'renders B'),
			renders('renders?', 'renders? C'),
		],
	},
	{
		name: 'Render types: a tuple',
		source: 'type T = [renders A, renders? B, c?: renders* C, ...(renders D)[]];',
		locate: renders_types,
		expected: [
			renders('renders', 'renders A'),
			renders('renders?', 'renders? B'),
			renders('renders*', 'renders* C'),
			renders('renders', 'renders D'),
		],
	},
	{
		name: 'Render types: a mapped type',
		source: 'type T = { [K in X]: renders? A };',
		locate: renders_types,
		expected: [renders('renders?', 'renders? A')],
	},
	{
		name: 'Render types: a function type',
		source: 'type F = (a: renders A) => renders? B;',
		locate: renders_types,
		expected: [renders('renders', 'renders A'), renders('renders?', 'renders? B')],
	},
	{
		name: 'Render types: an interface and a class',
		source:
			'interface I { a: renders A } class C<T extends renders B> { d: renders* D; e(): renders E { return 1; } }',
		locate: renders_types,
		expected: [
			renders('renders', 'renders A'),
			renders('renders', 'renders B'),
			renders('renders*', 'renders* D'),
			renders('renders', 'renders E'),
		],
	},
	{
		name: 'Render types: a variable, a parameter and a return type',
		source:
			'let a: renders A = 1; function f(b: renders? B): renders* C { return 1; } const g = (d: renders D): renders E => 1;',
		locate: renders_types,
		expected: [
			renders('renders', 'renders A'),
			renders('renders?', 'renders? B'),
			renders('renders*', 'renders* C'),
			renders('renders', 'renders D'),
			renders('renders', 'renders E'),
		],
	},
	{
		name: 'Render types: a cast',
		source: 'x as renders A; x satisfies renders (B); y as renders? C; z as renders* D;',
		locate: renders_types,
		expected: [
			renders('renders', 'renders A'),
			renders('renders', 'renders (B)', 'TSParenthesizedType'),
			renders('renders?', 'renders? C'),
			renders('renders*', 'renders* D'),
		],
	},
	{
		name: 'Render types: type arguments of a call',
		source: 'f<renders A>(x); new G<renders? B>();',
		locate: renders_types,
		expected: [renders('renders', 'renders A'), renders('renders?', 'renders? B')],
	},
	{
		name: 'Render types: a default of a type parameter',
		source: 'type T<U extends renders A = renders? B> = U;',
		locate: renders_types,
		expected: [renders('renders', 'renders A'), renders('renders?', 'renders? B')],
	},
	{
		name: 'Render types: a clause',
		source: 'component A() renders? B @{ <a /> }',
		locate: renders_types,
		expected: [renders('renders?', 'renders? B')],
	},
	{
		name: 'Render types: a clause of any number, in parentheses',
		source: "component A() renders* (B | ui.C | 'svg') @{ <a /> }",
		locate: renders_types,
		expected: [renders('renders*', "renders* (B | ui.C | 'svg')", 'TSParenthesizedType')],
	},
	{
		name: 'Render types: a clause with a `(` straight after it',
		source: 'component A() renders(B) {}',
		locate: renders_types,
		expected: [renders('renders', 'renders(B)', 'TSParenthesizedType')],
	},
	{
		name: 'Render types: a clause over lines',
		source: 'component A()\n\trenders\n\tB\n@{ <a /> }',
		locate: renders_types,
		expected: [renders('renders', 'renders\n\tB')],
	},
	{
		name: 'Render types: a clause of `T`, and a prop',
		source:
			'component A<T extends renders B>(b: renders? T, c as { d }: renders C) renders T @{ <a /> }',
		locate: renders_types,
		expected: [
			renders('renders', 'renders B'),
			renders('renders?', 'renders? T'),
			renders('renders', 'renders C'),
			renders('renders', 'renders T'),
		],
	},
	{
		name: 'Render types: a clause of a component called `renders`',
		source: 'component A() renders renders {} ',
		locate: renders_types,
		expected: [renders('renders', 'renders renders')],
	},
	{
		name: 'Render types: a component called `component`',
		source: 'type T = renders component; type U = renders? async;',
		locate: renders_types,
		expected: [renders('renders', 'renders component'), renders('renders?', 'renders? async')],
	},
	{
		name: 'Render types: a comment before the operand',
		source: 'type T = renders /* a */ A; type U = renders? /* b */ B;',
		locate: renders_types,
		expected: [renders('renders', 'renders /* a */ A'), renders('renders?', 'renders? /* b */ B')],
	},
	// `renders` as a name.
	{
		name: '`renders` as a name: a type',
		source: 'type T = renders; type U = renders[]; type V = renders | null; type W = renders & A;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: its type arguments',
		source: 'type T = renders<string>;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a member of it',
		source: 'type T = renders.Header; type U = typeof renders;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a tuple element',
		source: 'type T = [renders?]; type U = [renders?: string]; type V = [A, renders?];',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a parameter',
		source:
			'type F = (renders: number) => number; type G = (renders?: number) => 1; type H = (renders?) => 1;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a function',
		source:
			'const a = renders => 1; const b = (renders): number => 1; const c = (renders?: T) => 1;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a property',
		source:
			'type P = { renders: Header; renders?: number }; type Q = { renders?(): void; renders<T>(): T };',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a condition',
		source: 'type T = renders extends string ? 1 : 2;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: what a condition tests for',
		source: 'type T = X extends renders ? A : B;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: what a condition tests for, before `?`',
		source: 'type T = X extends renders? A : B;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a type predicate',
		source:
			'function f(renders: unknown): renders is string { return true; } function g(renders: any): asserts renders {}',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a cast before `?`',
		source: 'const y = x as renders ? 1 : 2;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a type before a line break',
		source: 'let x: renders\nFoo();',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a type before a line break and a string',
		source: "type T = renders\n'svg';",
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a type parameter',
		source: 'type T<renders> = renders; function f<renders extends A>(a: renders) {}',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: an expression',
		source: 'renders(a); renders * a; renders ? a : b; renders[0]; new renders(a); renders`a`;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a conditional with calls',
		source: 'const a = b ? renders(c) : renders * (d);',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: a comparison and a cast',
		source: 'a < renders; b > (c); x as renders; (y as renders) < z;',
		locate: renders_types,
		expected: [],
	},
	{
		name: '`renders` as a name: the `renders` of an object and an element',
		source: '({ renders, a: renders(b) }); <renders.A renders={renders} />;',
		locate: renders_types,
		expected: [],
	},
	// Mistakes in a declaration that a parse can read on after.
	{
		name: 'Mistakes in a declaration that a parse can read on after: a name with a small letter',
		source: 'component foo() {}',
		locate: components,
		errors: [error('TSRX4004', small_letter('foo'), 10, 13)],
		expected: [component('component foo() {}', { name: 'foo', body: 'BlockStatement' })],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: a name that starts with `_`',
		source: 'component _Foo() {} component $Foo() {}',
		locate: components,
		errors: [
			error('TSRX4004', small_letter('_Foo'), 10, 14),
			error('TSRX4004', small_letter('$Foo'), 30, 34),
		],
		expected: [
			component('component _Foo() {}', { name: '_Foo', body: 'BlockStatement' }),
			component('component $Foo() {}', { name: '$Foo', body: 'BlockStatement' }),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: a parameter without a type',
		source: 'component Foo(a) {}',
		locate: components,
		errors: [error('TSRX4005', NO_TYPE, 14, 15)],
		expected: [
			component('component Foo(a) {}', {
				name: 'Foo',
				params: [prop('a', 'a')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: a default without a type',
		source: 'component Foo(a = 1, b as c = 2) {}',
		locate: components,
		errors: [error('TSRX4005', NO_TYPE, 14, 15), error('TSRX4005', NO_TYPE, 26, 27)],
		expected: [
			component('component Foo(a = 1, b as c = 2) {}', {
				name: 'Foo',
				params: [
					prop('a = 1', 'a', 'AssignmentPattern'),
					prop_as('b as c = 2', 'b', 'c = 2', 'AssignmentPattern'),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: an optional parameter without a type',
		source: 'component Foo(a?) {}',
		locate: components,
		errors: [error('TSRX4005', NO_TYPE, 14, 16)],
		expected: [
			component('component Foo(a?) {}', {
				name: 'Foo',
				params: [prop('a?', 'a')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: a rest parameter without a type',
		source: 'component Foo(...rest) {}',
		locate: components,
		errors: [error('TSRX4005', NO_TYPE, 14, 21)],
		expected: [
			component('component Foo(...rest) {}', {
				name: 'Foo',
				params: [rest('...rest')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: a pattern without a type',
		source: 'component Foo(a as { b }) {}',
		locate: components,
		errors: [error('TSRX4005', NO_TYPE, 19, 24)],
		expected: [
			component('component Foo(a as { b }) {}', {
				name: 'Foo',
				params: [prop_as('a as { b }', 'a', '{ b }', 'ObjectPattern')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: a prop that is there twice',
		source: 'component Foo(a: T, a as b: T) {}',
		locate: components,
		errors: [error('TSRX4005', "The component already has a prop named 'a'.", 20, 21)],
		expected: [
			component('component Foo(a: T, a as b: T) {}', {
				name: 'Foo',
				params: [prop('a: T', 'a'), prop_as('a as b: T', 'a', 'b: T')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: a prop that is there twice, once quoted',
		source: "component Foo(a: T, 'a' as b: T, a as c: T) {}",
		locate: components,
		errors: [
			error('TSRX4005', "The component already has a prop named 'a'.", 20, 23),
			error('TSRX4005', "The component already has a prop named 'a'.", 33, 34),
		],
		expected: [
			component("component Foo(a: T, 'a' as b: T, a as c: T) {}", {
				name: 'Foo',
				params: [
					prop('a: T', 'a'),
					prop_as("'a' as b: T", "'a'", 'b: T'),
					prop_as('a as c: T', 'a', 'c: T'),
				],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: an optional pattern',
		source: 'component Foo(a as { b }?: T) {}',
		locate: components,
		errors: [
			error(
				'TS2463',
				'A binding pattern parameter cannot be optional in an implementation signature.',
				19,
				20,
			),
		],
		expected: [
			component('component Foo(a as { b }?: T) {}', {
				name: 'Foo',
				params: [prop_as('a as { b }?: T', 'a', '{ b }?: T', 'ObjectPattern')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: a clause with nothing to render',
		source: 'component Foo() renders null {}',
		locate: components,
		errors: [error('TSRX4006', OPERAND, 24, 28)],
		expected: [
			component('component Foo() renders null {}', {
				name: 'Foo',
				rendersType: renders('renders', 'renders null', 'TSNullKeyword'),
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Mistakes in a declaration that a parse can read on after: several mistakes',
		source: "component foo(a, 'x' as b: T, x as c: T) renders null {} const after = 1;",
		locate: components,
		errors: [
			error('TSRX4004', small_letter('foo'), 10, 13),
			error('TSRX4005', NO_TYPE, 14, 15),
			error('TSRX4005', "The component already has a prop named 'x'.", 30, 31),
			error('TSRX4006', OPERAND, 49, 53),
		],
		expected: [
			component("component foo(a, 'x' as b: T, x as c: T) renders null {}", {
				name: 'foo',
				params: [
					prop('a', 'a'),
					prop_as("'x' as b: T", "'x'", 'b: T'),
					prop_as('x as c: T', 'x', 'c: T'),
				],
				rendersType: renders('renders', 'renders null', 'TSNullKeyword'),
				body: 'BlockStatement',
			}),
		],
	},
	// Mistakes in a declaration that end the parse.
	{
		name: 'Mistakes in a declaration that end the parse: `async`',
		source: 'async component Foo() {}',
		locate: components,
		errors: [error('TSRX4004', "'async' can't be used on a component.", 0, 5)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: `declare`',
		source: 'declare component Foo() {}',
		locate: components,
		errors: [error('TSRX4004', "'declare' can't be used on a component.", 0, 7)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: `async` after `export`',
		source: 'export async component Foo() {}',
		locate: components,
		errors: [error('TSRX4004', "'async' can't be used on a component.", 7, 12)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: `declare` after `export`',
		source: 'export declare component Foo() {}',
		locate: components,
		errors: [error('TSRX4004', "'declare' can't be used on a component.", 7, 14)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: `async` after `export default`',
		source: 'export default async component Foo() {}',
		locate: components,
		errors: [error('TSRX4004', "'async' can't be used on a component.", 15, 20)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: a return type',
		source: 'component Foo(): Node {}',
		locate: components,
		errors: [error('TSRX4004', RETURN_TYPE, 15, 16)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: a props object',
		source: 'component Foo({ a }: Props) {}',
		locate: components,
		errors: [error('TSRX4005', NOT_A_PROP, 14, 15)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: an array pattern',
		source: 'component Foo([a]: Props) {}',
		locate: components,
		errors: [error('TSRX4005', NOT_A_PROP, 14, 15)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: a quoted name without `as`',
		source: "component Foo('a-b': string) {}",
		locate: components,
		errors: [
			error(
				'TSRX4005',
				"'a-b' can't be a variable's name. Name the variable with 'as': 'a-b' as name.",
				14,
				20,
			),
		],
	},
	{
		name: 'Mistakes in a declaration that end the parse: a reserved word without `as`',
		source: 'component Foo(class: string) {}',
		locate: components,
		errors: [
			error(
				'TSRX4005',
				"'class' can't be a variable's name. Name the variable with 'as': class as name.",
				14,
				20,
			),
		],
	},
	{
		name: 'Mistakes in a declaration that end the parse: a mistake after one it reads on after',
		source: 'component foo(a, { b }: P) {}',
		locate: components,
		errors: [
			error('TSRX4004', small_letter('foo'), 10, 13),
			error('TSRX4005', NO_TYPE, 14, 15),
			error('TSRX4005', NOT_A_PROP, 17, 18),
		],
	},
	{
		name: 'Mistakes in a declaration that end the parse: a clause without a type',
		source: 'component Foo() renders {}',
		locate: components,
		errors: [error('TSRX4006', OPERAND, 16, 23)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: a clause without a type, before `@{`',
		source: 'component Foo() renders? @{ <a /> }',
		locate: components,
		errors: [error('TSRX4006', OPERAND, 16, 23)],
	},
	{
		name: 'Mistakes in a declaration that end the parse: a union without parentheses',
		source: 'component Foo() renders A | B {}',
		locate: components,
		errors: [
			error(
				'TSRX4006',
				"A union after 'renders' needs parentheses: renders (Header | Banner).",
				26,
				27,
			),
		],
	},
	{
		name: 'Mistakes in a declaration that end the parse: no body',
		source: 'component Foo();',
		locate: components,
		errors: [error('TS1012', 'Unexpected token', 15, 16)],
	},
	// Names that clash.
	{
		name: 'Names that clash: two components',
		source: 'component A() {} component A() {}',
		locate: components,
		errors: [error('TS2300', "Identifier 'A' has already been declared", 27, 28)],
		expected: [
			component('component A() {}', { name: 'A', body: 'BlockStatement' }),
			component('component A() {}', { name: 'A', body: 'BlockStatement' }),
		],
	},
	{
		name: 'Names that clash: a component and a variable',
		source: 'const A = 1; component A() {}',
		locate: components,
		errors: [error('TS2300', "Identifier 'A' has already been declared", 23, 24)],
		expected: [component('component A() {}', { name: 'A', body: 'BlockStatement' })],
	},
	{
		name: 'Names that clash: a parameter and a variable of the body',
		source: 'component A(b: string) { let b = 1; }',
		locate: components,
		errors: [error('TS2300', "Identifier 'b' has already been declared", 29, 30)],
		expected: [
			component('component A(b: string) { let b = 1; }', {
				name: 'A',
				params: [prop('b: string', 'b')],
				body: 'BlockStatement',
			}),
		],
	},
	{
		name: 'Names that clash: two parameters',
		source: 'component A(b: string, c as b: string) {}',
		locate: components,
		errors: [
			error('TS2300', 'Argument name clash', 12, 13),
			error('TS2300', 'Argument name clash', 28, 37),
		],
		expected: [
			component('component A(b: string, c as b: string) {}', {
				name: 'A',
				params: [prop('b: string', 'b'), prop_as('c as b: string', 'c', 'b: string')],
				body: 'BlockStatement',
			}),
		],
	},
	// Mistakes in a render type.
	{
		name: 'Mistakes in a render type: an element',
		source: "type T = renders 'div';",
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 22)],
		expected: [renders('renders', "renders 'div'", 'TSLiteralType')],
	},
	{
		name: 'Mistakes in a render type: `null`',
		source: 'type T = renders null;',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 21)],
		expected: [renders('renders', 'renders null', 'TSNullKeyword')],
	},
	{
		name: 'Mistakes in a render type: `string`',
		source: 'type T = renders? string;',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 18, 24)],
		expected: [renders('renders?', 'renders? string', 'TSStringKeyword')],
	},
	{
		name: 'Mistakes in a render type: a union with `null`',
		source: 'type T = renders (A | null);',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 27)],
		expected: [renders('renders', 'renders (A | null)', 'TSParenthesizedType')],
	},
	{
		name: 'Mistakes in a render type: an array',
		source: 'type T = renders A[];',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 20)],
		expected: [renders('renders', 'renders A[]', 'TSArrayType')],
	},
	{
		name: 'Mistakes in a render type: a type with arguments',
		source: 'type T = renders A<string>;',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 26)],
		expected: [renders('renders', 'renders A<string>')],
	},
	{
		name: 'Mistakes in a render type: another render type',
		source: 'type T = renders renders A;',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 26)],
		expected: [
			renders('renders', 'renders renders A', 'TSTypeOperator'),
			renders('renders', 'renders A'),
		],
	},
	{
		name: 'Mistakes in a render type: a type query',
		source: 'type T = renders typeof A;',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 25)],
		expected: [renders('renders', 'renders typeof A', 'TSTypeQuery')],
	},
	{
		name: 'Mistakes in a render type: an object type',
		source: 'type T = renders ({ a: 1 });',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 27)],
		expected: [renders('renders', 'renders ({ a: 1 })', 'TSParenthesizedType')],
	},
	{
		name: 'Mistakes in a render type: a function type',
		source: 'type T = renders (() => A);',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 26)],
		expected: [renders('renders', 'renders (() => A)', 'TSParenthesizedType')],
	},
	{
		name: 'Mistakes in a render type: a type operator',
		source: 'type T = renders keyof A;',
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 24)],
		expected: [renders('renders', 'renders keyof A', 'TSTypeOperator')],
	},
	{
		name: 'Mistakes in a render type: a member of a type',
		source: "type T = renders A['b'];",
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 23)],
		expected: [renders('renders', "renders A['b']", 'TSIndexedAccessType')],
	},
	{
		name: 'Mistakes in a render type: two in one file',
		source: "type T = renders 'a'; let x: renders* 'b';",
		locate: renders_types,
		errors: [error('TSRX4006', OPERAND, 17, 20), error('TSRX4006', OPERAND, 38, 41)],
		expected: [
			renders('renders', "renders 'a'", 'TSLiteralType'),
			renders('renders*', "renders* 'b'", 'TSLiteralType'),
		],
	},
];
