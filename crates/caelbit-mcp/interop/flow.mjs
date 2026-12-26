// The same session with any MCP client: find the stand-in game's gold, change it, freeze it.
// `client` is a connected client from one of the official libraries.
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';

function check(cond, what) {
  if (!cond) throw new Error('check failed: ' + what);
}

export async function startTarget(path) {
  const child = spawn(path, [], { stdio: ['pipe', 'pipe', 'inherit'] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const info = JSON.parse((await lines.next()).value);
  async function cmd(text) {
    child.stdin.write(text + '\n');
    let reply = '';
    for (;;) {
      const { value } = await lines.next();
      if (value.trim() === 'ok') return reply;
      reply += value;
    }
  }
  return { info, cmd, gold: async () => JSON.parse(await cmd('get')).gold, stop: () => child.kill() };
}

export async function run(client, targetPath, label) {
  const call = async (name, args = {}) => {
    const r = await client.callTool({ name, arguments: args });
    const text = r.content?.[0]?.text ?? '';
    if (r.isError) throw new Error(`${name} failed: ${text}`);
    return r.structuredContent ?? JSON.parse(text);
  };

  const { tools } = await client.listTools();
  check(tools.length >= 20, `tool list (${tools.length})`);
  check(tools.every((t) => t.name.startsWith('caelbit_') && t.inputSchema?.type === 'object'), 'tool shapes');

  const target = await startTarget(targetPath);
  try {
    const status = await call('caelbit_status');
    check(typeof status.caelbit_version === 'string', 'status');

    const attached = await call('caelbit_attach', { pid: target.info.pid });
    check(attached.pid === target.info.pid, 'attach');

    const first = await call('caelbit_scan_first', { value_type: 'u32', scan_type: 'exact', value: '734551' });
    check(first.found >= 2, `first scan found ${first.found}`);
    await target.cmd('gold 734600');
    const next = await call('caelbit_scan_next', { scan_type: 'exact', value: '734600' });
    check(next.found === 1, `next scan found ${next.found}`);

    const results = await call('caelbit_scan_results');
    const address = results.rows[0].address;
    check(BigInt(address) === BigInt(target.info.gold), 'the address is the gold');

    const { id } = await call('caelbit_table_add', { address, value_type: 'u32', name: 'Gold' });
    await call('caelbit_table_set_value', { ids: [id], value: '9000' });
    check((await target.gold()) === 9000, 'gold was changed in the game');

    await call('caelbit_table_freeze', { ids: [id], on: true });
    await target.cmd('gold 5');
    await new Promise((r) => setTimeout(r, 400)); // the freeze ticker runs every 100 ms
    check((await target.gold()) === 9000, 'frozen gold was put back');

    // a tool that can't work reports it as a result the model can read, not as a broken call
    const bad = await client.callTool({ name: 'caelbit_table_set_value', arguments: { ids: [999999], value: '1' } });
    check(bad.isError === true, 'tool errors are results');

    console.log(`${label}: PASS (${tools.length} tools)`);
  } finally {
    target.stop();
  }
}
