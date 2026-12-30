# Alaco Language Specification

**Target release:** Alaco 0.3.0
**Status:** Draft — implementation and design status are called out explicitly below.
**Source extension:** `.aco`

This document is the design reference for Alaco. It distinguishes the language that the current compiler accepts from decisions and features planned for the 0.3.0 development line. A feature marked **Implemented** is present in the repository today. **Planned** means it is a design direction, not a promise that the current compiler accepts the syntax. **Open** means the design still needs a decision.

For exact behavior of existing standard-library modules and tooling, see the [language guide](language-guide.md), [standard-library reference](standard-library.md), and [package manager guide](package-manager.md).

## 1. Language identity

Alaco is a statically typed, compiled, general-purpose language designed to be enjoyable to write and practical to build with.

Its guiding idea is **familiar foundations with a distinctive personality**:

- Keep familiar declarations, braces, expressions, and control flow.
- Prefer clear, readable syntax over novelty for novelty's sake.
- Keep punctuation and boilerplate low; semicolons are not required.
- Make types and compiler diagnostics useful without demanding annotations everywhere.
- Make compilation fast, incremental, parallel where practical, and considerate of disk space.
- Make native compilation the primary execution model.
- Provide an optional JIT-backed interpreter for interactive and development workflows.
- Make ownership and borrowing the foundation of memory safety; do not require a tracing garbage collector.

Alaco is implemented in Rust, but the language's safety guarantees must come from Alaco's own static semantics and runtime design—not merely from the implementation language.

## 2. Version and compatibility policy

This specification targets **0.3.0**. Alaco is still pre-1.0; syntax and semantics may evolve between minor releases.

The compiler currently reports an older package version in some repository metadata. The 0.3.0 development line aligns the compiler package version with the intended release. The package `edition = "2026"` in `Alaco.toml` is a language-edition selector and is separate from the compiler's semantic version.

### Function declaration spelling

**Target syntax:** `func` is the canonical function declaration keyword.

```aco
func double(value: int): int {
    return value * 2
}

func main() {
    println(double(21))
}
```

**Current implementation:** the parser accepts `function` and the older `fn` spelling. It does not yet accept `func`. The lexer, parser, formatter, examples, tests, and editor tooling must be updated together before `func` can be described as implemented.

**Migration proposal:** make `func` the formatter's canonical output and temporarily accept `function` and `fn` as compatibility aliases. The duration of that compatibility period is **Open**. Function types currently use `fn(Args...) -> Return`; that type syntax is separate from the declaration keyword and is not changed by this decision.

## 3. Source files and lexical conventions

### 3.1 Files and blocks

- Alaco source files use the `.aco` extension. **Implemented**
- Blocks are delimited by `{` and `}`. **Implemented**
- `//` begins a line comment. **Implemented**
- Newlines terminate statements. Semicolons are optional separators for compatibility and are not required. **Implemented**
- Identifiers use ASCII letters or `_` initially, followed by ASCII letters, digits, or `_`. **Implemented**

### 3.2 Whitespace and statement boundaries

Whitespace separates tokens. Newlines are significant at statement boundaries, but the parser permits line breaks in supported declaration and block positions. A semicolon may be used as an explicit statement separator. Formatting should prefer one statement per line and omit semicolons unless they clarify a boundary.

## 4. Types

### 4.1 Built-in types

The current compiler recognizes these built-in types:

| Type | Meaning | Status |
|---|---|---|
| `int` | Integer | Implemented |
| `float` | Floating-point number | Implemented |
| `bool` | Boolean | Implemented |
| `string` | Text | Implemented |
| `void` | No return value | Implemented |
| `json` | JSON runtime value | Implemented |
| `Shell` / `ShellResult` | Shell expression and result types | Implemented |

Capitalized spellings of several primitive types remain accepted for compatibility. Lowercase spellings are canonical in current documentation and examples.

### 4.2 Inference and conversions

- Local binding types may be inferred from their initializer. **Implemented**
- Function parameters and struct fields have explicit types. **Implemented**
- Unrelated types are not implicitly converted. **Implemented**
- Compatible integer-to-float widening is supported in selected numeric contexts. **Implemented**
- A non-`void` function must return a value on every path the analyzer can statically establish. **Implemented**

### 4.3 Composite and callable types

The current type syntax includes:

```aco
struct Profile {
    scores: Array<int>,
    labels: Map<string, string>,
    selected: Option<int>,
    result: Result<string, int>,
    point: (float, float),
    predicate: fn(int, string) -> bool,
}
```

Implemented type constructors are `Array<T>`, `Set<T>`, `Map<K, V>`, `Option<T>`, and `Result<T, E>`. Tuple types contain at least two element types. Function types use `fn(ArgumentType, ...) -> ReturnType`.

Important current limitations:

- Generic function and generic struct declarations are not implemented.
- General collection literals and collection operations are not yet a complete language feature set.
- `Option<T>` supports `none`, `some(value)`, `.is_some`, `.is_none`, and checked `.value` access.
- `Result<T, E>` currently has type/layout support but not a complete constructor and matching API.
- `Json` is a runtime type with APIs documented in the standard-library reference.

### 4.4 Future type-system direction

**Planned:** generic declarations, traits, stronger inference, payload-bearing enums, and more expressive error/result types.

**Open:** refinement types, typed effects, compile-time evaluation, and the exact boundary between structural and nominal typing. These must be designed coherently rather than added as isolated syntax features.

## 5. Bindings and mutability

The current binding forms are:

```aco
let answer = 42       // immutable binding
var count = 0         // mutable binding
count = count + 1
```

- `let` declares an immutable binding. **Implemented**
- `var` declares a mutable binding. **Implemented**
- The older `let mut name = ...` spelling remains accepted for compatibility. **Implemented**
- Reassignment must preserve the binding's type. **Implemented**
- Struct-field mutation requires a mutable binding. **Implemented**
- `derive name = expression` declares a compiler-maintained derived value. **Implemented**
- `previous name` reads the value before the most recent assignment for supported primitive local values. **Implemented**
- Timed local bindings using `let name for 20 seconds = ...` or `var` are implemented for a limited set of primitive types. **Implemented; see language guide for constraints.**

## 6. Functions

The target declaration form is:

```aco
func name(parameter: Type, another: Type): ReturnType {
    // statements
}
```

The return annotation is optional. A function without one returns `void`. The current parser also accepts `->` as a legacy return-type separator; the colon form is canonical.

Current function behavior:

- Functions are declared at module top level. **Implemented**
- Parameters are typed. **Implemented**
- Functions can return values. **Implemented**
- Function values and function-typed parameters are supported. **Implemented**
- Argument count and types are checked before code generation. **Implemented**
- Closures and capturing lambdas are not implemented. **Planned**
- Generic functions are not implemented. **Planned**

## 7. Ownership and memory safety

Ownership is a core design goal for Alaco 0.3.x and beyond. Alaco should provide memory safety comparable in intent to Rust's safe subset, while using a more approachable surface syntax. The compiler—not runtime convention—must enforce the rules.

### 7.1 Intended model

- Each owned value has one clear owner.
- Moving a value transfers ownership and makes the old binding unusable.
- Immutable borrows may be shared.
- Mutable borrows are exclusive while active.
- References cannot outlive the values they reference.
- Destruction is deterministic when an owned value leaves its scope or is explicitly released.
- Safe code must not permit use-after-free, double-free, dangling references, or data races.
- Alaco does not require a tracing garbage collector.

These are **design requirements**, not current compiler guarantees. The current compiler does not implement an ownership or borrow checker.

### 7.2 Proposed surface syntax

The current proposal makes ownership intent readable in function parameters:

```aco
func inspect(borrow value: string) {
    println(value)
}

func update(borrow mut value: string) {
    value = "updated"
}

func consume(own value: string) {
    println(value)
}
```

`borrow` means temporary read-only access, `borrow mut` means temporary exclusive mutable access, and `own` means the callee receives ownership. Exact rules for implicit moves, reborrowing, field splitting, return references, and lifetime inference remain **Open** and must be specified before implementation.

### 7.3 Runtime implications

The runtime and generated code must preserve the same ownership rules as the source language. Reference counting may be used internally for specific shared runtime resources if it does not replace the language's ownership model or introduce cycles that leak silently. There is no decision yet to use `Rc`, `Arc`, arenas, or another representation universally.

Any unsafe implementation boundary must be small, audited, and isolated. JIT-generated machine code must obey the same ABI, lifetime, and aliasing invariants; implementing the compiler in Rust does not automatically make generated code safe.

## 8. Expressions and operators

The current compiler implements:

- Arithmetic: `+`, `-`, `*`, `/`, `%`.
- Comparisons: `==`, `!=`, `<`, `<=`, `>`, `>=`.
- Boolean operators: `and`, `or`, `!`.
- Assignment: `=` and compound numeric/string assignment where supported.
- Function calls and member access.
- Struct literals and field access.
- Forward pipe: `|>`.
- `previous name`.
- Shell block expressions.

The pipe operator passes its left operand as the first argument of the function or call on its right. Pipes associate from left to right:

```aco
func double(value: int): int {
    return value * 2
}

func add(value: int, amount: int): int {
    return value + amount
}

func main() {
    let result = 4 |> double |> add(3)
    println(result) // 11
}
```

### 8.1 String interpolation

The implemented interpolation syntax is `${name}`:

```aco
let name = "Alaco"
println("Hello, ${name}!")
```

Interpolation currently supports variable names, not arbitrary expressions. The shorter `{name}` form is **not** part of the current syntax specification.

## 9. Control flow

### 9.1 Conditions

```aco
if ready {
    println("Ready")
} else {
    println("Waiting")
}
```

`if` and `else if`/`else` blocks are implemented. Conditions must be boolean; numeric truthiness is not supported.

### 9.2 Loops

Current loop forms are:

```aco
loop {
    // repeat until stopped
}

loop (repeat 3) {
    println("Again")
}

loop (while ready) {
    work()
}
```

`stop` exits the current loop and `skip` advances to the next iteration. Iterable `for item in values` loops are not implemented, despite an internal AST placeholder.

### 9.3 Matching

`match` is currently a statement. Supported patterns include numeric and string literals, booleans, identifier patterns, qualified payload-free enum variants, and `_`. Enum matches are checked for exhaustiveness.

```aco
match direction {
    Direction.North => println("north")
    Direction.South => println("south")
    _ => println("another direction")
}
```

Payload-bearing variants, destructuring patterns in `match`, guards, and match expressions are **Planned**, not implemented.

### 9.4 Runtime errors

`throw` raises a string runtime error. `try { ... } catch error { ... }` handles it. The catch binding is an immutable string scoped to the catch block. This is the current runtime-error mechanism; a complete typed error propagation design is **Planned**.

## 10. Structs, enums, and destructuring

Structs have named, typed fields and support literals, member access, printing, and selected-field destructuring. Struct declarations are not generic today.

Enums currently contain named, payload-free variants. Qualified names such as `Status.Active` construct and match variants. Exhaustiveness is checked by the analyzer.

Generic declarations, methods/impl blocks, traits, payload-bearing variants, and richer destructuring patterns remain future work.

## 11. Modules and packages

`import` supports standard-library modules, sibling `.aco` files, dotted local module paths, aliases with `as`, named function imports with `from`, and installed package imports. Imports are resolved relative to the importing file or the package dependency graph. Cyclic imports are rejected.

Package metadata lives in `Alaco.toml`; resolved dependencies are recorded in `Alaco.lock`. The package manager supports Git, local path, and configured registry dependencies, along with workspaces and package features. These are toolchain features rather than core expression syntax; see the package-manager guide for their exact behavior.

## 12. Stateful and system-facing language features

The current language includes several unusual built-in features:

- `derive` recalculates a local value when its declared dependencies change.
- `when condition { ... }` checks synchronously at compiler-generated statement checkpoints.
- `watch { ... }` tracks referenced enclosing locals and reruns synchronously when they change.
- Timed local variables expire after a declared duration.
- `shell { ... }` executes a host shell command and produces a `ShellResult`.

These features have specific scope and runtime constraints. They are not general-purpose background reactive tasks, thread-safe observables, or portable shell abstractions. The language guide documents the current limitations.

## 13. Standard library

`std.io` is available by default. Other modules are imported explicitly. The current standard library includes APIs for math, strings, statistics, units, validation, filesystem, environment, paths, JSON, TOML parsing/checking, HTTP, timing, SQLite, state machines, event streams, durable workflow checkpoints, and versioned schema envelopes.

The standard-library reference is authoritative for exact function signatures, backend support, and limitations. The standard library is still evolving; its presence does not imply that every API is equally portable across native and JavaScript output.

## 14. Compilation and execution model

### 14.1 Current compiler

The current pipeline lexes and parses `.aco` source, performs semantic analysis, lowers to a typed intermediate representation, validates and optimizes that IR, and generates C++ for native builds. A system C++ compiler (Clang is the documented choice) produces the executable. A JavaScript transpilation backend also exists.

The native backend is currently C++; a direct LLVM or Cranelift backend is not implemented. The current `alaco run` workflow builds and runs a native executable.

### 14.2 Compiler-first direction

Native compilation remains Alaco's primary execution model. The optional interpreter is an additional development and interactive execution path, not the definition of the language.

**Planned:** an optional JIT-backed interpreter that executes Alaco by compiling suitable code to native machine code. The initial design is JIT-first; a bytecode VM/bytecode format may be explored later and is not a prerequisite for the first JIT implementation.

The interpreter and native compiler must share language semantics, type checking, ownership rules, diagnostics, and standard-library contracts. They must not become two subtly different implementations of Alaco.

### 14.3 Compilation speed and storage

The current build cache is content-addressed and can reuse a complete generated C++ file and executable when all fingerprinted inputs match. It avoids frontend and native compilation work on an exact cache hit. A changed input currently invalidates the whole program artifact; module-level incremental compilation is not implemented.

The compiler's performance requirements are:

1. Incremental dependency tracking at module or finer granularity, so unrelated code is not rebuilt.
2. Parallel work where dependencies allow it.
3. Stable, content-addressed cache keys that include all semantic and toolchain inputs.
4. Cache limits, inspection, and predictable cleanup.
5. Avoid duplicate intermediate artifacts and unnecessary debug outputs.
6. Measure clean builds, no-op builds, small edits, and large-project rebuilds separately.

These are design goals. No compilation-time or disk-usage target is promised until benchmarks exist.

## 15. Tooling and developer experience

The current toolchain includes project creation/initialization, checking, formatting, explaining diagnostics, native building/running, JavaScript transpilation, test-program discovery/execution, cleanup, environment diagnostics, package management, and an LSP server.

The following are planned or potential additions, subject to prioritization:

- A REPL for the optional interpreter.
- A watch mode for incremental development builds.
- A dedicated benchmark command and stable benchmark suite.
- Better debugger/profiler integration for native and JIT execution.
- Documentation generation and property-based testing support.

## 16. Compatibility and implementation status summary

| Area | Current state | Direction |
|---|---|---|
| Function declarations | `function` and legacy `fn` | `func` canonical; compatibility aliases during migration |
| Static typing | Implemented for current type set | Generics, traits, stronger inference |
| Structs/enums | Structs and payload-free enums | Generic structs and payload-bearing enums |
| Pattern matching | Literal, identifier, enum, wildcard; exhaustive enums | Rich patterns and match expressions |
| Ownership | Not implemented | Ownership, borrowing, moves, deterministic destruction |
| Garbage collection | No Alaco tracing GC model today | No required tracing GC |
| Native compilation | C++ code generation + system C++ compiler | Faster native backend; backend choice remains open |
| JavaScript | Transpilation backend exists | Maintain as a supported secondary target only if practical |
| JIT interpreter | Not implemented | Optional JIT-backed execution |
| Bytecode | Not implemented | Possible later VM/backend, not a first milestone |
| Build cache | Whole-artifact content-addressed cache | Module-level incremental cache and disk budgets |

## 17. Open design questions

The following decisions need dedicated design work before implementation:

1. Exact move and borrow rules, including field-level borrowing and return references.
2. Whether lifetimes are inferred entirely or have an optional annotation syntax.
3. How deterministic destruction and resource cleanup are expressed.
4. How safe concurrency and shared ownership work without weakening guarantees.
5. Generic declaration and trait syntax.
6. Whether errors use `Result`, `throw`/`catch`, or a clearly defined combination.
7. The long-term native code-generation backend and JIT backend.
8. The granularity and persistence format of the incremental compilation database.
9. How much legacy syntax remains accepted after `func` becomes canonical.

No planned feature in this section should be treated as implemented until the compiler, tests, formatter, LSP, and documentation agree.
