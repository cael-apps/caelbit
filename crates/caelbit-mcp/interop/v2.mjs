// The current official client library. Run three ways:
//   pin    – protocol 2026-07-28 only (no handshake, no fallback)
//   auto   – probe with server/discover, fall back to the handshake if the server is older
//   legacy – the initialize handshake (this library's default)
// Usage: node v2.mjs <pin|auto|legacy> http <url> <key> <testtarget>
//        node v2.mjs <pin|auto|legacy> stdio <helper> <settings.json> <testtarget>
import { Client, StreamableHTTPClientTransport } from '@modelcontextprotocol/client';
import { StdioClientTransport } from '@modelcontextprotocol/client/stdio';
import { run } from './flow.mjs';

const [mode, kind, a, b, targetPath] = process.argv.slice(2);
const negotiation = mode === 'pin' ? { mode: { pin: '2026-07-28' } } : { mode };
const transport =
  kind === 'stdio'
    ? new StdioClientTransport({ command: a, args: ['--settings', b] })
    : new StreamableHTTPClientTransport(new URL(a), { requestInit: { headers: { Authorization: `Bearer ${b}` } } });
const client = new Client({ name: 'caelbit-interop-v2', version: '0.0.1' }, { versionNegotiation: negotiation });
await client.connect(transport);
const version = client.getNegotiatedProtocolVersion?.() ?? '?';
await run(client, targetPath, `official client v2, ${kind}, ${mode} (protocol ${version})`);
await client.close();
