# Install

## One command

macOS and Linux:

```sh
curl -fsSL https://rendrix.pages.dev/install.sh | sh
```

Windows PowerShell:

```powershell
irm https://rendrix.pages.dev/install.ps1 | iex
```

Both install the CLI with npm (`npm install -g @renasine-studios/rendrix`, Node.js 18 or newer) and then ask:
**Do you want to install the MCP server?** Nothing is configured unless you answer yes. The package ships the
native runtime for each desktop platform it is published for, so no Rust toolchain is needed to build or run apps.
Building the runtime is only required when working from a repository checkout; see [Quickstart](quickstart.md).

## MCP server

The server is read-only and gives an AI assistant the tools `list_docs`, `search_docs` and `read_doc`.

```sh
rendrix setup                          # asks before changing anything
rendrix mcp install --client claude    # Claude Code, no questions
rendrix mcp install --client cursor    # Cursor, no questions
```

Agents without a terminal: `rendrix setup` changes nothing and prints these instructions. Ask the person you
work for before installing. Other clients and configuration are in [Working with agents](agents.md).

## Read everything without installing

```sh
curl -L https://rendrix.pages.dev/documentation.html
```

The response contains every documentation page as Markdown. Use `-L`: the host redirects `.html` addresses.
