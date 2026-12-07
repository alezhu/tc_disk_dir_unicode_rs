# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Two build variants: static CRT (self-contained, no dependencies) and dynamic CRT (smaller size, requires Visual C++ Redistributable)
- Separate installation zip archives for each variant: `*_static.zip` and `*_dynamic.zip`
- GitHub Actions workflow to build and release both variants on tag push
- Build scripts (`build.ps1`, `publish.ps1`) support `-StaticOnly` and `-DynamicOnly` switches
- `publish.ps1` accepts `-ExpectedVersion` and `-StrictVersion`, so a release fails when the tag, `Cargo.toml` and `pluginst.inf` disagree on the version
- Catalogs that record full paths, including network paths (`\\server\share`) and long paths (`\\?\`), are opened and copied back correctly, also when the catalog has no header line with the base folder.
- File and folder names containing TAB, LF or CR characters are stored and read back correctly.

### Changed

- Internal: failures of the Windows time zone API during file time conversion are now reported as errors instead of being silently ignored.
- Internal: strings received from Total Commander are read with a fixed length limit, so a missing text terminator can no longer cause an unbounded scan.
- Internal: diagnostic logging is initialized exactly once even when several threads call the entry points at the same time, so the log no longer receives a duplicate session marker.

- Internal: introduced a filesystem abstraction for file operations; catalog packing, opening and extraction use it, and unit tests can use an in-memory filesystem with injectable I/O failures (no user-visible change).
- Internal: removed empty `.cargo/config.toml` file.
- Internal: simplified `test_with_archive_recovers_poisoned_mutex` by removing manual panic hook manipulation (cargo hides panic output in passing tests by default).
- Internal: enhanced `MemFs` with injectable failures for flush, remove_file, and temporary file creation after N calls; added `put_file_with_time` for precise modification time control; added `list_dir` and `assert_no_temp_files` for test cleanup verification; added tests for all new capabilities.
- Internal: removed an unused no-op read-error helper from the in-memory test filesystem and moved its duplicated FILETIME conversion into a single documented function.
- Internal: replaced `Box<dyn BufRead>` with a concrete `CatalogReader` enum in archive handling, eliminating dynamic dispatch and keeping the release x64 DLL size at the baseline 231,936 bytes (no increase from the filesystem abstraction).

### Fixed

- Creating a catalog and copying files back no longer fail when a full path is longer than the Windows limit of 260 characters: absolute paths, including network paths, are now passed to the system in the extended-length form.
- Double backslash no longer appears in source paths when an entry name has a leading separator and src_dir already ends with a backslash (Windows normalises it, but it was ugly in logs and leaked into volume-change callbacks).
- Opening a malformed catalog file no longer consumes unbounded memory.
- A plain text file is no longer opened as a catalog: an entry without the TAB separator is rejected instead of being shown as a file name.
- Creating a catalog with nothing selected now reports an error instead of writing an empty file.
- The progress dialog shown while creating a catalog displays the full relative path of the processed item.
- File dates are now restored reliably when copying files back from a catalog, and entries with an unreadable date get a valid fallback date.
- Names shortened to the Total Commander length limit are no longer blanked out on systems that reject strict ANSI validation.
- Names shortened to the Total Commander length limit are no longer cut in the middle of a character, so the trailing character is dropped instead of being corrupted.
- Creating a catalog over an existing file replaces it, and a failed or cancelled run leaves the previous catalog intact.
- When none of the selected items can be read while creating a catalog, an error is reported and the previous catalog is kept instead of being replaced by a list that cannot be opened.
- Copying files back from a catalog now works when the destination folder does not exist yet or its path is close to the Windows length limit.
- After you point the plugin to a moved source folder once, it remembers the new base folder correctly and can copy all remaining files from there without asking for each file again.
- An unexpected internal error in the plugin is reported as an operation error instead of closing Total Commander.
- Opening a catalog reads the file once: it is no longer closed and reopened after the format check, so the catalog cannot change underneath the plugin while it is being opened.
- Creating a catalog whose names need UTF-8 while earlier names are already stored in the system code page no longer fails or corrupts those earlier names; names such as Cyrillic ones are converted correctly alongside emoji and other non-ANSI names.
- Impossible calendar dates (such as February 30) are no longer stored in catalogs; such entries keep an unknown date instead.
- Catalog entries whose size field is not a plain number no longer prevent the catalog from being opened; the size is shown as unknown.
- Opening a catalog no longer risks a crash when Total Commander does not supply an archive name; the catalog is reported as not openable instead.

## [1.0.0] - 2026-12-04

### Added

- Create a catalog of the selected files and folders, and open it in Total
  Commander like an archive.
- Copy files back from a catalog; the plugin takes the originals from the
  locations recorded in the list.
- Full support for file and folder names in any language, including names that
  the system code page cannot represent.
- One installation package for 32-bit and 64-bit Total Commander.
- Automatic installation from the zip archive.
- The list can be opened in Word, Excel and other editors that understand
  TAB-delimited text.

[1.0.0]: https://github.com/alezhu/tc_disk_dir_unicode_rs/releases
