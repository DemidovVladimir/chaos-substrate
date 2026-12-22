# Agent migration acceptance

The registered code MCP clients use the installed Relate proxy and shared owner-only socket. Fact clients use the installed chaos-kb 3 executable with their explicitly approved vault arguments. New clients must preserve the vault scope and code routing of their existing configuration. Fact and code search have different storage and retrieval requirements.

## Registration audit

Prepare a private JSON inventory using the saved client configuration. Include only the Chaos registrations, retired registrations and explicitly approved alternatives being audited. Include disabled entries and resolve effective enablement (including client-level disabled lists). Construct the expected enabled registrations independently from the intended cutover policy. Include each project-specific registration under its own client label. Keep command and argument values local, and include only environment variable names. The sample uses invented paths.

```json
{
  "expected": [
    {
      "client": "desktop",
      "server": "chaos-substrate",
      "enabled": true,
      "command": "/installed/chaos",
      "args": ["mcp-proxy", "--socket", "/private/global.sock"],
      "env_keys": []
    }
  ],
  "actual": [
    {
      "client": "desktop",
      "server": "chaos-substrate",
      "enabled": true,
      "command": "/installed/chaos",
      "args": ["mcp-proxy", "--socket", "/private/global.sock"],
      "env_keys": []
    },
    {
      "client": "other-client",
      "server": "archived-service",
      "enabled": false,
      "command": null,
      "args": [],
      "env_keys": []
    }
  ]
}
```

```sh
cargo run --locked --example agent_registration_audit -- /private/inventory.json
```

A successful run exits zero. Missing, duplicate, disabled or unexpected enabled registrations and mismatched commands, ordered arguments or environment keys fail. Diagnostics identify the client, server and reason without printing the private values. The audit depends on an inventory of all relevant effective registrations. Read client/project overrides when building it, and verify the saved settings with a fresh live connection before accepting any change.

## Live acceptance

1. Back up the settings and memory pointers being changed. Check existing processes and preserve rollback copies.
2. Start a fresh client or ephemeral read-only session. Verify the current seven code tools, including history, and nine fact tools where configured. Use `kb_instances` to check exact scope; check topic reads and a known source lookup with implicit repository routing. Check a known historical PR with the exact repository and number. Set `persist=false` for source retrieval.
3. Check the existing authenticated personal HTTP connector, including its instance count, topic count and scoped read. Verify the same counts on the local endpoint. Verify the old Markdown notes against the cutover baseline by relative path and file hash.
4. For workflows that also have external side effects, exercise their read-only integration and compare output against the previous implementation at the same state. Full workflow acceptance requires an authorized actual run.
5. Reconnect old agent threads through their normal client lifecycle. A new registration does not update an already connected MCP subprocess. Preserve any legacy archives required for rollback and keep the code embedding model available for the code index.

## 22 December 2026 acceptance

The registration inventory covered six required enabled registrations and three disabled archived entries. The stale enabled archive reproduced the failing policy before correction. The current inventory passed with zero violations. The independently written regression cases exercise the old code command, unexpected environment keys, widened fact scopes, enabled archives, missing and duplicate entries, and disabled required entries.

A fresh Codex App Server used its saved registrations to list seven code tools and nine personal fact tools, read an actual topic, route an implicit repository source lookup and retrieve exact PR history. A separate fresh Claude model trial used the effective user and project registrations and completed seven turns, verifying all three approved fact instances, source evidence and the same PR. Claude Desktop's configured command exposed the seven code tools and retrieved exact history. The authenticated phone endpoint and local endpoint both returned 88 personal topics, 324 facts and the same two-fact scoped read. The audit preserved 33 old Markdown notes byte for byte. The read-only feature workflow matched all 162 entries on the same archived state and reconciled 159 current entries against the current hub.

The validation covers fresh connections and read-only routine integration. Existing pre-cutover client processes still require normal reconnection. Full external-action routines and approval to remove rollback material remain outstanding. The registration audit is an offline example; it adds no runtime tools, database dependency or background service.
