# Installs the Rendrix CLI, then asks whether to add the documentation MCP server.
#   irm https://rendrix.pages.dev/install.ps1 | iex
& {
  if (-not (Get-Command npm -ErrorAction SilentlyContinue)) { throw "Rendrix needs Node.js 18 or newer (with npm): https://nodejs.org" }
  npm install -g @renasine-studios/rendrix
  if ($LASTEXITCODE -ne 0) { throw "npm install failed" }
  # The .cmd shim runs even where PowerShell script execution is restricted.
  $rendrix = if ($env:OS -eq "Windows_NT") { "rendrix.cmd" } else { "rendrix" }
  & $rendrix docs --json *> $null
  if ($LASTEXITCODE -ne 0) { Write-Warning "Installed, but this published version has no MCP server yet. Update later with the same command."; return }
  & $rendrix setup
}
