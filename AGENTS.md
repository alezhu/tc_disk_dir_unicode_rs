# Project Instructions

- All comments in the codebase must be written in English.
- Do not commit without explicit user command "commit". When do commit, commit only changes made up to that point. Each subsequent change requires its own commit command.
- **This plugin is Windows-only** — it targets the Total Commander WCX plugin interface (Windows). No Unix/macOS support needed or desired. Do not add cross-platform abstractions, `#cfg(unix)`, or Unix-specific paths. Use Windows APIs directly via `windows-sys`.