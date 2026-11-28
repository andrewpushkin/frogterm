# Settings portal — design

Date: 2026-11-28. Status: draft for the owner's approval.

## Intent

Settings stop being fixed at build time. They live in a **configuration file**
the device reads when it runs; a **settings web page**, served by the device
itself, edits that file. No reflashing to change the album, calendars, Wi-Fi,
times or look.

The emulator gets the same modes and serves **the same HTML**; it is built
first, the firmware follows.

## What the owner decided

- A **10-second hold of the right button** (Next): settings mode as a **Wi-Fi
  client** — the device joins the configured Wi-Fi and serves the page there.
- A **10-second hold of the green button**: settings mode as a **Wi-Fi access
  point** — the device makes its own network and serves the page on it.
- In settings mode the screen shows the **Wi-Fi network name** and the
  **page address**.
- A **green press** in settings mode returns to normal mode.
- Settings are a **configuration file**, not build-time values.
- Format: keep **`config.toml`**, read and written by a **small reader in
  `core/`** (approach A below).
- Emulator first, with the same HTML as the device.

## Approaches (for the file format)

| | Approach | Trade-off |
|---|---|---|
| **A (chosen)** | Keep `config.toml`; a ~100-line reader/writer in `core/` for its flat shape (`key = "text"`, numbers, lists of text, `#` comments) | Owner's existing file keeps working, same code on device and PC, small; unusual TOML (tables, multi-line strings) is refused with a clear error |
| B | The `toml` crate on the device too | Full TOML, nothing to write; a few hundred KB of firmware, against the small-crates rule for `core/` |
| C | Switch to JSON (`serde_json` is already in `core/`) | No new code; loses comments, the owner's file must be converted |

## Goals

- Every setting of `config.toml` can be changed from a phone browser.
- One page, one form handler, one validator, one file format — in `core/`,
  used by both the firmware and the emulator.
- The device works with no file at all (first flash): it goes straight to
  access-point settings mode.

## Non-goals

- ~~No OTA firmware update from the page.~~ Added later (owner): see
  "Firmware update from the page" below.
- No accounts or login on the page.
- No captive-portal pop-up tricks (DNS hijack) in the first version — the
  address on the screen is typed in by hand.

## Anti-goals

- Saving a setting that breaks the device: the page never writes a file that
  the validator refuses.
- Losing the owner's comments in `config.toml` when the page saves.
- Secrets (Wi-Fi password, secret calendar links) appearing in logs.

## Behaviour

### Buttons

- **Every button works on release** (owner): the press chirp, the busy pips,
  the action all come when it is let go. A press shorter than 10 s then does
  exactly what it does today (green: sync; side buttons: browse).
- **The one thing that happens while a button is down** (owner): once green
  or right has been down **10 s**, settings mode starts right then (with the
  press chirp), without waiting for the release; the release after it does
  nothing. Green → access point; Right → Wi-Fi client. Left held 10 s is still
  a normal Left press on release.
- Waking from deep sleep works the same: the press wakes the chip, the
  firmware watches the pin until release (a press) or 10 s (settings mode).
  Left still down after 60 s (stuck, or lying on it) counts as released then.

### Settings mode

- **Access point** (green): open network named `frogterm-setup`; page at
  `http://192.168.4.1/`.
- **Wi-Fi client** (right): joins `wifi_ssid`; page at
  `http://<device IP>/`. If joining fails: error beep, back to normal mode
  (the screen is not touched).
- The panel shows a settings screen: title, network name, page address, and
  "press green to finish". Drawn by `core/` (same screen in the emulator).
- The **LED is on** for the whole of settings mode.
- In settings mode (owner, later): a 10-s hold of green or right switches
  to that network's settings mode, as from sleep (the device restarts into
  it); a green press finishes, with the press chirp.
- **Green press** → leave settings mode: the page server and Wi-Fi stop, and a
  normal green-button sync runs with the (possibly new) settings. Side presses
  in settings mode are ignored with the busy pips.
- **Timeout** (my call): 15 min with no request to the page → leave settings
  mode as if green was pressed, so a forgotten device does not drain the
  battery.
- **Panel rest** (my call): the settings screen is drawn at once even while
  the panel rests (rare, owner-initiated). The sync after leaving follows the
  normal rest rule.

### The page

- One HTML page with a form: every key of `config.toml`, grouped as in
  `config.example.toml` (photos, time zone, weather, calendars, look, device).
  Calendars and update times as one-per-line text areas.
- Secret fields (Wi-Fi password, calendar links containing `/private-`) are
  shown **empty with "unchanged" as placeholder** (my call); left empty, the
  stored value stays.
- **Save** → the form is validated with the same rules as today's
  `Config::parse`; on error the page comes back with the message and nothing
  is saved; on success the file is written and the page says "Saved — press
  the green button to finish".
- Plain HTML + a little CSS, no external resources (the
  access point has no internet). Embedded in the binary from `core/`.

### The file

- **Emulator**: the `--config` file (default `config.toml`), read at every
  wake and rewritten by the page.
- **Device**: the same text in NVS (blob `config`, a few KB, wear-levelled).
- **Settings empty → settings mode at start** (owner): no file, an empty one,
  or one the validator refuses (my call: the device cannot run on it either)
  → access-point settings mode at power-on, on the device and in the
  emulator. Leaving it with green while the settings are still unusable
  stays in settings mode (error beep).
- Writing **keeps the file's own lines**: a changed key's value is replaced in
  place, comments and order stay; a key that was missing is appended; a key
  set back to its default stays written (simple, explicit).

## Where the code goes

- `core/src/config.rs` (new): `Config`, the flat-TOML reader, the in-place
  writer, the validator (moved from `pc/src/config.rs`, `serde`/`toml` no
  longer needed for it).
- `core/src/portal.rs` + `core/src/portal.html` (new): the page, form decoding
  (`application/x-www-form-urlencoded`), and one function both servers call:
  request (method, path, body) + current file text → response + new file
  text if saved.
- `core/src/buttons.rs`: hold detection (press vs 10-s hold) as a pure,
  tested state machine fed with pin levels and time.
- `core/src/layout.rs`: the settings screen.
- `pc/`: hold detection in the window (mouse or key held 10 s); a small HTTP
  server on `std::net::TcpListener` (no new crate) calling `core::portal`.
  Access-point mode is pretended: the screen shows `frogterm-setup` and the
  PC's address; client mode shows `wifi_ssid` and the PC's LAN address.
- `firmware/` (second step): config from NVS instead of `build.rs`
  (`build.rs` stops baking settings, `settings.rs` goes), Wi-Fi AP / client
  and `esp-idf-svc`'s HTTP server calling `core::portal`.
- README and `config.example.toml` comments updated (no more "flash again
  after changing it").

## Left to the builder

- Port numbers for the emulator's server (8080 suggested, next free if taken).
- Exact look of the page and of the settings screen, within the inks and the
  existing fonts.
- Whether the firmware's first step keeps a build-time `config.toml` as a
  seed for an empty NVS (handy for the owner's own device) — off by default.
  Owner later: `make flash` never touches the settings; `make settings`
  copies `config.toml` into the device over the serial port (checked by the
  device, refused whole if it cannot run on it).

## After an update (added later, owner)

- For 24 h after a new firmware version first runs, the screen shows
  "Updated 28.11.2026 19:50 · version 112. This message will be hidden after
  24h" (local time); the settings screen shows the running version.
- My calls: any new version counts (automatic update, upload, USB flash),
  noted at the first wake that knows the time (`State.firmware`,
  `State.updated_at`); the line goes under the photo counter (the top centre
  is a portrait photo's date), with or without the boxes; the emulator has no
  version and shows none.

## Hold sounds (added later, owner)

- A button beeps when it goes down (the press chirp, no longer on release);
  held 5 s it ticks once a second (5–9 s); at 10 s a long beep (3 s) and the
  feature starts; then quiet. My calls: these sounds come where a press or
  hold acts — from sleep every button, in settings mode green and right;
  while the device is busy, presses keep the busy pips on release.

## Showing the boxes (added later, owner)

- Setting `show_boxes` (true / false, on by default): the calendar and
  weather boxes over the photo. A checkbox on the page, and a 10-s hold of
  the left button turns it the other way (the press chirp at the 10-s mark;
  left's hold replaces "left held 10 s is a press" and the 60-s stuck rule).
- Owner: the hold changes the boxes and nothing else — the photo on the
  panel is drawn again with or without them (no sync, no other photo).
- My calls: off draws the photo only (the photo counter stays). Stored
  photos are now plain; the boxes' veil is added when the screen is drawn,
  as an even 4x4 pattern of white pixels over the dithered photo (before:
  lightened in RGB before dithering, which baked it into the stored photo).
  Photos stored the old way are replaced once by the next update
  (`State.plain_stock`). While the panel rests the hold gets the busy pips.

## Firmware update from the page (added 2026-11-28, owner)

- The settings page gets a **Firmware** box: the running version, a file
  picker for a release's `firmware.bin` and Install. A few lines of
  JavaScript send the file as the request body (`POST /update`) and show the
  upload's progress; the settings form stays plain HTML.
- The device writes it to a **second app slot** while it keeps running,
  refuses anything that is not a whole ESP32-S3 app image with frogterm's
  version tag (e.g. `firmware-full.bin`, another project's firmware, a cut-off
  upload), then leaves settings mode and boots it. Settings, stored photos
  and weather stay.
- **Checksum** (owner, later): the last 32 bytes of an app image are the
  SHA-256 of all before it (the build appends it); the device computes it
  while the file streams in (upload or automatic update) and refuses a
  mismatch as damaged, before ESP-IDF's own check; the emulator checks the
  same way (core `sha256`, `firmware::HashCheck`, no new crate).
- **Rollback** (owner approved): a new firmware that crashes or hangs before
  its first normal deep sleep is thrown out at the next restart and the
  previous one boots again. Needs the bootloader built with the firmware
  (rollback on) instead of espflash's own.
- **Flash layout** (owner: keep the pictures where they are, the flash has
  room): `otadata` + `ota_0` + `ota_1` (3 MB each) in the unused space after
  `screens`; `factory`, `photos`, `screens`, NVS unchanged. One USB flash
  brings the new layout and bootloader; after it, updates come from the page.
  A device on the old layout says so on the page instead of updating.
- USB flashing (`make flash`, the browser installer) erases `otadata`, so the
  firmware just flashed is the one that runs.
- The emulator shows the same box and checks an uploaded file the same way,
  but installs nothing.
- **Automatic update** (owner, added later): setting `auto_update` (true /
  false, on by default; a checkbox on the page). Every sync reads
  `version.txt` on the GitHub Pages site and, if it names a higher release
  than the running one, installs that release's `firmware.bin` from the same
  site, then restarts into it at once (owner); the new firmware does that
  sync itself, as a full sync (after the panel's rest if one is running). My calls: the Pages site, not the GitHub
  API (no rate limit, the files of one CI run); the version baked into every
  firmware is the count of commits pushed to GitHub (owner; local builds
  too, so they update like releases); one without a number stays; a release that was installed and rolled back
  is not installed again.
