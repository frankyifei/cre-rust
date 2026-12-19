# KOReader x86 Emulator Probe

For verifying cre-lib behavior inside the **real KOReader x86 emulator**,
rather than only running Rust unit tests or our own probes. In particular:

- which image a long-press on an image actually opens;
- which page an image belongs to after pagination;
- blank first pages, image pages, and cross-page clipping;
- whether text selection or image hit-testing wins;
- conversion between real screen coordinates (device pixels) and layout
  coordinates (CSS pixels).

Contents:

- `probe.koplugin/`: a temporary KOReader plugin that navigates, long-presses,
  and takes screenshots according to `CRE_PROBE_*` environment variables;
- `run-probe.sh`: builds and deploys the x86 library, installs the plugin,
  starts the emulator, prints results, and removes the plugin on exit;
- this README.

## Prerequisites

- This repository (`cre-rust`), run from its root.
- A KOReader checkout with the x86-64 emulator built. `run-probe.sh` defaults
  `KOREADER_DIR` to `$HOME/koreader`; override it if yours lives elsewhere:
  ```bash
  export KOREADER_DIR=/path/to/koreader
  ```
- The x86 emulator library is `$KOREADER_DIR/base/build/x86_64-linux-gnu-debug/libs/libkoreader-cre.so`
  (`$KOREADER_DIR/koreader-emulator-x86_64-linux-gnu-debug/koreader/libs/` is
  a link to it). With `BUILD=1` (the default), the script builds the x86
  `libkoreader-cre.so` and copies it to both locations when present.
- GUI mode needs WSLg (`DISPLAY` / `WAYLAND_DISPLAY` available); use
  `HEADLESS=1` without a display.
- A test book on a WSL path, e.g. `~/books/juliet.epub`.

## Quick start

```bash
cd /path/to/cre-rust

# Real long-press: pages 1-4, long-press at (100,300) on each page and screenshot
tools/koreader-emulator-probe/run-probe.sh ~/books/juliet.epub hold 1,2,3,4

# Only check hit-testing, without opening the image viewer
tools/koreader-emulator-probe/run-probe.sh ~/books/zyj.epub image 1,2,3

# No window / no WSLg: SDL dummy
HEADLESS=1 tools/koreader-emulator-probe/run-probe.sh ~/books/zyj.epub pages 1,2,3

# Toggle embedded fonts through the real typeset menu path and sample RSS
tools/koreader-emulator-probe/run-probe.sh ~/books/zyj.epub fonts 1
```

By default it first builds `cre-lua` (`scripts/build-cre-lua-luajit-module.sh`)
and deploys it to the emulator. If it is already built, skip that:

```bash
BUILD=0 tools/koreader-emulator-probe/run-probe.sh ~/books/juliet.epub hold 3,4
```

`PAGES` accepts comma-separated 1-based page numbers or `all` (the plugin
walks every page; use with `HEADLESS=1` for large books).

## Modes

| MODE | Behavior |
| --- | --- |
| `hold` | Calls `ReaderHighlight:onHold({}, {pos=Geom})`, going through KOReader's real long-press path ("images first, then text"), opens ImageViewer, takes a screenshot, and closes it. |
| `image` | Calls `getWordFromPosition` / `getImageFromPosition` directly, without opening a viewer. |
| `pages` | Same as `image`, plus takes a screenshot of each page to inspect pagination/blank pages. |
| `footer` | After changing the font size, samples repeatedly: engine page count, footer-cached total pages, `getPartialRerenderingsCount()`, `hasPendingRerendering()`, and footer text, to check whether background relayout converges page counts and TOC. |
| `fonts` | Goes through the real `ReaderTypeset:onToggleEmbeddedFonts` path to toggle embedded fonts: first prints the `getEmbeddedFontList()` table, then turns them off and samples page count / `hasPendingRerendering()` / RSS repeatedly, then turns them back on and samples once more. |
| `toc` | Prints the first few entries and the last entry of `getToc()` (page / xpointer / title), then jumps to entry 3 using KOReader's own branch (use `GotoXPointer` if there is an xpointer, otherwise `GotoPage`) and reports where it landed, to diagnose "page number is right but tapping does not work". |

In `footer` mode with `CRE_PROBE_TURN=1`, each sample turns one page (closer to
real reading); otherwise it only forces a redraw.

`hold` mode is the only reliable way to determine "which image the long-press
opens". Calling `getImageFromPosition` alone is not enough to prove UI
behavior.

## Environment variables

| Variable | Default | Description |
| --- | --- | --- |
| `KOREADER_DIR` | `$HOME/koreader` | KOReader checkout |
| `KOREADER_SIMULATE` | `legacy-paperwhite` | Device profile: `legacy-paperwhite`, `kindle`, `kobo-forma`, `kobo-aura-one`, `kobo-clara`, `kindle-paperwhite`, `kobo-h2o`, `hidpi`; empty skips `--simulate` |
| `BUILD` | `1` | `0` skips build/deploy |
| `HEADLESS` | `0` | `1` uses `SDL_VIDEODRIVER=dummy` |
| `CRE_PROBE_X` / `CRE_PROBE_Y` | `100` / `300` | Screen pixel coordinates (not EPUB internal coordinates) |
| `CRE_PROBE_STEP` | `1.5` | Seconds to wait after `GotoPage` before acting |
| `CRE_PROBE_OUT` | `/tmp/cre_probe.txt` | Text results |
| `CRE_PROBE_SHOT_DIR` | `/tmp` | Screenshot directory; files named `cre_probe_pageN.png` |
| `CRE_PROBE_TIMEOUT` | `240` | Emulator timeout in seconds |
| `CRE_PROBE_LOG` | `$CRE_PROBE_SHOT_DIR/cre_probe_reader.log` | KOReader stdout/stderr; prints the last 40 lines on failure |
| `CRE_PROBE_VERBOSE` | `0` | `1` always prints the end of the log |
| `CRE_PROBE_FONT_DELTA` | `4` | `footer` mode: font size step in pixels |
| `CRE_PROBE_SAMPLES` | `30` | `footer` mode: number of samples (0.2 s each) |
| `CRE_PROBE_TURN` | `0` | `footer` mode: `1` turns one page per sample |

Additional plugin controls, passed through the environment for targeted
measurements (see `probe.koplugin/main.lua` for details):

| Variable | Default | Description |
| --- | --- | --- |
| `CRE_PROBE_START_DELAY` / `CRE_PROBE_SHOT_DELAY` | `3` / `1.0` | Seconds to wait after document ready / before a screenshot |
| `CRE_PROBE_NO_GOTO` | `0` | `1` keeps the reader's initial page instead of jumping to the first `PAGES` entry |
| `CRE_PROBE_CSS` | empty | Reprogram the "Style" choice, e.g. `html5.css` or `epub.css` |
| `CRE_PROBE_TYPOGRAPHY` | empty | Apply a real typeset handler setting, e.g. `word_expansion=10` |
| `CRE_PROBE_VIEW` | empty | Set view mode through the reader handler, e.g. `scroll` |
| `CRE_PROBE_TURNS` | `0` | Turn pages through the reader handler before probing |
| `CRE_PROBE_BENCH` / `CRE_PROBE_PAN` / `CRE_PROBE_PAN_STEP` | `0` / `0` / `40` | Time N page turns or finger pans (CPU time, turns and RSS) |

## Output

Example text results:

```
mode=hold pages=1,2,3,4 point=100,300
page=3 current=3 xp=/body/DocFragment[2]/body/div[8]/text().0
  onHold sent
  topmost=ImageViewer image_viewer=yes
page=4 current=4 xp=/body/DocFragment[2]/body/div[10]/text().0
  onHold sent
  topmost=ImageViewer image_viewer=yes
```

Screenshots:

```
/tmp/cre_probe_page3.png
/tmp/cre_probe_page4.png
```

Example `footer` mode output (page-count changes while background relayout
converges):

```
right after the change live=2007 partial=1
t=0.2s live=2003 footer_pages=2003 partial=2 current=1634 pending=true text="1658 / 2003"
t=0.6s live=1977 footer_pages=1977 partial=18 current=1658 pending=false text="1658 / 1977"
```

Example `fonts` mode output (toggling embedded fonts through the real menu
path):

```
fonts list=FZBeiWeiKaiShu-S19_GB18030 | STXingkai | Song pages=1631 current=15 rss=146416KiB
fonts toggled off pages=1631 partial=1 rss=103692KiB
fonts off t=0.4s pages=1631 current=15 pending=true rss=120380KiB
fonts on t=0.6s pages=1631 current=15 pending=false rss=156572KiB
```

Check screenshots with an image viewer:

- If the screenshot after long-pressing page 3 shows "three girls", it returned
  the illustration on page 3;
- If it shows the "Romeo and Juliet" cover, it wrongly picked the image from
  page 4.

## Important notes

1. **`/tmp` is a WSL path, not a Windows path.** From Windows, read it via
   `\\wsl.localhost\Ubuntu\tmp\...`, not `C:\...`.
2. `run-probe.sh` uses `trap` to remove `plugins/creprobe.koplugin` on exit. If
   the process is `kill -9`ed, remove it manually:
   ```bash
   rm -rf "$KOREADER_DIR/plugins/creprobe.koplugin"
   ```
3. `get_client_bounding_rect()` returns coordinates **relative to the current
   viewport scroll**. `render_page()` leaves scroll at the last rendered page;
   when writing image hit-test probes, explicitly set scroll to the target
   page's top inside `image_data_at()`, and do not subtract `page_top` again.
4. KOReader's long-press order is "first `getImageFromPosition`, then text if no
   image". So any wrong image rectangle shows up as "cannot select text, opens
   an image instead".
5. Pass test books as WSL paths, e.g. `~/books/juliet.epub`, not
   `J:\kindle project\...`.
6. This tool is for development verification only; do not commit temporary
   screenshots or plugins to the repository. The plugin itself lives in
   `tools/koreader-emulator-probe/probe.koplugin/` and is copied into KOReader
   only at runtime.
7. When hiding "empty elements", distinguish them: empty `h1`..`h6` are usually
   converter garbage and can be hidden; empty `p`/`div` may be `clear:both` or a
   spacer and must not all be `display:none`. Hidden title pages in
   12.epub/13.epub use `<p class="cb"></p>` to clear floats; hiding it merges
   the title page with the next page.
