/// <reference path="./jsx.d.ts" />

type Common = { id?: string; title?: number };

export component Header(title: string, size: number = 1, 'data-kind' as kind?: string, ...rest: Common) @{
  <h1 id={rest.id} title={title} data-kind={kind}>{size}</h1>
}

export component Footer(...props: Common) renders Header {
  return <Header title="footer" id={props.id} />;
}

export component Slots(
  header: renders Header,
  footer?: renders? (Header | Footer),
  icon: renders 'svg' = <svg />,
  children?: renders* Header | renders* Footer,
) renders 'svg' {
  return <svg>{header}{footer}{icon}{children}</svg>;
}

export component List<T>(items: T[], render: (item: T) => string) {
  return <p>{items.map(render)}</p>;
}

export type HeaderSlot = renders Header;

export type ItemSlot<T> = T extends Array<infer Item> ? renders Item : never;

export type SlotsOf<T> = { [Key in keyof T]: renders Key };
