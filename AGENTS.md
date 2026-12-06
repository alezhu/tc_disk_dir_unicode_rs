# Project Instructions

- All comments in the codebase must be written in English.
- Do not commit without explicit user command "commit". When do commit, commit only changes made up to that point. Each subsequent change requires its own commit command.
- **This plugin is Windows-only** — it targets the Total Commander WCX plugin interface (Windows). No Unix/macOS support needed or desired. Do not add cross-platform abstractions, `#cfg(unix)`, or Unix-specific paths. Use Windows APIs directly via `windows-sys`.

## DiskDir catalog compatibility

- With a non-empty `SrcPath`, the packer intentionally stores file basenames and keeps the relative paths of directory records. In a normal Total Commander `AddList`, root files come before the directory groups, and each directory record precedes its files. The reader resolves basenames using the most recent directory record. This matches the original DiskDir format. With an empty `SrcPath`, the packer preserves the supplied file paths.
- In code reviews, treat this behavior as correct for the normal packing workflow. A hand-built `AddList` that omits a parent directory record or puts a root file after a directory group does not demonstrate a bug in Total Commander. Report an ordering issue if it can be shown with an `AddList` supplied by Total Commander.
