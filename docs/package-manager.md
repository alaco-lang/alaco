# Alaco package manager

Package commands are grouped under `alaco pkg`.

## Dependency commands

```sh
alaco pkg add https://github.com/example/geometry-alaco.git
alaco pkg add ../geometry
alaco pkg add geometry@^1.2
alaco pkg add test-tools@^0.4 --dev
alaco pkg add image-codec@^2 --optional
alaco pkg add https://github.com/example/geometry.git --branch main
alaco pkg remove geometry
alaco pkg update
alaco pkg update geometry
alaco pkg outdated
alaco pkg list
alaco pkg tree
alaco pkg why geometry
alaco pkg lock
alaco pkg lock --check
alaco pkg audit
alaco pkg cache info
alaco pkg cache verify
alaco pkg cache clean
```

`pkg add` accepts Git URLs, local directories, or registry package requirements. Git dependencies accept `--branch`, `--tag`, and `--rev`; the selected checkout is still pinned to its resolved commit in the manifest. A registry can be selected explicitly with `registry-name::package@requirement`; otherwise the configured default registry is used. Registry releases are immutable and are verified against SHA-256 before extraction. Local path dependencies are live directories and are not frozen by the lockfile. Use `--dev` for test-only dependencies, `--optional` for opt-in dependencies, and `--dep-features` to request features from the dependency.

`pkg update` updates Git dependencies to the remote default branch and registry dependencies to the newest release satisfying their declared requirement. Path dependencies are not changed. `pkg outdated` reports available updates without changing the project. `pkg tree` shows the transitive dependency graph, while `pkg why` prints a path from the current package to a dependency.

`pkg lock` writes a deterministic lockfile containing package identities, sources, Git revisions, registry archive checksums, dependency edges, and the root manifest digest. `pkg lock --check` verifies it without writing. Builds and runs reject an existing stale lockfile. The lockfile does not freeze local path dependency contents.

## Manifest metadata and dependency kinds

```toml
[package]
name = "geometry"
version = "1.0.0"
edition = "2026"
entry = "src/lib.aco"
description = "Geometry helpers for Alaco"
license = "MIT"
repository = "https://github.com/example/geometry"
authors = ["Example Maintainers"]
keywords = ["geometry", "math"]

[dependencies]
image-codec = { version = "^2.0", optional = true }

[dev-dependencies]
test-tools = "^0.4"

[features]
default = []
images = ["dep:image-codec"]
```

Package versions and registry requirements use strict Semantic Versioning. Supported requirements are parsed by the SemVer library, including caret, tilde, comparator, wildcard, and compound ranges. Git and path sources remain supported. `optional = true` makes a dependency available only when a feature activates it. The implicit feature name of an optional dependency is the dependency name; explicit activation can use `dep:name`. Dependency feature requests are listed with `features = ["feature-name"]` and can disable defaults with `default-features = false`.

Activate package features while compiling with `--features feature-a,feature-b`, `--all-features`, or `--no-default-features`. Feature declarations support nested feature names, `dep:name`, and `dependency/feature` activation. `pkg features` lists the declared feature graph. Development dependencies are installed and locked but are made available to source files under `tests/` rather than normal application source. `--offline` disables registry and Git network access; cached registry indexes and archives remain usable. `--locked` refuses package mutations and requires an existing valid lockfile for builds. `--frozen` combines both modes.

## Workspaces

A workspace root can be a virtual manifest without a `[package]` table:

```toml
[workspace]
members = ["packages/*", "tools/formatter"]
default-members = ["packages/app"]
resolver = "2"

[workspace.dependencies]
shared = { path = "packages/shared" }
```

Member packages can inherit workspace dependencies:

```toml
[package]
name = "app"
version = "0.1.0"

[dependencies]
shared = { workspace = true }
```

Workspace members must remain beneath the workspace root and package names must be unique. The initial glob support is deliberately limited to a trailing `/*` directory pattern. Workspace commands are `alaco pkg workspace list` and `alaco pkg workspace check`. The workspace root owns the shared `Alaco.lock`; each member keeps its own `.alaco/packages` install directory.

## Patches and overrides

`[patch.<registry>]` replaces a declared package source while preserving the dependency name. `[overrides]` applies a package-wide source replacement:

```toml
[patch.default]
geometry = { path = "../geometry-fork" }

[overrides]
tiny-math = { git = "https://github.com/example/tiny-math.git", rev = "<commit>" }
```

Patches and overrides affect the effective dependency graph used by imports, installs, and lock generation. The source package's own manifest is not rewritten to apply them.

## Registries

Alaco uses the public GitHub repository [`alaco-lang/pkg-registry`](https://github.com/alaco-lang/pkg-registry) as its built-in default registry. No registry setup is needed for `pkg add`, `pkg search`, or `pkg info`. GitHub Releases store immutable package archives; the repository stores the searchable index and per-package version metadata. Other HTTP registries can still be configured as additional sources:

```sh
alaco pkg registry add company https://packages.internal/api/v1
alaco pkg registry list
alaco pkg registry set-default company
```

`alaco pkg search query` searches the GitHub registry and configured registries. Prefix a query with `registry-name::` to search one registry. `alaco pkg info package` displays metadata; use `registry-name::package` for a non-default registry. `alaco pkg add registry-name::package@^1.0` installs from a specific registry. The built-in registry name is `github`.

Authenticate with GitHub CLI first using `gh auth login`, then run `alaco pkg login`. Alaco validates the GitHub token and stores it in `~/.config/alaco/credentials.toml` with owner-only permissions on Unix. Existing `gh` authentication is also used automatically, so `pkg login` is optional when GitHub CLI is already authenticated. CI can set `ALACO_TOKEN` instead. `ALACO_REGISTRY` selects a configured registry for login and publishing. Do not put tokens in `Alaco.toml` or source control.

Publish the current package with `alaco pkg publish`. The client builds a deterministic `.tar.gz` source archive, excludes Git metadata, caches, build output, and symlinks, computes SHA-256, creates a GitHub Release tagged `<package>-v<version>`, and uploads the archive. It then opens a pull request containing `packages/<package>.json` and the updated `index.json`. GitHub Actions validates the pull request; a registry maintainer reviews and merges it before the package becomes discoverable. Published versions are immutable. Registry maintainers need write access to `alaco-lang/pkg-registry`; `pkg owner list package`, `owner add package user`, and `owner remove package user` manage repository collaborators because GitHub permissions apply to the registry repository as a whole.

The registry repository has this layout:

```text
index.json
packages/
  <package>.json
```

`index.json` contains a `packages` array with `name`, `latest`, and `description` fields. Each `packages/<package>.json` file contains package metadata and a `versions` array. A release record contains `version`, `sha256`, `download`, and optional `yanked` fields. Archives are attached to GitHub Releases using the asset name `<package>-<version>.tar.gz`.

### Self-hosted development registry

The built-in service stores metadata and immutable archives on disk:

```sh
export ALACO_REGISTRY_TOKEN="replace-with-a-long-random-secret"
export ALACO_REGISTRY_USER="registry-admin"
alaco pkg registry serve ./registry-data --bind 127.0.0.1:8787
```

In another terminal:

```sh
alaco pkg registry add local http://127.0.0.1:8787/api/v1 --default
alaco pkg login
```

The service requires `ALACO_REGISTRY_TOKEN` with at least 24 characters and only binds to loopback. It is a small single-process development service, not a hardened multi-tenant production registry. It speaks the same HTTP API used by the client. Put it behind a TLS-terminating reverse proxy before remote use, protect its storage and token, and back up the registry data directory. The service intentionally has no built-in user database, rate limiting, malware scanning, or distributed storage.

### Registry HTTP API

The protocol uses JSON responses shaped as `{ "data": ... }` or `{ "error": { "message": ... } }` for metadata endpoints. Registry base URLs include `/api/v1`.

| Method and route | Purpose |
| --- | --- |
| `GET /packages?q=...` | Search packages. |
| `GET /packages/:name` | Package metadata and immutable releases. |
| `GET /packages/:name/:version` | One release record. |
| `GET /packages/:name/:version/download` | Download the release archive. |
| `POST /packages/:name/:version` | Publish an archive with `Digest: sha-256=...`. |
| `GET /whoami` | Validate a bearer token. |
| `GET /packages/:name/owners` | List owners. |
| `POST /packages/:name/owners` | Add an owner. |
| `DELETE /packages/:name/owners/:user` | Remove an owner, except the final owner. |
| `GET /advisories` | Retrieve the registry's optional dependency advisory feed. |

Reads of public package metadata and archives do not require authentication. Publishing and owner management require `Authorization: Bearer TOKEN`. Release uploads are limited to 64 MiB by the built-in development server. The client verifies downloaded archive digests before safe extraction; only regular files and directories are accepted from package archives.

## Audit and documentation

`alaco pkg audit` validates the lockfile, installed package identities, and any cached registry archive checksums. Registries can publish an `advisories.json` file in their data directory:

```json
{
  "advisories": [
    {
      "id": "ALACO-2026-0001",
      "package": "example-library",
      "affected": ">=1.0.0, <1.2.3",
      "severity": "high",
      "summary": "Example advisory summary"
    }
  ]
}
```

The client caches feeds and can use them offline. High and critical matches make `pkg audit` exit unsuccessfully. If no advisory feed is available, the command explicitly reports that vulnerability status is unknown rather than claiming the dependencies are safe. `alaco pkg doc` generates deterministic Markdown metadata and a source-comment API index, and copies the configured README (or `README.md`) into `target/doc/<package>/`.
