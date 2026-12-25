# CSharpForge RustClip

Fast, simple clipboard history for Windows, written in Rust. Copy as usual, press **Ctrl + `**, and pick
what to paste.

- Keeps text (with its formatting), images and copied files
- Search as you type
- Pin what you use often
- Leaves out copies that password managers mark as private
- Everything stays on your PC: no account, no internet connection

## Keys

| Key | What it does |
|---|---|
| Ctrl + ` | Open or close the list (can be changed in the settings) |
| Up, Down | Choose an item |
| Enter, or click | Paste it |
| Shift + Enter | Paste it without formatting |
| Ctrl + P | Pin or unpin |
| Delete | Delete the item |
| Esc | Close |

RustClip can't paste into programs that run as administrator, because Windows blocks that. The item is
still on the clipboard.

## Build

Needs [Rust](https://www.rust-lang.org/tools/install) and, on Windows, the Visual Studio C++ build tools.

```
cargo run --release
cargo test
```

The app is for Windows 10 (1809) and later. It also starts on Linux, without the clipboard, to work on the UI.
`cargo run --example screenshots -- <folder>` saves pictures of the window.

- `src/clip.rs`: what a copied item is, and image conversion
- `src/store.rs`: history and settings (SQLite)
- `src/platform/windows.rs`: clipboard, shortcut and pasting
- `src/app.rs`, `ui/app.slint`: the app and its window

## Releases

Every push to `main` that changes the app (not just documents or workflows) is tested, built, given the next
version number and published on the [Releases](../../releases) page. If something fails, nothing is released.
For a bigger step, run the **Release** workflow from the Actions tab and pick `minor` or `major`. When the
Store is set up, each release also leaves a draft submission in Partner Center.

## Microsoft Store

`.github/workflows/store.yml` packages the app as an MSIX. The Store signs it. It does nothing until
these repository variables are set (Partner Center > your app > Product identity):

- `STORE_IDENTITY_NAME`, `STORE_PUBLISHER`, `STORE_PUBLISHER_DISPLAY_NAME`, `STORE_DISPLAY_NAME`
- `STORE_PRODUCT_ID`: only after the first submission, which has to be made by hand

Submitting also needs these secrets: `AZURE_AD_TENANT_ID`, `AZURE_AD_APPLICATION_CLIENT_ID`,
`AZURE_AD_APPLICATION_SECRET`, `SELLER_ID`.

## License

[MIT](LICENSE). The user interface is made with [Slint](https://slint.dev), used under its royalty-free license.
The licenses of all included libraries are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt); after changing
dependencies, update it with `python3 scripts/notices.py`.
