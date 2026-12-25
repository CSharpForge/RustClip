# Store listing draft: CSharpForge RustClip

Draft for Partner Center, English (United States). Nothing here has been submitted.

## Product name

```text
CSharpForge RustClip
```

Suggested category: Utilities & tools

## Short description

```text
A fast, simple clipboard history. Press a shortcut, find what you copied, and paste it. Works entirely on your PC.
```

## Description

```text
Copy as usual. When you need something you copied earlier, press Ctrl + ` and pick it from the list.

FAST AND SIMPLE
Start typing to search. Press Enter to paste into the app you were using, or Shift+Enter to paste without formatting.

KEEPS WHAT YOU COPY
Text with its formatting, images and files. Pin the things you use often so they are always on top.

PRIVATE
Your history stays on your PC. There are no accounts, ads or tracking, and the app doesn't connect to the internet. Copies that password managers mark as private are not saved, and you can pause saving at any time.

Free and open source under the MIT license.
```

## Keywords

```text
clipboard manager
clipboard history
copy paste
paste plain text
clipboard search
```

## Privacy policy URL

```text
https://github.com/CSharpForge/RustClip/blob/main/PRIVACY.md
```

## Support contact

```text
https://github.com/CSharpForge/RustClip/issues
```

## Submission options: why the app needs runFullTrust

```text
This is a classic Windows desktop app (Rust, Win32), packaged as MSIX. It needs runFullTrust because it runs as a normal full-trust desktop process. It listens for clipboard changes to keep a local history, registers one keyboard shortcut to open its window, and sends Ctrl+V to the previous window when the user picks an item. It runs with the user's own rights, never asks for administrator rights, installs no services or drivers, and does not connect to the internet.
```

## Notes for certification

```text
No sign-in is needed. To test: start the app, copy some text in Notepad, press Ctrl + ` (the key above Tab on a US keyboard), and press Enter to paste the text back. The app keeps running as an icon next to the clock; right-click it to quit.
```
