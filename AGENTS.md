# Agent guidelines

## Design
- Make thoughtful design decisions. Never just plop something down on a page. Consider how best to integrate each feature with the existing UX: where it belongs, how it is discovered, how it behaves with keyboard/controller, and how it looks in empty, loading, error and populated states.
- Reuse existing components, theme tokens and focus/input conventions (see docs/ARCHITECTURE.md) before adding new ones.

## Workflow
- Run `cargo` from PowerShell on Windows (Git Bash cannot build the vendored OpenSSL).
- Use the `tracing` macros for diagnostics instead of `println!`/`eprintln!`.
