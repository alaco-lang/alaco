# Alaco

Alaco (also called **A**) is a hobby programming language implemented in Rust. The compiler parses and analyzes `.aco` source files, generates C++, and invokes a system C++ compiler to build a native executable.

## Quick start

Install Rust and a C++ compiler supported by your platform, then build the compiler from this repository:

```sh
cargo build
```

Create `hello.aco`:

```alaco
function main() {
    println("Hello, Alaco!");
}
```

Run or check it with Cargo:

```sh
cargo run -- run hello.aco
cargo run -- check hello.aco
```

When using an installed `alaco` executable, use the same commands directly. The `alaco` command is the entry point for the full toolchain.

## CLI reference

| Command | Description |
| --- | --- |
| `alaco new <name>` | Create a new project with a working entry point. |
| `alaco init [directory]` | Initialize a project in an existing directory without overwriting an entry point. |
| `alaco check [file.aco]` | Parse and analyze a source file. Defaults to `src/main.aco` in a project. |
| `alaco fmt [file.aco]` | Format a source file in place. |
| `alaco fmt [file.aco] --check` | Check formatting without modifying the file. |
| `alaco transpile [file.aco]` | Generate JavaScript source without building a native executable. Defaults to a sibling `.js` file. |
| `alaco transpile [file.aco] --output <path>` | Choose the generated JavaScript output path. |
| `alaco explain [file.aco]` | Check a file and show diagnostics when errors are found. |
| `alaco build [file.aco]` | Build a native executable. Project builds go in `target/`. |
| `alaco build [file.aco] --output <path>` | Build to a specified output path. |
| `alaco run [file.aco] [-- args...]` | Compile and run a program, forwarding arguments after `--` to the program. |
| `alaco test [path]` | Build and run each `.aco` test program in `tests/`, or in a supplied file/directory. |
| `alaco clean` | Remove generated artifacts in the current project's `target/` directory. |
| `alaco doctor` | Check for the C++ compiler and installed standard library. |
| `alaco pkg manifest` | Validate and display `Alaco.toml` package metadata. |
| `alaco pkg add <source>` | Add a Git, local-path, or registry dependency. Use `--dev` or `--optional` when appropriate. |
| `alaco pkg remove <package>` | Remove a dependency and its installed copy. |
| `alaco pkg update [package]` | Update one dependency or all dependencies. |
| `alaco pkg outdated` | Check for available dependency updates. |
| `alaco pkg list` / `tree` / `why <package>` | Inspect direct and transitive dependencies. |
| `alaco pkg lock [--check]` | Write or verify the deterministic `Alaco.lock` file. |
| `alaco pkg search <query>` / `info <package>` | Discover registry packages and releases. |
| `alaco pkg publish` / `login` / `owner` | Publish releases and manage registry access. |
| `alaco pkg registry` | Use the built-in GitHub registry, configure additional registries, or run a local development registry. |
| `alaco pkg audit` / `cache` / `doc` | Check dependency integrity, manage cached archives, and generate package docs. |
| `alaco lsp` | Start the Language Server Protocol server over stdio for editor features. |
| `alaco --help` | Show command-line help. |

For a quick start:

```sh
alaco new hello
cd hello
alaco run
alaco check
alaco build
alaco test
alaco doctor
```

Inside a project, `Alaco.toml` defines package metadata and the default entry point. `alaco new` and `alaco init` create a manifest. Pass a `.aco` path to run a standalone file instead.

Pass command-line arguments to the program after `--`, for example `alaco run src/main.aco -- --verbose "hello world"`. The separator keeps program arguments (including values beginning with `-`) separate from Alaco's own options.

### Package manifests

Every Alaco project uses `Alaco.toml`:

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2026"
entry = "src/main.aco"

[dependencies]
# Git dependencies can be added with `alaco pkg add <git-repo>`.
# my_utils = { git = "https://example.com/my_utils.git", rev = "<commit>" }
# Local packages are also supported: my_utils = { path = "../my_utils" }

[build]
target = "native"       # or a compiler target triple, e.g. "aarch64-unknown-linux-gnu"
backend = "cpp"
compiler = "clang++"
flags = ["-O2"]
cache = true
source-map = false
```

`name` and a strict semantic `version` are required. `edition` currently supports `2026`; `entry` defaults to `src/main.aco` and must be a relative `.aco` path inside the package. Run `alaco pkg manifest` to validate and inspect the manifest. Use `alaco pkg add <git-repo>`, `alaco pkg add ../local-library`, or `alaco pkg add geometry@^1.2` for Git, path, or registry packages. GitHub is the default package registry at [alaco-lang/pkg-registry](https://github.com/alaco-lang/pkg-registry); registry releases are immutable and their archive SHA-256 is recorded in `Alaco.lock`. Git dependencies are pinned to commit revisions. `alaco pkg lock --check` verifies the manifest hash and resolved dependency graph; builds and runs reject a stale lockfile when one is present. Path dependencies remain linked to their local directories and are intentionally live rather than content-frozen. Import the package entry with `import package_name;`, or a module with `import package_name.module;`. Hyphens in package names are normalized to underscores for the dependency/import name. Cyclic package dependency graphs are rejected with a diagnostic. See the [package manager and registry guide](docs/package-manager.md) for registry setup, workspaces, features, and publishing.

The optional `[build]` table controls native compilation. `target = "native"` uses the host compiler defaults; another value is passed to Clang as `--target=...`. Only the `cpp` backend is supported. `compiler` selects the C++ compiler executable, and each string in `flags` is passed as a separate compiler argument. `cache` enables the incremental content-addressed cache under `.alaco-cache` beside the output. Alaco fingerprints the entry source, project modules, installed packages, path dependencies, standard-library files, compiler implementation, compiler identity/version, target, and flags before parsing. When the fingerprint matches, it reuses both the generated C++ and native executable without running lexing, parsing, semantic analysis, code generation, or native compilation. A changed input invalidates the whole program artifact and triggers a full rebuild; module-by-module compilation is not implemented yet. `source-map = true` preserves the generated `.cpp` file and writes a `.cpp.map.json` sidecar, including when an artifact is restored from cache. The sidecar maps generated C++ line numbers to Alaco source paths and line numbers wherever C++ `#line` directives are present. Currently, directives cover statements in the main source file; imported-module statements and generated code outside mapped statements have no source mapping. Cross-compilation requires a compiler that supports the requested target and access to that target's headers, libraries, and runtime. There is no dedicated sysroot setting; pass a compiler option such as `--sysroot=/path/to/sysroot` through `flags` when needed. A target triple alone does not provide a sysroot or cross-compilation toolchain.

### Tests

Put test programs in `tests/` with one `.aco` file per test. Each file is compiled and run as a separate program; a successful process exit means the test passed. A test can also be run directly with `alaco test tests/example.aco`. Directory discovery is recursive and sorted. Use `alaco test --list` to preview discovered files and `alaco test --filter <text>` to run matching paths only. Pass `--setup tests/setup.aco` and `--teardown tests/teardown.aco` to run suite-level Alaco programs before and after the tests; these hooks are separate processes, so use files or other external resources for shared fixtures. Failed tests show their captured standard output and error. Use `alaco clean` to remove generated build artifacts.

## Documentation

- [Language specification](docs/language-specification.md) — the v0.3.0 language design, current implementation status, and planned ownership/runtime model.
- [Language guide](docs/language-guide.md) — syntax, types, functions, control flow, enums and exhaustive matching, structs, imports, shell expressions, and built-in stateful application systems.
- [Standard library reference](docs/standard-library.md) — module APIs, return values, and runtime limitations, including SQLite, state, event streams, durable workflow checkpoints, and schema versioning.
- [Project workflow](docs/project-workflow.md) — create a project, use the check-run-build cycle, resolve local modules, and interpret diagnostics.
- [Package manager](docs/package-manager.md) — dependency management, registries, publishing, workspaces, features, lockfiles, auditing, and package documentation.
- [Examples catalog](examples/README.md) — runnable examples grouped by language feature, module, and package workflow, including an intentional diagnostic fixture.
- [Editor support](editors/README.md) — VS Code, Neovim, and Vim syntax highlighting, compiler commands, and LSP integration.
- [Language Server](docs/lsp.md) — LSP setup, editor features, and current implementation boundaries.
- [AlacoUp release metadata](docs/alacoup-releases.md) — stable manifest URL, archive variants, target triples, and checksum format.

## Standard library example

```alaco
import std.math;
import std.string;

function main() {
    println(math.clamp(math.abs(-12), 0, 10));
    println(string.concat("Ala", "co"));
    println(string.repeat_string("ha", 3));
}
```

`std.io` is available by default. Other modules must be imported explicitly. See the full [standard-library reference](docs/standard-library.md) for all currently documented modules.

The standard library includes integer math, string composition, statistics, unit conversion, validation, filesystem, environment, path, JSON text, basic TOML syntax checking, HTTP GET/JSON POST, timing, checked state machines, in-process event streams, durable workflow checkpoints, and versioned JSON envelopes. The JSON/TOML/HTTP APIs are intentionally small today; see the reference for their limitations and the exact guarantees of the stateful application APIs. The language also supports `previous name` for the value before an assignment and synchronous `when condition { ... }` checks within a lexical block.

## Compiler diagnostics

The analyzer checks types before C++ generation and can suggest corrections for misspelled function names, module functions, and struct fields. Every Alaco diagnostic includes a unique `ACOE` error code, and source labels highlight the relevant expression, declaration, parameter, field, or type name where source information is available. Missing-entry-point errors point to the end of the file.

## Examples and tests

The [`examples/`](examples/) directory contains small programs and standard-library integration examples. Run the compiler's test suite with:

```sh
cargo test
```
