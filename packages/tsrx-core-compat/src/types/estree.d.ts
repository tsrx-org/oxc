import type {
  BindingIdentifier,
  BindingPattern,
  BindingRestElement,
  FunctionBody,
  IdentifierName,
  Node,
  Span,
  Statement,
  StringLiteral,
  TSType,
  TSTypeParameterDeclaration,
} from "@oxc-project/types";

export * from "@oxc-project/types";

export interface Position {
  line: number;
  column: number;
}

export interface SourceLocation {
  start: Position;
  end: Position;
}

export interface CommentWithLocation {
  type: "Line" | "Block";
  value: string;
  start: number;
  end: number;
  loc: SourceLocation;
  context?: unknown | null;
}

/**
 * `component Name<T>(prop: Type, ...rest: Rest) renders Other { }`, in a `.tsrx` file. The names
 * are those of `@tsrx/core` and of Flow's ESTree.
 */
export interface ComponentDeclaration extends Span {
  type: "ComponentDeclaration";
  id: BindingIdentifier;
  typeParameters: TSTypeParameterDeclaration | null;
  /** The props, then `...rest` for the others. */
  params: Array<ComponentParameter | BindingRestElement>;
  /** What the component renders, or null when it doesn't say. */
  rendersType: TSRendersType | null;
  body: FunctionBody | JSXCodeBlock;
}

/** One prop of a `component`: `name: Type`, or `name as local: Type = value`. */
export interface ComponentParameter extends Span {
  type: "ComponentParameter";
  /** The prop's name, as an element passes it: `title`, `'aria-label'`. */
  name: IdentifierName | StringLiteral;
  /** What the body reads the prop as, with its type, its `?` and its default. */
  local: BindingPattern;
  /** Whether `local` is the prop's own name, without `as`. */
  shorthand: boolean;
}

/** What a component or a value renders: `renders T`, `renders? T` or `renders* T`. */
export interface TSRendersType extends Span {
  type: "TSTypeOperator";
  operator: "renders" | "renders?" | "renders*";
  typeAnnotation: TSType;
}

/** `@{ }`, with the statements before the output and the output itself. */
export interface JSXCodeBlock extends Span {
  type: "JSXCodeBlock";
  body: Statement[];
  render: Node | null;
}
