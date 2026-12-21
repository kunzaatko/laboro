---
icon: lucide/life-buoy
---

# Troubleshooting

## The configuration fails to load after an upgrade

Run `laboro config check`. A key an earlier release accepted is named with the
release that removed it and what to do, for example
`retrieval.hybrid.group_by_item: removed in 0.12.0; delete it`. Other errors
name the key. `laboro config init` prints the current [sample](configuration.md#the-annotated-sample).

## "no usable Zotero read backend"

Zotero is not running, or its local API is off. Start Zotero and enable
*Settings > Advanced > "Allow other applications on this computer to
communicate with Zotero"*. Without it, reads need the web API: an API key in
`ZOTERO_API_KEY` and your numeric `[zotero].library_id`.

## Local writes are not authorized

A write ends with "no local API key is stored" or "write access for Laboro was
denied". Run `laboro zotero authorize` and choose *Always Allow* in Zotero, or
write through the web API with `--write-backend web`. See
[Where writes go](mcp-clients.md#where-writes-go).

## The Zotero web API answers 403 or 429

- **403:** the API key cannot access `[zotero].library_id`, or cannot write.
  Check the key and your user ID at
  [zotero.org/settings/keys](https://www.zotero.org/settings/keys).
- **429**, or 403 after many requests in a short time: Zotero limits the rate,
  and Laboro has already retried. Wait (the error names Zotero's `Retry-After`
  when it sends one) and run again.

## An embedding, rerank or enrichment provider answers 429

Laboro retries 429 and 5xx answers up to five times with exponential backoff
(at most 1, 2, 4, 8 and 16 s, randomised), or after the provider's
`Retry-After` when that is longer. A `Retry-After` over a minute fails at
once. If the limit persists, the command or the search fails and says so; in
MCP, the agent is told the search would have run without the limit. Lower
`concurrency` of the endpoint, or run fewer searches at once.

## A retrieval profile is unavailable

When a variable named by an endpoint's or reranker's `api_key_env` is not set
in the environment the MCP server starts in, the profiles that need it
cannot run; the others can. The server instructions and the search error name
the variable. Set it where the MCP client starts `laboro mcp` and restart the
server.

## MinerU runs out of memory in the Podman pod

Extraction ends with "MinerU at … stopped answering", and `podman ps -a` shows
`laboro-mineru` exited (code 137: killed). The `standard` and
`advanced` tiers do not fit a 2 GB Podman machine. Either give the machine more
memory (`podman machine stop`, `podman machine set --memory <MiB>`,
`podman machine start`) or use a smaller tier, then restart the pod:

```bash
just services-down
just services-up basic
```

Finished extractions are cached, so the next `index sync` continues.

## Qdrant is unreachable

Index commands and search fail with "qdrant request to … failed". Start the
pod (`just services-up`) and wait with `just services-ready`. `[qdrant].url` is
the gRPC port (default `http://localhost:6334`), not the REST port 6333.
`laboro index status` shows whether Qdrant answers.
