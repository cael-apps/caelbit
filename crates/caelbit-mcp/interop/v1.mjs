// The earlier official client library (protocols up to 2025-11-25: initialize handshake).
// Usage: node v1.mjs http <url> <key> <testtarget>
//        node v1.mjs stdio <helper> <settings.json> <testtarget>
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js';
import { run } from './flow.mjs';

const [kind, a, b, targetPath] = process.argv.slice(2);
const transport =
  kind === 'stdio'
    ? new StdioClientTransport({ command: a, args: ['--settings', b] })
    : new StreamableHTTPClientTransport(new URL(a), { requestInit: { headers: { Authorization: `Bearer ${b}` } } });
const client = new Client({ name: 'caelbit-interop-v1', version: '0.0.1' });
await client.connect(transport);
await run(client, targetPath, `official client v1, ${kind} (protocol ${transport.protocolVersion ?? 'handshake'})`);
await client.close();
