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

## Installation

### Automatic (Total Commander 6.5 and later)

1. Download `tc_diskdir_unicode_<version>.zip` from the Releases page.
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

## Notes

- Nothing is compressed: the list is a catalog, not a copy of your data.
- The plugin shows an "About" box from the Packer configuration dialog.
- Both 32-bit and 64-bit Total Commander are supported by the same package.

## Building from source

You need Rust with the MSVC toolchain. Then:

```powershell
.\build.ps1      # build both versions
.\publish.ps1    # build the installation zip in dist\
```

## Credits

- Christian Ghisler for the original diskdir plugin, its list format and the
  plugin interface ([ghisler.com](https://www.ghisler.com)).
- Alexandr Zhuravlev — this port, 2026.

## License

Free software, provided "as is", without any warranty — the same terms as the
original diskdir.
