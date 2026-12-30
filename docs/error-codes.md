# Error codes

Every Alaco diagnostic uses the `ACOE` prefix followed by five digits. The code identifies the diagnostic so it can be searched in reports, issue trackers, and editor output.

Compiler diagnostics have individually assigned codes in the `ACOE00001`–`ACOE00026` range.

| Code | Diagnostic |
| --- | --- |
| `ACOE00001` | Internal compiler invariant |
| `ACOE00002` | Unexpected character |
| `ACOE00003` | Unterminated string |
| `ACOE00004` | Invalid float literal |
| `ACOE00005` | Invalid integer literal |
| `ACOE00006` | Invalid string escape |
| `ACOE00007` | Invalid number literal |
| `ACOE00008` | Unexpected token |
| `ACOE00009` | General analysis error |
| `ACOE00010` | Undefined variable |
| `ACOE00011` | Duplicate variable |
| `ACOE00012` | Assignment to immutable variable |
| `ACOE00013` | Assignment to undefined variable |
| `ACOE00014` | Invalid assignment target |
| `ACOE00015` | `stop` outside a loop |
| `ACOE00016` | `skip` outside a loop |
| `ACOE00017` | Duplicate function parameter |
| `ACOE00018` | Duplicate struct |
| `ACOE00019` | Duplicate struct field |
| `ACOE00020` | Unknown type |
| `ACOE00021` | Missing `main` function |
| `ACOE00022` | Multiple `main` functions |
| `ACOE00023` | Parameters on `main` |
| `ACOE00024` | Explicit return type on `main` |
| `ACOE00025` | Top-level statement |
| `ACOE00026` | Standard-library load failure |

Other diagnostic codes are grouped by subsystem:

| Range | Subsystem |
| --- | --- |
| `ACOE1xxxx` | Workspace discovery and validation |
| `ACOE2xxxx` | Package registry, downloads, publishing, and cache integrity |
| `ACOE3xxxx` | Package commands and dependency operations |
| `ACOE4xxxx` | Compiler build, cache, and source-map operations |
| `ACOE5xxxx` | CLI commands and project operations |
| `ACOE6xxxx` | Dependency lockfile operations |
| `ACOE7xxxx` | Manifest parsing and validation |
| `ACOE8xxxx` | Error-reporting infrastructure |
| `ACOE99999` | Unclassified internal diagnostic fallback |

When reporting an issue, include the complete error code, the diagnostic message, and the Alaco version. Language-server diagnostics expose the same code in their LSP `code` field.

Reserve an unused code in the relevant subsystem range when adding a diagnostic. Keep assigned codes unchanged when moving or refactoring the code that raises them.
