# Working with agents

These docs are built to be read by programs. Use whichever route you have.

## MCP server

`rendrix setup` asks whether to add it to your client (see [Install](install.md)). `rendrix mcp` runs it.

A read-only Model Context Protocol server on stdio with no extra dependencies. Client configuration:

```json
{
  "mcpServers": {
    "rendrix": { "command": "npx", "args": ["-y", "@renasine-studios/rendrix", "mcp"] }
  }
}
```

From a repository checkout use `"command": "node", "args": ["/path/to/Rendrix/packages/cli/bin/rendrix.mjs", "mcp"]`.
The `npx` form needs a published CLI version that includes the `mcp` command (0.5.4 or newer — the command landed after 0.5.3).

| Tool | Arguments | Returns |
|---|---|---|
| `list_docs` | none | Page ids, titles, summaries and section names |
| `search_docs` | `query`, optional `limit` | Best matching sections |
| `read_doc` | `page`, optional `section` | Markdown of a page or one section |

## Command line

```sh
rendrix docs --json                       # index
rendrix docs headless                     # one page as Markdown
rendrix docs --search "file permissions" --json
```

## Over HTTP

`curl -L https://rendrix.pages.dev/documentation.html` returns every page as Markdown. There is also
`llms.txt` (index), `reference/index.json` (machine-readable index) and `reference/<page>.md`.

## A reliable loop for building an app

1. `rendrix init app --template <closest designed template>` (see [Designing apps](design.md)), then `cd app`.
2. Edit `src/` and `styles.css`, then `rendrix check`: type errors, and CSS the engine would ignore.
3. `rendrix render . -o shot.png --size 1280x800` and look at the image. Fix and repeat.
4. Write `steps.json` with `expect` steps, create the screenshot folder if you name one, then `rendrix run --headless --script steps.json --screenshot shot.png`.

## Mistakes to avoid

* Assuming React semantics. JSX returns DOM nodes and nothing re-renders.
* Importing `fs`, `path` or any Node module. Use the `rendrix` module and Web APIs.
* Installing CommonJS-only packages.
* Calling `fetch` on the network without `permissions.network`.
* Using an API without checking [Compatibility](compatibility.md).
* Shipping a design without rendering it, or styling from scratch when a template and theme fit. See [Designing apps](design.md).
* Running `rendrix dev` in a step that must finish: it watches forever. Use `check`, `build` or `run --headless`.
