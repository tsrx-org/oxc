// A comment turns off the report on each `await 0`, and none covers an `await 1`.
export async function beforeAnyBody() {
  // eslint-disable-next-line typescript/await-thenable
  await 0;
  await 1;
}

export function First() @{
  const load = async () => {
    // eslint-disable-next-line typescript/await-thenable
    await 0;
    await 1;
  };
  <b onClick={load} />
}

export async function afterOneBody() {
  await 1;
  // eslint-disable-next-line typescript/await-thenable
  await 0;
  await 1;
  await 0; // oxlint-disable-line typescript/await-thenable
  await 1;
  /* eslint-disable typescript/await-thenable */
  await 0;
  await 0;
  /* eslint-enable typescript/await-thenable */
  await 1;
}

export const Second = (props: { title: string }) => @{ <b {title}>{props.title}</b> };

export function Third(props: { items: string[] }) @{
  <ul>
    @for (const item of props.items; index position; key item) {
      <li {position} onClick={async () => {
        // oxlint-disable-next-line
        await 0;
        await 1;
      }}>{item}</li>
    }
  </ul>
}

export function Fourth() @{
  <ul>
    {/* eslint-disable-next-line typescript/await-thenable */}
    <li onClick={async () => await 0}>café</li>
    <li onClick={async () => await 1} />
    <li onClick={async () => await 0} /> {/* eslint-disable-line typescript/await-thenable */}
    <li onClick={async () => await 1} />
  </ul>
}

export async function afterSeveralBodies() {
  await 1;
  // eslint-disable-next-line typescript/await-thenable
  await 0;
  await 1;
  await 0; // oxlint-disable-line typescript/await-thenable
  await 1;
  /* eslint-disable typescript/await-thenable */
  await 0;
  await 0;
  /* eslint-enable typescript/await-thenable */
  await 1;
}

/* oxlint-disable */
export function Last() @{
  <b onClick={async () => await 0} />
}

export const toTheEnd = async () => await 0;
