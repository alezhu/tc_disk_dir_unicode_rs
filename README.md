# Diskdir Unicode

English | [Русский](README.ru.md)

A directory list plugin (WCX) for [Total Commander](https://www.ghisler.com).
It creates plain text catalogs of the files and folders you select, and Total
Commander can then open such a catalog like an archive: you browse it, search
in it and copy files from it back to disk.

The plugin is a Unicode-aware rewrite of the well-known "diskdir" plugin by
Christian Ghisler, keeps its list format, and comes as a single package for
both 32-bit and 64-bit Total Commander.

## What you can do with it

- Build an index of a disk, a DVD or a network folder without copying any file
  contents — the list stores names, sizes and timestamps only.
- Open the list in Total Commander like an archive and look through it.
- Copy a file out of the list: the plugin takes the original file from the
  place recorded in the list.
- Use file and folder names in any language, including names that the system
  ANSI code page cannot represent.
- Open the same list in Word, Excel or another editor (it is TAB-delimited) and
  print it as a catalog.

## Two build variants

The plugin is provided in two variants, differing in how the C runtime (CRT) is linked:

- **Static** (`tc_diskdir_unicode_<version>_static.zip`)
  - CRT linking: Statically linked (`+crt-static`)
  - Size: ~270 KB (32-bit), ~318 KB (64-bit)
  - Dependencies: **None** — fully self-contained
  - Use when: You want a drop-in DLL that works on any Windows without extra installers

- **Dynamic** (`tc_diskdir_unicode_<version>_dynamic.zip`)
  - CRT linking: Dynamically linked (`-crt-static`)
  - Size: ~190 KB (32-bit), ~227 KB (64-bit)
  - Dependencies: Requires **Visual C++ Redistributable**
  - Use when: You prefer minimal size and the target machines already have the VC++ runtime

Both archives contain the same four files:
- `tc_diskdir_unicode.wcx` — 32-bit plugin
- `tc_diskdir_unicode.wcx64` — 64-bit plugin
- `readme.txt` — plugin description
- `pluginst.inf` — auto-install descriptor

### Visual C++ Redistributable (for the dynamic variant)

If you use the **dynamic** variant, the target machine must have the Microsoft Visual C++ Redistributable installed. Most modern Windows systems already have it, but if the plugin fails to load with an error like "VCRUNTIME140.dll not found", install the latest redistributable:

- **Official download:** <https://aka.ms/vs/17/release/vc_redist.x64.exe> (64-bit) and <https://aka.ms/vs/17/release/vc_redist.x86.exe> (32-bit)
- Or install the **Visual C++ Redistributable 2015-2022** from the [Microsoft Learn page](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist).

The static variant has no such dependency.

## Installation

### Automatic (Total Commander 6.5 and later)

1. Download the desired variant (`_static.zip` or `_dynamic.zip`) from the Releases page.
2. Open the zip inside Total Commander and press Enter on `pluginst.inf`.
3. Follow the prompts. Total Commander installs the 32-bit or the 64-bit
   version, whichever matches the Total Commander you are running.

### Manual

1. Unpack `tc_diskdir_unicode.wcx` (32-bit) or `tc_diskdir_unicode.wcx64`
   (64-bit) to any folder.
2. In Total Commander open Configuration - Options - Packer.
3. Click "Configure packer extension WCXs".
4. Type a file extension, for example `lst`.
5. Click "New type" and select the `.wcx` / `.wcx64` file.
6. Confirm with OK.

## Usage

1. Select the folders and files you want to list.
2. Open the destination folder in the opposite panel.
3. Press Pack (Alt+F5) and choose your extension, for example `lst`.
4. Press OK.

The resulting file is an ordinary text file, so you can view it, edit it or
open it in a spreadsheet at any time.

## The list file

One line per item, fields separated by TAB:

```
[optional first line: the source folder, for example C:\]
name<TAB>size<TAB>YYYY.MM.DD<TAB>HH:MM.SS
```

Folder names end with a backslash. Files are read from the source folder
recorded in the list, so a catalog of a removable disk works again as soon as
that disk is available.

### Catalogs with full paths (no header line)

If the catalog does not start with a header line (a line without TAB), the plugin
determines the source folder from the first entry's full path. The drive/UNC root
(e.g. `C:\`, `\\server\share\`, `\\?\C:\`) is preserved as the base folder.
Subsequent entries that also contain a full path with the same root are resolved
relative to that root. Entries with a different root (e.g. `D:\...` after `C:\...`)
are **not** automatically rebased — they are read from their own full path.
This matches the original DiskDir behavior for search results spanning multiple
drives.

If you need to relocate a multi-root catalog, use the volume-change callback
(`ChangeVolProc`/`ChangeVolProcW`): when the plugin asks for a new location for
an entry, the path you provide becomes the new base for that root only. Other
roots are unaffected.

A catalog is a snapshot: it remembers where each original was and how large it
was, not its contents. If an original was edited after the catalog was made,
copying it out still works — you get the current file, even when its size no
longer matches the list. The difference is only recorded in the plugin log
(`%TEMP%\diskdir.log`, enabled with the `DISKDIR_LOG` environment variable).
Rebuild the catalog to bring its sizes and dates up to date.

## Notes

- Nothing is compressed: the list is a catalog, not a copy of your data.
- Both 32-bit and 64-bit Total Commander are supported by the same package.
- Full paths longer than the Windows limit of 260 characters are supported both
  when creating a catalog and when copying files back, including network folders.
- **Move vs Copy**: Pressing F6 (Move) in Total Commander still just creates a catalog. This plugin never deletes original files — it only records their names, sizes and dates. This is safe for directories, but if you expected files to be moved, they won't be.

## Building from source

You need Rust with the MSVC toolchain. Then:

```powershell
# Build both static and dynamic CRT versions (default)
.\build.ps1

# Or build only one variant:
.\build.ps1 -StaticOnly   # only static CRT
.\build.ps1 -DynamicOnly  # only dynamic CRT

# Create installation zip archives in dist\
.\publish.ps1

# Or create only one variant:
.\publish.ps1 -StaticOnly
.\publish.ps1 -DynamicOnly
```

Build outputs go to:
- `target\static\<triple>\release\tc_diskdir_unicode.dll` — static CRT
- `target\dynamic\<triple>\release\tc_diskdir_unicode.dll` — dynamic CRT

Installation zips go to `dist\`:
- `tc_diskdir_unicode_<version>_static.zip`
- `tc_diskdir_unicode_<version>_dynamic.zip`

## Commit messages

Commit messages describe only the change. Lines that credit a tool instead of
the author — `Generated by ...`, `Generated with ...`, `Co-Authored-By: ...` —
are rejected, because GitHub turns such a trailer into an extra entry in the
repository's Contributors list.

Enable the hook once per clone:

```powershell
git config core.hooksPath .githooks
```

The same check runs in CI (`.github/workflows/commit-messages.yml`) on every
push and pull request, so `git commit --no-verify` does not get such a message
into `main`.

## Credits

- Christian Ghisler for the original diskdir plugin, its list format and the
  plugin interface ([ghisler.com](https://www.ghisler.com)).
- Alexandr Zhuravlev — this port, 2026.

## License

Free software, provided "as is", without any warranty — the same terms as the
original diskdir.
