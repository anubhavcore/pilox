# Copyright and licences

Pilox
Copyright (C) 2026 anubhavcore

This program is free software: you can redistribute it and/or modify it under the terms of version 3 of the
GNU General Public License as published by the Free Software Foundation.

This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the
implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License
in [LICENSE](LICENSE) for more details.

## Additional permission under GNU GPL version 3 section 7

If you modify this Program, or any covered work, by linking or combining it with the Microsoft Edge WebView2
SDK, its loader (WebView2Loader.dll) or the WebView2 Runtime (or a modified version of them), containing parts
covered by Microsoft's terms for them, the licensors of this Program grant you additional permission to convey
the resulting work.

## What others made

| Part | Where | Licence |
|---|---|---|
| Rust libraries | `Cargo.lock`; downloaded by cargo, not in this repository | MIT, Apache-2.0, Zlib, Unlicense or Unicode-3.0 |
| WebView2Loader.dll | comes with the `webview2-com-sys` library, placed beside pilox.exe by `build.rs` | [licenses/WebView2.txt](licenses/WebView2.txt) |
| Quicksand (font) | `assets/fonts` | SIL Open Font License 1.1, [assets/fonts/OFL.txt](assets/fonts/OFL.txt) |
| Material Icons (Google) | drawn into `assets/remote/index.html` | Apache-2.0, [licenses/Apache-2.0.txt](licenses/Apache-2.0.txt) |

Bahnschrift, Segoe UI and Segoe Fluent Icons are used from Windows and are not part of Pilox.

Mochi's drawing, `assets/mochi/source/mochi_sheet.png`, was made for Pilox by its author with Google's generative
AI (the file says so itself). `scripts/mochi_rig.py` cuts it into the parts in `assets/mochi/rig`.

The picture behind the screenshots, `packaging/store/backdrop.jpg` (also seen in `docs/images`), was made by Pilox's
author with generative AI. It is not part of the program.

`scripts/package.ps1` puts all of these texts, with each library's own, into the file
THIRD-PARTY-NOTICES.txt that goes with every download.

Windows is a trademark of Microsoft. Claude Code is a product of Anthropic and Codex one of OpenAI. Pilox is not
made or endorsed by any of them.
