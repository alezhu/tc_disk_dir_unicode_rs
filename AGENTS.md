# Project Instructions

- All comments in the codebase must be written in English.
- Do not commit without explicit user command "commit". When do commit, commit only changes made up to that point. Each subsequent change requires its own commit command.
- **This plugin is Windows-only** — it targets the Total Commander WCX plugin interface (Windows). No Unix/macOS support needed or desired. Do not add cross-platform abstractions, `#cfg(unix)`, or Unix-specific paths. Use Windows APIs directly via `windows-sys`.

## Release verification

- Before a release, run the local build and publish scripts and confirm they succeed: `.\build.ps1` and `.\publish.ps1 -ExpectedVersion <version> -StrictVersion`.
- Verify both archives in `dist\`: `tc_diskdir_unicode_<version>_static.zip` and `tc_diskdir_unicode_<version>_dynamic.zip`. Each must contain `readme.txt`, `pluginst.inf`, `tc_diskdir_unicode.wcx` (32-bit) and `tc_diskdir_unicode.wcx64` (64-bit) at the archive root.
- `pluginst.inf` must declare the same version as `Cargo.toml`.

## DiskDir catalog compatibility

- With a non-empty `SrcPath`, the packer intentionally stores file basenames and keeps the relative paths of directory records. In a normal Total Commander `AddList`, root files come before the directory groups, and each directory record precedes its files. The reader resolves basenames using the most recent directory record. This matches the original DiskDir format. With an empty `SrcPath`, the packer preserves the supplied file paths.
- In code reviews, treat this behavior as correct for the normal packing workflow. A hand-built `AddList` that omits a parent directory record or puts a root file after a directory group does not demonstrate a bug in Total Commander. Report an ordering issue if it can be shown with an `AddList` supplied by Total Commander.
