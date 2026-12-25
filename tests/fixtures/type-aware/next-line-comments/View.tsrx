// A comment turns off the report on each `await 0`, and none covers an `await 1`.
export async function markup() {
  return <ul>
    {/* eslint-disable-next-line typescript/await-thenable */}
    @if (await 0) { <b /> }
    @if (await 1) { <b /> }
    {/* oxlint-disable-next-line */}
    @for (const item of [await 0]) { <b>{item}</b> }
    @for (const item of [await 1]) { <b>{item}</b> }
    /* eslint-disable-next-line typescript/await-thenable */
    @switch (await 0) { @default: { <b /> } }
    @switch (await 1) { @default: { <b /> } }
    // eslint-disable-next-line typescript/await-thenable
    @try { <b title={await 0} /> } @catch { <i /> }
    @try { <b title={await 1} /> } @catch { <i /> }
    // oxlint-disable-next-line
    <b title={await 0} />
    <b title={await 1} />
  </ul>;
}

export async function code(ok: boolean) {
  // eslint-disable-next-line typescript/await-thenable
  const first = ok && @if (await 0) { <b /> };
  const second = ok && @if (await 1) { <b /> };
  // eslint-disable-next-line typescript/await-thenable
  return [first, second, @try { <b title={await 0} /> } @catch { <b title={await 0} /> }];
}
