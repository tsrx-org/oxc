/// <reference path="./jsx.d.ts" />

import { Footer, Header, List, Slots, type HeaderSlot } from "./Parts.tsrx";

declare function load(): Promise<void>;

export component Valid(slot: HeaderSlot, on: boolean) {
  return <Slots header={slot} footer={on && <Footer />}>
    <Header title="a" id="b" data-kind="c" />
    <Footer id="d" />
    <List items={[1, 2]} render={(item) => item.toFixed(1)} />
  </Slots>;
}

export component Invalid(missing: Missing, wide: any) {
  load();
  return <>
    <Header title={1} />
    <Header size={2} />
    <Header title="a" other="b" />
    <Slots header="text" />
    <List items={[1, 2]} render={(item) => item.trim()} />
    {missing}{wide}
  </>;
}

export component Suppressed(
  // @ts-expect-error: not a type
  missing: Missing,
  // eslint-disable-next-line typescript/no-explicit-any
  wide: any,
  // @ts-expect-error: not needed
  text: string,
  both: string | string, // eslint-disable-line typescript/no-duplicate-type-constituents
) @{
  <p title={text}>{missing}{wide}{both}</p>
}
