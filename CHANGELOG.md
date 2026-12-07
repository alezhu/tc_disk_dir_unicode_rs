# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [1.1.1] - 2026-12-08

### Fixed

- A failed attempt to convert a catalog to UTF-8 no longer leaves stray temporary files behind.

## [1.1.0] - 2026-12-07

### Added

- Two installation packages to choose from: a self-contained one that works without any additional software, and a smaller one that uses the Visual C++ runtime already installed on most systems.
- Catalogs that store full paths, including network paths and paths near the Windows length limit, open and copy files back correctly, also when the catalog has no header line with the base folder.
- File and folder names containing a TAB or a line-break character are stored and read back correctly.

### Fixed

- Creating a catalog with nothing selected reports an error instead of writing an empty file.
- Creating a catalog over an existing file replaces it, and a failed or cancelled run leaves the previous catalog intact.
- When none of the selected items can be read while creating a catalog, an error is reported and the previous catalog is kept instead of being replaced by a list that cannot be opened.
- The progress dialog shown while creating a catalog displays the full relative path of the processed item.
- Creating a catalog that mixes names in different languages no longer fails or corrupts names already written: Cyrillic names stay readable next to emoji and other names outside the system code page.
- If a catalog cannot be written completely while names in other languages are being converted, the run now reports an error and the previous catalog is kept instead of being replaced by an incomplete list.
- Impossible dates (such as February 30) are no longer stored in catalogs; such entries keep an unknown date instead.
- Creating a catalog and copying files back no longer fail on paths longer than the Windows limit of 260 characters, including network paths.
- A plain text file is no longer mistaken for a catalog: it is reported as not openable instead of being shown as a list of files.
- A damaged catalog file no longer makes the plugin consume memory until it freezes.
- Opening a catalog is more reliable: the file is read once, so a change made to the catalog while it is being opened no longer breaks it.
- Opening a catalog no longer risks a crash when Total Commander does not supply an archive name; the catalog is reported as not openable instead.
- Catalog entries whose size field is not a plain number no longer prevent the catalog from being opened; the size is shown as unknown.
- Copying files back from a catalog works when the destination folder does not exist yet.
- File dates are restored reliably when copying files back from a catalog, and entries with an unreadable date get a valid fallback date.
- After you point the plugin to a moved source folder once, it remembers the new base folder correctly and can copy all remaining files from there without asking for each file again.
- Long names that have to be shortened to the Total Commander length limit are no longer cut in the middle of a character or shown empty on some systems.
- An unexpected plugin failure is reported as an error instead of closing Total Commander.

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

[1.1.1]: https://github.com/alezhu/tc_disk_dir_unicode_rs/releases/tag/v1.1.1
[1.1.0]: https://github.com/alezhu/tc_disk_dir_unicode_rs/releases/tag/v1.1.0
[1.0.0]: https://github.com/alezhu/tc_disk_dir_unicode_rs/releases
