# Flint

A native GTK4 command launcher for Linux (Wayland / Hyprland). Alt+Space.

Flint 0.4 is a public, local-first release. It includes the launcher and productivity features listed below; it does not claim compatibility with Raycast's proprietary store or extension runtime.

![Flint](share/flint.png)

Flint stays resident: the first launch keeps a daemon so clipboard history, notes, dictation, and Ask AI stay warm. On Wayland, clipboard history listens with `wl-paste --watch` (install `wl-clipboard`) so it records copies made in other apps, not only while Flint is focused.

Flint opens as a normal desktop window. Under Hyprland it floats centered at
980×400 on the first frame (`no_anim` so it does not tile large then shrink),
then grows with the results (weather card, agenda, GIFs, web results, Ask
transcript) up to about 980×900. It stays resizable, with a title bar; closing
the window hides it while the resident process remains warm. Like Raycast, it
also hides when another window takes focus (**Hide on focus loss**, `set:blur`).
Flint installs its float rule at daemon start in whichever syntax your Hyprland
speaks (Lua 0.55+, `windowrule` 0.53–0.54, or `windowrulev2`);
[`share/hyprland.conf`](share/hyprland.conf) has all three if you prefer a
static rule.

## Install

Build dependencies are a Rust toolchain, GTK4, GLib, Pango, Cairo, Graphene,
and `pkg-config`. Runtime integrations use `curl`, `xdg-open`, and optionally
`secret-tool` (recommended for keyring-backed AI credentials).

```sh
git clone https://github.com/aco-linux/flint.git
cd flint
make install
```

That puts `flint` in `~/.local/bin` and a desktop entry under `~/.local/share/applications`. To refresh an existing checkout from origin, rebuild, install, and restart the resident daemon:

```sh
make update
```

`make update REF=origin/main` tracks a different ref. Then bind it:

```
exec-once = flint --daemon
bind = ALT, SPACE, exec, flint
bind = SUPER SHIFT, R, exec, flint --windows
bind = SUPER SHIFT, F, exec, flint --files
```

On Omarchy, Super+Space stays the system menu. Bind Flint to Alt+Space in `~/.config/hypr/bindings.lua`. A full snippet is in [`share/hyprland.conf`](share/hyprland.conf).
Optional extra binds (focus 25m, dictate to app, clipboard, files, windows) live in [`share/flint-binds.conf`](share/flint-binds.conf). Flint copies that file to `~/.config/hypr/flint-binds.conf` only when the path is missing — it never overwrites `hyprland.conf`. Source it yourself:

```
source = ~/.config/hypr/flint-binds.conf
```

Caps Lock as Hyper is not a launcher feature. A keyd/kanata snippet is in [`share/keyd-hyper.conf`](share/keyd-hyper.conf); Flint does not ship a remapper.
When upgrading from 0.1, replace the old `dev.flint.Launcher` window-rule class
with the release ID `dev.flint.launcher` so the centered floating rule still applies.

## Modes

| Prefix | Mode | Also |
| --- | --- | --- |
| _(empty)_ | Apps, files, calc, extensions | Alt+Space |
| `file` / `f` / `find` | Search Files (type, name, or path) | `--files` |
| `win` | Window switcher | `--windows` |
| `clip` | Clipboard history | `--clipboard` |
| `;` / `snip` | Snippets | `--snippets` |
| `note` | Notes | `--notes` |
| `?` / `ask` | Ask AI | `--ask` |
| `voice` | Dictation | `--voice` |
| `set` | Settings | `--settings` |
| `store` | Store | `--store` |
| `link` / `links` | Quicklinks | type `+name url` to save |
| `calc` / `=` | Calculator + history | dates, percents, math |
| `emoji` | Emoji | `:smile:` or a keyword; Enter pastes |
| `content` / `content:` / `in:` | File contents | ripgrep; Files mode also accepts `content <q>` |

A word prefix switches modes only once you type the space after it (`clip `,
`calc `, `n `). The bare word stays in root search, so `n` on the way to
Neovim or `calc` on the way to Calculator never flips the list into another
mode; each mode also has a root row (`Clipboard History`, `Calculator`, …) that
Enter opens. Symbol prefixes (`?`, `;`, `=`) switch immediately.

Type `+keyword` in snippets to save the clipboard. Type `+title` in notes to create one. Prefix `>` to run a command, `$` to run it in a terminal.

Root search is intent-aware, closer to Raycast than a fixed 12-row list:

- Type `we` and Flint already means weather: it geolocates you and fills in the current conditions. Full sentences work too: “what’s the weather”, “is it going to rain”, “what’s on my calendar today”, “what’s in my inbox”.
- Apps, calc, commands, and windows paint on the same keystroke. Windows come from the Hyprland event socket, not a poll. Nothing else is scheduled unless you actually asked for a file or live weather.
- Ranking cares when you last used something, not just how many times. An app from yesterday beats one you hammered two years ago. Typing the start of a name is no longer 200× heavier than a habit.
- After you pick a result for a query, Flint remembers it (`sl` → Slack). The next time that query (or a prefix of it) is typed, that item is row 0 — except a complete calc expression, which stays on top. With **Context-aware search** (default on), a pick while Firefox is focused is remembered for Firefox first, then for any app. **Clear learned choices** (keyword `forget`) drops that map.
- Opening Flint snapshots the focused Hyprland window (class and title) before the launcher is shown. Layouts, quicklinks, and snippets may set an optional `app` field; matching the focused class boosts them. An empty query also offers Paste / Search / Ask on clipboard text copied in the last 10 seconds, and a file row when the focused editor title contains a real path. Turn this off with `set:context` or Settings.
- Title matches beat subtitle and keyword hits. Kind labels (`APP`, `FILE`) are not searchable. Exact title > prefix > word/initials (`vsc`, `yt` → YouTube, `gh` → GitHub, `pass` → 1Password, `office` → LibreOffice) > an exact keyword (`paint` → Pinta, `browser` → Firefox) > a run inside the title (`vim` → Neovim) > keyword prefix. Words split on spaces, camelCase, and digits. Nucleo scores are divided by title length so long names do not inflate rank.
- Apps are searchable by their generic name (“Web Browser”, “Terminal”) and program name (`nvim`, `code`, `gimp`) as well as their title and keywords.
- Guesses never outrank a real match. Emoji appear in root only for an exact emoji name, below apps (`fire` is Firefox, then 🔥); `:fire` or a pasted glyph puts them first. A PATH binary's “Run …” row sits below any app match. A misspelling guess (`wether` → weather) shows the card under real title matches, and a word your catalog already knows is never treated as a misspelling (`lock` stays Lock screen, not the clock; `fire` stays Firefox, not “files”).
- Ties break by last-used time, then title. Type-words like `video` or `pdf` reserve the top rows for files unless an app's title matches the word (`code` → VS Code, `text` → Text Editor); `weather` is live weather on the first frame, not ☔.
- Swapped letters count (`weahter` → weather). Missing letters still do (`wthr` → weather).
- A result can *show* something: live weather, a photo or video thumb, a document snippet. That is not the same as an icon, a title, and Enter.
- Misspellings are handled across apps, files, types, notes, and settings — not a fixed example list. `markdwon` still finds markdown, `readne` still finds `readme.md`, `firfox` still ranks Firefox if that app is installed.
- Selecting a result also fills the side preview: images, video frames, audio cover art and tags, the start of a document, a folder listing, or in-pane playback when GStreamer is installed. Space play/pauses video or enlarges an image; Esc returns to the list; Enter opens the default player. `media.hide_on_external_play` (default off) hides Flint only if you want that.
- Thumbs reuse the Freedesktop cache (`~/.cache/thumbnails/large/`) when another app has already generated them.
- Type `markdown`, `pdf`, `images`, `*.rs`, or `type:md readme` to list matching files from home (and, when `plocate`/`locate` is available, the rest of the disk). Arrow keys and Page Up/Down scroll the full set.
- Open **Search Files** (`file`, Ctrl+F, or `flint --files`) for the dedicated long list. An empty query shows recent and frequently opened files.
- Calculator, unit conversion (`10 km to mi`, `32f`), hex and `rgb()` colors (`#ff5a1f`, `rgb(255, 90, 31)`), PATH binaries, and well-known folders (`Downloads`, `Documents`) appear as instant answers. The result is right-aligned on the row; Enter copies calc/convert/color without closing Flint.
- `?` / `ask` / a question in root streams the first ~120 characters of the model reply onto the Ask row (250 ms after you pause). Enter still opens the transcript. Changing the query cancels the stream.
- Web results (DuckDuckGo HTML, 300 ms debounce, cap 6) appear on a Web intent, a trailing `?`, or a three-word query with no title-prefix app hit. Instant Answers prepend when present. A browser row is last. Single-token app names never fetch. Settings: **Web search** / `set:web` / `web.provider` (`ddg-html`, `instant`, `off`).
- Emoji by `:shortcode:` (`:fire:`), or in `emoji ` mode by name (`emoji smile`). Time in a city (`time in tokyo`) or a difference (`nyc vs london`) uses a static offset table, not DST.
- `tr fr hello`, `translate es …`, `en:de thanks`, and `define widget` are Ask AI prompts (output only the translation or definition).
- `content:needle` or `in:needle` searches file contents with ripgrep (`--max-count 1` over home and extra folders). Typing an app name never starts ripgrep or OCR.
- Pick color if `hyprpicker` / `wl-color-picker` is installed. OCR and QR on an image (Ctrl+K) or a clipboard PNG if `tesseract` / `zbarimg` are on PATH.
- Date and percent math too: `today + 7d`, `100 days from now`, `days until 2026-12-25`, `20% of 80`, `20% off 80`, `80 + 20%`. Type `calc ` (with the space) or `=` for recent answers (not dumped on an empty root query).
- Ctrl+K opens an action panel on the selected result (pin favorite, set alias, copy path, paste, open with, window layouts, quit, uninstall). Ctrl+? still opens Ask AI. Ctrl+F files, Ctrl+N notes, Ctrl+, settings stay.
- Window layouts: halves, quarters, maximize, center, almost-maximize, next/previous display. `layout +name` saves the current arrangement; apply a saved layout from root or the window switcher.
- Quit, force-quit, and quit-all (with a confirm step). Uninstall a mapped pacman or Flatpak app from the action panel.
- Screenshot, region, record, and annotate (grim / slurp / wf-recorder / satty). Switch display resolution from `hyprctl` modes.
- Snippets expand `{clipboard}`, `{date}`, `{time}`, `{datetime}`, `{day}`, `{increment}`, and strip `{cursor}` on paste.
- Quicklinks (`link`) open URLs, folders, or files. `{argument}` / `{Query}` is the rest of the query after the keyword. `+gh https://github.com/search?q={argument}` saves one. Defaults: Downloads, Documents, GitHub search.
- Aliases: in the action panel, type a nickname then run **Set alias**. If the filter is empty, Flint puts `alias:` in the search box — finish the name and Enter. Aliases boost root ranking and match as keywords.
- Pin favorites from the action panel; they float to the top of an empty root list.
- Result caps live in Settings (`max-results`) and `~/.config/flint/config.json` under `general.max_results` and `files.max_results`. Root search uses `general.max_results` as written (no hidden floor of 24). Extra folders go in `files.search_roots`.
- Aliases, favorites, quicklinks, and custom layouts are loaded into memory with the catalog. Typing does not re-read `flint.db`; changing an alias or pin from the action panel updates the in-memory index on the same frame.
- Live file / GIF / calendar / mail / web rows never reshuffle the list you are already looking at. They insert at their scored position only when that is at or below the current selection; otherwise they append. Weather stays on row 0 while that intent is active.

## Honest status

| Works | Not 1.0 |
| --- | --- |
| Daemon hide/toggle, apps, calc (math, dates, percents, history), clipboard pin/rename/edit, notes, snippets with placeholders, quicklinks, aliases, favorites, action panel, confetti, window layouts, quit/uninstall, screenshot/record, display resolution, settings, store browse | Extensions: `List`, `Detail`, `Form` as a list of fields, `confirmAlert`, `getSelectedText` (primary paste). No `Grid` layout, menu-bar, extension OAuth, AT-SPI app-menu search, or preference editing |
| Installed Vicinae / Raycast extensions run in a Node host (real React + `@vicinae/api`) | Extensions are **off by default** and run unsandboxed as your user when you opt in |
| Ask AI against local Ollama / LM Studio / llama.cpp and configured cloud APIs | Consumer ChatGPT and Claude plans do not include API usage |
| In-app DuckDuckGo HTML results (Instant Answer as a bonus first row) | `searxng` / Brave API keys are not wired; those `web.provider` values use DuckDuckGo HTML. Set `web.provider` to `off` to disable |
| In-pane `gtk4::Video` / `MediaFile` when GStreamer is on the system | No hard GStreamer link; missing plugins fall back to the default player |
| `pw-record` + voxtype dictation into the search box | Third-party script-commands are **off by default** and run as `sh` / `python3` / `node` with no signature when you opt in |
| PKCE OAuth + loopback `127.0.0.1` + refresh tokens | Ask AI can call native Flint tools (calendar, weather, iCloud inbox, Instant Answers). MCP stays a prompt primer and cannot run `tools/call`. MCP spawn is **off by default** |

## Ask AI

Local models first. Flint scans Ollama (`http://127.0.0.1:11434`), LM Studio (`:1234`), and llama.cpp (`:8080`) and lists whatever is already running.

Flint supports Google Gemini API OAuth and standards-compatible custom OAuth
providers. Configure a desktop client ID, authorize URL, token URL, scopes, API
endpoint, and model in Settings. The system browser handles sign-in; Flint uses
PKCE S256 and an exact `127.0.0.1` callback, refreshes expiring access tokens,
and refuses to send an OAuth token to a different API origin.

OAuth authorizes API access only when the provider supports it. A consumer
subscription is not automatically an API entitlement: ChatGPT plans and Claude
plans are billed separately from their developer APIs. OpenAI and Anthropic are
therefore configured with provider API keys, not unsupported consumer OAuth.
Google OAuth also requires the Google Cloud quota project ID in Settings.

Credentials are stored in the Linux desktop Secret Service when available. On
desktops without a usable keyring, Flint falls back to a mode-`600` credential
file and reports that choice after saving. Local models need no credential.

## Dictation

Enter starts an in-app recording (`pw-record`). Enter again transcribes with voxtype and **fills the search box**. Esc cancels. The WAV is deleted after transcribe or cancel.

## Store

Raycast’s App Store is proprietary and is not connected. Flint’s store:

- Vicinae extensions from [`vicinaehq/extensions`](https://github.com/vicinaehq/extensions) — installed commands show up in root search and run in Flint when you opt in
- MCP servers (filesystem, git, fetch, memory) — listed for the model as a primer, only if you enable MCP in Settings
- Sync of the public [`raycast/script-commands`](https://github.com/raycast/script-commands) repo — running them requires the Settings toggle

## Extensions

Flint runs Vicinae and Raycast-style extensions as one Node process per command. The host (`share/runtime/flint-host.js`) loads real `react` 19 and `@vicinae/api`, drives them with a small `react-reconciler`, and streams the host-element tree to Flint as JSON. Flint paints that in its normal result list.

- Install from the Store, then enable **Run installed extensions** in Settings. Commands appear in root search under the extension's name.
- First launch runs `npm install` once into `~/.local/share/flint/runtime/` (pinned `react`, `react-reconciler`, `@vicinae/api`, `esbuild`) and bundles the command with `esbuild` when sources change. `node` and `npm` must be on `PATH`.
- Enter runs the item's first action, Shift+Enter the second. Esc pops a pushed view, then leaves the extension. Hiding the window keeps a running view-command alive.
- Supported: `List` (sections, accessories, keywords, icons), `Detail`, `Form` as a list of fields (Enter edits like clipboard rename; checkbox toggles; Submit is a row), `ActionPanel`, `useNavigation`, `showToast`, `showHUD`, `Clipboard`, `LocalStorage`, `Cache`, `getPreferenceValues` (manifest defaults), `getSelectedText` (`wl-paste --primary`, then clipboard — never AT-SPI), `confirmAlert` (Confirm / Cancel rows), `open`, `runInTerminal`, `closeMainWindow`, `popToRoot`, no-view commands. `@raycast/api` imports are aliased to `@vicinae/api`.
- Not yet: `Grid` layout (grids render as lists), `MenuBarExtra`, search-bar dropdowns, extension OAuth, command arguments, editing preferences in Settings, file-search RPC, focused-app menu search (no AT-SPI). Calendar, meetings, Notion, and typing trainers belong in the Store, not core.
- A view-command Node process is killed after ~5 minutes with no messages so RSS drops. Idle RSS is unchanged when **Run installed extensions** is off.
- Extension `console.log` output goes to Flint's stderr, tagged with the extension name. `LocalStorage` lives in `~/.local/share/flint/extensions/<name>/`. Settings lists one row per installed extension (defaults only).

## Privacy and safety

- Config, credential fallbacks, snippets, notes, and clipboard files are mode `600` under directories mode `700`
- Clipboard history skips common secret patterns (API keys, tokens, PEM blocks)
- Context-aware search (default on) keeps the focused Hyprland class/title in memory at show-time and may store class next to a learned query; titles are not stored. Off disables that. Never AT-SPI
- Attaching clipboard to Ask AI redacts the same patterns
- HTTPS AI / OAuth calls keep bearer tokens out of `ps` (curl `-K` config file, then deleted)
- Unsigned script-commands, MCP process spawn, and installed extensions are off until you turn them on; extensions run as Node with your user's privileges
- OAuth callback accepts only the expected HTTP/1.1 `GET /callback`, exact loopback Host/port, and constant-time state match
- OAuth tokens are bound to the selected provider and API origin and are refreshed without putting secrets on process arguments

See [SECURITY.md](SECURITY.md) for controls and vulnerability reporting, and
[PRIVACY.md](PRIVACY.md) for local/external data flow.

## Paths

- Config: `~/.config/flint/config.json`
- Auth metadata or credential fallback: `~/.config/flint/auth.json`
- API-key fallback (when no Secret Service is available): `~/.config/flint/api-keys.json`
- User store: `~/.local/share/flint/flint.db` (clips, notes, snippets, aliases, favorites, calc history, usage, learned choices, per-app `choice_context`, quicklinks, layouts, quit-keep). Existing `*.json` files are imported once and renamed to `*.json.bak`
- Extension runtime: `~/.local/share/flint/runtime/` · installed extensions: `~/.local/share/flint/store/vicinae/<name>/` · their storage: `~/.local/share/flint/extensions/<name>/`

Existing Rayblast files are copied over on first launch. Stale Rayblast defaults (OpenAI provider + Ollama endpoint, “You are Rayblast”, `voice.engine: voxtype`) are rewritten to Flint defaults.

## Build

```sh
cargo test
cargo build --release
```

License: MIT. Issues and PRs: [github.com/aco-linux/flint](https://github.com/aco-linux/flint).
