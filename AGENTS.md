# Global Instructions

- Reply to the user in Russian unless they ask for another language.
- Code, variable names, commands, paths, and UI text stay as-is, untranslated.

# Project Instructions

- All comments in the codebase must be written in English.
- **This plugin is Windows-only** — it targets the Total Commander WCX plugin interface (Windows). No Unix/macOS support needed or desired. Do not add cross-platform abstractions, `#cfg(unix)`, or Unix-specific paths. Use Windows APIs directly via `windows-sys`.

## Commit Message Rules

- Commit message text must be in English
- Do not commit without explicit user command "commit". When do commit, commit only changes made up to that point. Each subsequent change requires its own commit command.
- Two parts — short and slightly more detailed — output consecutively separated by a blank line without labeling which is which
- Commit messages must follow Conventional Commits rules
- For changes in test files, use the change type `test`
- For changes in folders starting with a dot and their subfolders (`.vscode/`, `.husky/` etc), use the change type `chore`
- For CI/CD files, use the type `ci`
- Create a separate commit for each change: one new feature or one bug fix — one commit
- Do not mix different types of changes in one commit (`feat` and `fix`, `fix` and `refactor`, `chore` and `feat`, etc.): different types — different commits
- Do not combine multiple independent features or multiple unrelated fixes in one commit — split them into separate commits, even if they have the same type
- Exception — tests and CHANGELOG: tests and corresponding entries in `CHANGELOG.md` for the main code change are added in the same commit as the code itself, because they relate specifically to that change (commit type is determined by the essence of the code change, not `test` or `chore`)
- Before committing, check what's in stage (`git diff --cached --name-only`): if there are changes of different types or different tasks — split them into separate commits
- Renames, reformatting, and incidental refactoring without which the main fix could have been done — move to a separate commit
- **Architectural layer separation (Core/Shared vs Features):** If implementing a feature or fixing a bug creates or improves a universal/reusable utility, helper, directive, or general-purpose service in `core` or `shared`, its addition **is always formatted as a separate preceding commit** (`feat(core)` / `feat(shared)` / `fix(...)`), and only then is its application in a specific business feature or page formatted as a separate commit (`feat(...)` / `fix(...)`)

### CHANGELOG Maintenance and Release

- **Per-commit update:** `CHANGELOG.md` is updated as needed with each change and committed together with it in the same commit (do not defer changelog maintenance until release)
- **Actualization and removal of outdated entries:** Outdated entries in `CHANGELOG.md` are removed or updated. If functionality was changed, cancelled, or reworked by subsequent changes, changelog entries are brought in line with the current system state, and outdated or meaningless items are removed
- **No fixes or new logic changes in Fixed and Changed:** Do not write in `Fixed` and `Changed` sections fixes for errors, improvements, or behavior changes if the functionality itself was added in this same revision (version). New functionality behavior is immediately described in `Added` in its final correct form. `Fixed` and `Changed` sections are intended exclusively for behavior changes or defect fixes of functionality already present in previous releases
- **User-oriented:** Entries are written from the end user's perspective (understandable behavior, stability improvements, bug fixes in program usage scenarios without internal technical implementation details)
- **Release — separate commit:** On release, a separate commit is made where the version is bumped in version-tracking files and the release header/date in `CHANGELOG.md` is finalized, message format — `chore(release): bump version to X.Y.Z`
- A tag `vX.Y.Z` is placed on the release commit
- Do not add other changes to the release commit: only version and changelog

## Release verification

- Before a release, run the local build and publish scripts and confirm they succeed: `.\build.ps1` and `.\publish.ps1 -ExpectedVersion <version> -StrictVersion`.
- Verify both archives in `dist\`: `tc_diskdir_unicode_<version>_static.zip` and `tc_diskdir_unicode_<version>_dynamic.zip`. Each must contain `readme.txt`, `pluginst.inf`, `tc_diskdir_unicode.wcx` (32-bit) and `tc_diskdir_unicode.wcx64` (64-bit) at the archive root.
- `pluginst.inf` must declare the same version as `Cargo.toml`.


## DiskDir catalog compatibility

- With a non-empty `SrcPath`, the packer intentionally stores file basenames and keeps the relative paths of directory records. In a normal Total Commander `AddList`, root files come before the directory groups, and each directory record precedes its files. The reader resolves basenames using the most recent directory record. This matches the original DiskDir format. With an empty `SrcPath`, the packer preserves the supplied file paths.
- In code reviews, treat this behavior as correct for the normal packing workflow. A hand-built `AddList` that omits a parent directory record or puts a root file after a directory group does not demonstrate a bug in Total Commander. Report an ordering issue if it can be shown with an `AddList` supplied by Total Commander.

