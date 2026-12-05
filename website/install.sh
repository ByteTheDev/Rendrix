#!/bin/sh
# Installs the Rendrix CLI, then asks whether to add the documentation MCP server.
#   curl -fsSL https://rendrix.pages.dev/install.sh | sh
set -eu

main() {
  command -v npm >/dev/null 2>&1 || { echo "Rendrix needs Node.js 18 or newer (with npm): https://nodejs.org" >&2; exit 1; }
  npm install -g @renasine-studios/rendrix
  if ! rendrix docs --json >/dev/null 2>&1; then
    echo "Installed, but this published version has no MCP server yet. Update later with the same command." >&2
    exit 0
  fi
  # Through `curl | sh` stdin is the script, so ask on the terminal when there is one.
  if (: </dev/tty) 2>/dev/null; then rendrix setup </dev/tty; else rendrix setup </dev/null; fi
}

main
