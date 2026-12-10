# Releasing

Two commands and a tag, in this order.

```sh
npm run release -- 0.6.0            # bump every version, regenerate docs, commit chore(release): 0.6.0
git tag -a v0.6.0 -m v0.6.0         # on the release commit
git push origin main --follow-tags   # the tag starts .github/workflows/release.yml
```

`npm run release -- minor` works too (`major`/`minor`/`patch`, or an explicit version).
The script refuses a version that is not newer than the current one.

## What the script does

Version `0.5.4` lives in **sixteen** tokens across seven files. Missing one is what makes a
release silently inconsistent, so the script owns all of them and refuses to run if any token
has disappeared:

| File | Token |
|---|---|
| `package.json` | root `version` |
| `packages/cli/package.json` | published CLI `version` (this is the one the tag must match) |
| `packages/types/package.json` | types package `version` |
| `engine/Cargo.toml` | `[workspace.package] version` — all nine crates inherit it via `version.workspace = true` |
| `engine/Cargo.lock` | one `version` per `rendrix-*` package (nine entries) |
| `engine/crates/rendrix-js/src/prelude/web.js` | `rendrix.version` in the frozen public API |
| `bun.lock` | the `packages/cli` and `packages/types` workspace entries |

Then it runs `node website/build-docs.mjs` and verifies the result with `--check`, so the
generated documentation page, `website/reference/` and `llms.txt` cannot drift from `docs/`.
Finally it stages only those files and commits `chore(release): X.Y.Z`. Nothing else in a dirty
tree is staged; unrelated changes are listed and left alone.

It does **not** commit `CHANGELOG.md` edits for you. Move `## Unreleased` content into a new
`## X.Y.Z` section first — the changelog prose is the part a human writes.

## Dry run

```sh
npm run release -- 0.6.0 --dry-run
```

Prints every token that would change, the files that would be regenerated, the commit it would
make, and any line that still mentions the old version (a stale "0.5.4 or newer" note in prose,
for example). It writes nothing, regenerates nothing, commits nothing, and touches no remote.
This is the check to run before a release, and what `npm run release -- --check` verifies
non-destructively anywhere (it exits non-zero and names the disagreeing file).

`--no-commit` writes the bump and regenerates docs without committing. `--skip-docs` skips
doc regeneration, for a tree where `website/` is not present.

## The tag workflow

`.github/workflows/release.yml` runs on `push: tags: ['v*']`:

1. `node scripts/release.mjs --check` — every version token agrees.
2. the tag equals `packages/cli/package.json`'s version, or the job fails without publishing.
3. `node website/build-docs.mjs --check` — committed docs are current.
4. `node --test packages/cli/test/*.test.mjs` — the CLI suite (runtime tests skip themselves
   when no runtime binary is built).
5. `npm publish --provenance --access public` in `packages/cli`, authenticated as `NPM_TOKEN`.

A manual **workflow_dispatch** run does the same checks and then `npm publish --dry-run`, which
exercises packaging and the provenance handshake without touching the registry. Use it to prove
the pipeline before cutting a real tag.

## The npm half needs the `NPM_TOKEN` secret

**Nothing publishes until `NPM_TOKEN` exists as a repository secret.** Without it step 5 fails
with `ENEEDAUTH` and the release stops — the tag itself is already pushed, so the fix is to add
the secret and re-run the job from the Actions tab (no new tag needed).

To create it: in npm, make a **granular access token** for `@renasine-studios/rendrix` with
read/write on the package and **bypass 2FA** enabled (classic automation tokens are deprecated;
a personal token from `npm login` expires and cannot be renewed in CI). Add it under
Repository → Settings → Secrets and variables → Actions → `NPM_TOKEN`.

Provenance additionally needs `id-token: write`, which the workflow requests for the publish
job only. The first publish from CI must come from this repository and this workflow file;
npm records the attestation alongside the tarball and `npm audit signatures` verifies it.

Prefer **trusted publishing** once the package is linked to this repository on npmjs.com: it
mints a short-lived token over OIDC and removes the long-lived secret. The workflow's
`NPM_TOKEN` environment variable is harmless when trusted publishing is on; delete it then.

## Known gap: the CLI needs a runtime the npm package does not ship

`packages/cli` is a launcher. `findRuntime` looks at `RENDRIX_RUNTIME`, a repo build under
`engine/target/{release,debug}/`, and `$RENDRIX_HOME/runtime/<platform>-<arch>/` — none of which
a plain `npm install -g @renasine-studios/rendrix` provides (`install.sh` is exactly that install).
Publishing the CLI alone therefore installs a tool that cannot run an app until the reader also
builds the engine from source; `rendrix doctor` reports the runtime row failing, which is at least
honest. The fix is shipping the runtime as per-platform npm packages behind
`optionalDependencies` and teaching `findRuntime` to look in `node_modules`; the CLI does not
resolve installed packages today. See `docs/BUILDING.md` for the ten-target build matrix. That is
a packaging decision for the project owner, not something this workflow does.
