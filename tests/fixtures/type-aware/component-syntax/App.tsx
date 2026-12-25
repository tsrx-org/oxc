/// <reference path="./jsx.d.ts" />

import { Header, Slots } from "./Parts.tsrx";

export const valid = <Slots header={<Header title="a" />} />;
export const invalid = <Slots header={1} />;
