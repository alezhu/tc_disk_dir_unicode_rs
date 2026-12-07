DiskDir Unicode - directory list plugin for Total Commander

A Unicode-aware Rust port of the "diskdir" WCX plugin by Christian Ghisler.


What it does
------------
Creates plain text list files (catalogs) of the selected files and
directories. Total Commander can open such a list like an archive: only
names, sizes and timestamps are stored, the file contents are not copied.
The list is TAB-delimited, so it can also be opened in Word, Excel and other
office tools, and catalogs of CDs/DVDs can be searched with the "Search in
archives" option.


Installation (Total Commander 6.5 and later)
--------------------------------------------
1. View the contents of this zip inside Total Commander.
2. Press Enter on pluginst.inf and follow the instructions.
   Total Commander installs the 32-bit or the 64-bit version to match itself.


Installation (Total Commander before 6.5)
-----------------------------------------
1. Unpack tc_diskdir_unicode.wcx (32 bit) or tc_diskdir_unicode.wcx64
   (64 bit) to any directory.
2. In Total Commander choose Configuration - Options.
3. Open the "Packer" page.
4. Click "Configure packer extension WCXs".
5. Type an extension, e.g. "lst".
6. Click "New type" and select the .wcx / .wcx64 file.
7. Click OK.


How to use
----------
1. Select the folders and files you want to list.
2. Open the target directory in the opposite panel.
3. Press Pack (Alt+F5) and choose the extension (e.g. "lst").
4. Press OK.


File format (plain text, CRLF line ends)
----------------------------------------
  [optional first line without TAB: source directory, e.g. "C:\"]
  name<TAB>size<TAB>YYYY.MM.DD<TAB>HH:MM.SS

Directory names end with a backslash.

Encoding: the ANSI code page of the system. If the list file starts with a
UTF-8 BOM it is read as UTF-8. Packing writes UTF-8 with BOM only when the
file names contain characters which the ANSI code page cannot represent.


Notes
-----
- Both the ANSI entry points (OpenArchive, ReadHeaderEx, ProcessFile,
  PackFiles, ...) and the Unicode ones (OpenArchiveW, ReadHeaderExW,
  ProcessFileW, PackFilesW, ...) are exported. Total Commander 7.5 and newer
  uses the Unicode ones.
- Nothing is compressed: extraction copies the original files from the
  locations recorded in the list.
- Full paths longer than the Windows limit of 260 characters work both when
  creating a list and when copying files back, including network folders.
- A list is a snapshot of names, sizes and dates. If an original was edited
  after the list was made, copying it back still works: the current file is
  copied even when its size no longer matches the list. The difference is
  only written to %TEMP%\diskdir.log when DISKDIR_LOG is set. Rebuild the
  list to bring its sizes and dates up to date.
- Move vs Copy: Pressing F6 (Move) in Total Commander still just creates a catalog.
  This plugin never deletes original files — it only records their names, sizes
  and dates. This is safe for directories, but if you expected files to be moved,
  they won't be.


Credits
-------
Original diskdir plugin, its file format and the plugin interface:
Christian Ghisler, https://www.ghisler.com

Unicode Rust port: Alexandr Zhuravlev, 2026

This is free software, provided "as-is", without any warranty.


History
-------
2026.12.08  Version 1.1.1
            Cleanup of stray temporary files after a failed UTF-8 conversion.
2026.12.07  Version 1.1.0
            Two installation packages (self-contained and smaller one using
            the Visual C++ runtime), catalogs with full paths, and many
            reliability fixes.
2026.12.04  Version 1.0.0
            First public release: Unicode file and folder names, 32- and 64-bit builds.
