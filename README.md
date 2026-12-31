# Tapline

A desktop HTTP(S) inspector for Android, iOS Simulator and web apps, written entirely in Rust.
It works like the network tab of browser dev tools, for every app you point at it.

## Install

On a Mac with macOS 12 or newer, Apple or Intel, paste this into Terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/phamanh1289/tapline/main/install.sh | bash
```

Tapline then finds new versions by itself and installs them with one click. For Android it needs `adb`; if there is none,
the sidebar offers to get it from Google. Press `F1` for the guide, in English and Vietnamese.
To remove everything again: *About Tapline > Remove Tapline from this computer*.

A preview for Windows is with each [release](https://github.com/phamanh1289/tapline/releases). It has not been tested on
a real computer, and watching a browser that is already open works on Macs only.

### Cài đặt (tiếng Việt)

Mở Terminal, dán dòng lệnh ở trên rồi nhấn Enter. Đổi ngôn ngữ trong *Settings > Language / Ngôn ngữ*.
Có lỗi thì mở *Giới thiệu Tapline > Lưu log* và gửi file đó kèm mô tả.

## Build it yourself

Needs Rust 1.95 or newer.

```sh
cargo run --release                      # build and start
cargo test
bash scripts/bundle-macos.sh --install   # build Tapline.app and copy it to /Applications
bash scripts/auto-update.sh              # do that again whenever this folder changes, until Ctrl+C
```

Publishing a version is described in [docs/RELEASING.md](docs/RELEASING.md).

## Inspect something

**Android over Wi-Fi, no cable.** Choose *Connect a phone over Wi-Fi* in the sidebar. On the phone (Android 11 or
later), open *Developer options > Wireless debugging > Pair device with QR code* and scan the code, as in Android
Studio. Tapline connects, sets the proxy and starts inspecting. The phone connects by itself the next time it is on
the same network with Wireless debugging on. On macOS, allow Tapline to find devices on the local network when asked.

**Android emulator or USB phone.** Turn the device on in the sidebar. Tapline runs `adb reverse`
and sets the device proxy, so no Wi-Fi setup is needed.

**HTTPS on Android.**
- Debug builds (`debuggable`): nothing to do. Tapline makes the app trust it while it runs, see below.
- Google APIs emulators: *Install HTTPS certificate* adds a system certificate until the emulator restarts.
- Release builds on phones: *Install HTTPS certificate*, then finish in the phone's settings; Android requires that step
  to be done by hand. The app must also trust user certificates; the snippet is in *More > Setup guide*.

If this computer disappears while a phone is inspected, a small script on the phone removes the proxy after about 20
seconds, so the phone keeps its internet. The proxy is set again when the connection is back.

**Web.** Turn on Chrome, Edge or Brave to watch the window you already have open, with your logins and
extensions. This uses the system proxy and asks the Mac once to trust the certificate; other programs are
passed on without being shown. If the browser was open at that moment, Tapline offers to restart it with its
tabs. The dots beside it open a clean, separate window instead, which changes nothing on the Mac.

**iOS Simulator and Mac apps.** Turn on *System proxy* under *This Mac*. The simulator needs
Xcode installed.

**iPhones, and phones without Developer options.** In the same dialog, choose *iPhone, or Android without Developer
options*, turn on *Inspect the phone over Wi-Fi* and scan. The page has the certificate and the proxy to enter in the
Wi-Fi settings.

## Guide and languages

Press `F1`, or the `?` next to the name, for a guide with steps for every feature. Its buttons open
the feature they describe. *Settings > Language* switches between English and Vietnamese at once.

## What it can do

**Look**
- HTTP/1.1, HTTP/2; gzip, brotli, deflate and zstd
- Server-sent events and WebSocket messages as they arrive, one line each, in their own tab. Search them, open one as JSON,
  or follow the newest. The newest 5,000 of each connection are kept
- JSON as an object tree, a table, formatted text or raw; images, forms, multipart and hex
- Filters: `status:4xx method:post host:api type:json body:token larger:100k slower:500ms -images`
- A tab for each device and browser as soon as there are two, with its own open request (`Cmd+1` to `Cmd+9`).
  *Clear* in a device tab removes only that device's requests
- Inspect only some apps of a phone: tick them under the device; the list then
  shows which app sent what, and `app:name` filters by it. Other apps are passed on untouched, still encrypted,
  and never shown. Needs no root and installs nothing; a small helper (`relay/relay.c`) runs over adb while Tapline is open
- A switch for every host in the sidebar. Off folds its requests away but keeps capturing them; the choice is remembered
- *Activity* below the list: totals, and every request as a dash stacked by the moment it was sent, with quiet
  periods folded. Click to open, drag to pick a period, scroll to go back
- Turning a device or browser off closes its tab; click its name to look at its requests again
- Right-click a request to compare it with the same call from another device
- Compare a request with the previous call to the same endpoint, or with any other
- Dates next to timestamps, and what is inside a JWT
- *Find problems*: failing, slow, duplicated, once-per-item and uncompressed calls

**Change**
- Right-click a value in a response and choose *Change this value from now on*
- Rules: mock, change a JSON value, pause and edit, block, delay, redirect, set a header
- Send again, no caching, slow networks, *Unstable* (long waits, one request in five loses its connection) and *Offline*

**Test** (the *Test* menu)
- *Test session*: write down each step, mark it as passed or failed, and Tapline adds a picture of the screen, the requests
  and the crashes since the step before. Save it as one HTML page, copy it as Markdown for a ticket, or keep the requests (HAR)
- *Crashes*: crashes and freezes (ANR) of apps on Android devices that are on, with the stack trace and the requests before them
- *Test settings* of a phone: dark mode, text size, animations, visible touches, airplane mode; end the app in the background as
  Android does when memory runs low, clear its data, record the screen. Settings are put back when Tapline closes
- *Check every response*: for example `code` is `0`, or an answer within a second. What breaks a check counts as failed;
  `check:failed` finds it
- *Run the app without its server*: answers with the responses that were recorded, from this window or a HAR file
- *Compare with an earlier recording*: new and missing calls, fields that are gone or changed their type, more errors, slower answers

**API client** (its own tab, for calling an API yourself)
- Collections with folders, tabs, history; paste a cURL command into the address to fill in the whole request,
  or right-click captured traffic and choose *Open in API client*
- Parameters, headers, authorization (bearer, user and password, API key; set once on a folder), and bodies:
  JSON, form, form with files, GraphQL, text, XML, file
- Environments and variables: write `{{host}}` anywhere. Values can be hidden on screen
- After a response: save a value such as `data.token` as a variable, and check status, JSON, headers or time
- *From the app*: use the sign-in the app on your device has right now. It is kept in memory, never saved, and
  only sent to the server the app itself sent it to
- *From traffic*: turn captured calls into a collection, one request per endpoint, ids and server as variables,
  passwords and tokens left out
- *Send to the app*: let the app receive this response, empty lists, null values, very long text, an error,
  a sign-out or a slow answer. These tests end when Tapline closes
- *Response changed*: a saved request remembers what its response looks like and warns when a field is gone,
  changes its type or can suddenly be null
- Compare the same request on two environments
- Mark an environment as production: anything that can change data then asks first, also when a folder is run
- Run a whole folder in order and see what failed
- Import from Postman, Hoppscotch and OpenAPI (JSON); export for Postman
- Saved in `api.json` in the settings folder, readable by your user only. Tokens in it are not encrypted

**Share**
- Bug report as Markdown with tokens and passwords hidden
- cURL, OkHttp, Kotlin data classes, TypeScript; HAR import and export

**Android devices** (the dots next to a device)
- Copy a screenshot, restart the app on screen, open a deep link, inspect whenever connected

Everything is also in the command palette: Cmd+P.

| Shortcut | Action |
| --- | --- |
| Cmd+P | All commands |
| Cmd+F | Find in body, or filter |
| Cmd+Shift+F | Filter requests |
| Cmd+K | Clear |
| Cmd+E | Switch between Traffic and API client |
| Cmd+N | New API request |
| Cmd+Enter, Cmd+S, Cmd+W | Send, save, close (API client) |
| Cmd+R | Send again |
| Up / Down | Previous / next request |

### Which requests a rule matches

- `/v1/login` matches any URL that contains it.
- `https://api.example.com/v1/items` matches that address with any query, and nothing below it.
- `https://*.example.com/v1/*` must match the whole URL.

## Claude Code and other assistants (MCP)

Turn it on in *Settings > AI assistants*, choose *Copy command for Claude Code* and run it once in a
terminal. Then ask, for example, "why did the last login request fail?".

Tools: `list_requests`, `get_request`, `find_problems`, `list_crashes`, `list_rules`, `list_api_requests`, and, if you allow
changes, `send_again`, `add_rule`, `remove_rule`, `save_api_request`, `run_api_requests` and `remove_api_request`.
Assistants cannot send requests that change data to an environment marked as production, and saved requests only go to
servers that are in your environments or in captured traffic. The server listens on 127.0.0.1 only and needs a token. Header, JSON and form fields that
look like credentials are hidden by default; other personal data in bodies is not, and what the
assistant reads is sent to its provider.

## Limits

- Apps that pin certificates, and clients that ignore the system proxy (Flutter's default client,
  `Proxy.NO_PROXY`), cannot be read without changing the app.
- HTTP/3 is not intercepted; clients fall back to HTTP/2 through the proxy.
- Protobuf and gRPC bodies are shown as hex.

## Safety

- The certificate authority is generated on this computer and its key is readable only by you.
  Remove the certificate from devices when you stop debugging.
- The proxy listens on 127.0.0.1 unless you allow network devices. The QR page has its own port that
  serves only the public certificate, and only while the dialog is open.
- Proxy settings on devices and on the Mac are restored on exit. If the app is killed, they are
  restored the next time it starts and sees the device.

Settings, certificate and browser profiles live in
`~/Library/Application Support/dev.tapline.Tapline`.

## Code

| Path | Role |
| --- | --- |
| `src/proxy/` | Intercepting proxy, upstream connections, WebSocket reader |
| `src/sse.rs` | Reader for server-sent events |
| `src/ca.rs` | Local certificate authority |
| `src/sources/` | adb, browsers, macOS proxy and simulator, cleanup |
| `src/mcp.rs` | Server for AI assistants |
| `src/session.rs`, `src/crash.rs`, `src/watch.rs`, `src/playback.rs`, `src/captures.rs` | Test sessions and reports, crashes, checks, playback, comparing recordings |
| `src/insights.rs`, `src/report.rs`, `src/redact.rs` | Problem finder, bug reports, hiding credentials |
| `src/i18n.rs`, `src/i18n/vi.rs` | English and Vietnamese. New text goes through `tl("…")` or `tr!("… {}", x)`; a test lists what has no translation yet |
| `src/ui/guide/*.md`, `src/ui/help.rs` | The user guide. A test keeps both languages and the names of buttons in line |
| `src/store.rs`, `src/filter.rs` | Captured traffic with memory limits; filter language |
| `src/ui/` | Interface (egui) |
| `tests/` | End-to-end proxy tests over real sockets; device workflow against a fake adb |
| `src/update.rs`, `src/net.rs`, `src/logs.rs`, `src/uninstall.rs` | Updates, downloads, the log, removing everything |
| `src/share.rs` | Rules and checks as a file |

Licenses of everything inside: [THIRD-PARTY.txt](THIRD-PARTY.txt). Fonts: IBM Plex Sans and JetBrains Mono, both under the SIL Open Font License (`assets/fonts`).

## The helper on the phone

`assets/relay/` holds `relay/relay.c` compiled for each Android processor, statically linked with musl (MIT license).
It names the app behind each connection. After changing it, run `scripts/build-relay.sh` (needs Zig: `pip install ziglang`).

## Debug apps without a certificate

`assets/agent/` holds `agent/trust.c` compiled for each Android processor. Android loads it into a debuggable app with
`am attach-agent`, the way Android Studio's inspectors work, and refuses to do so for any other app. It adds Tapline's
certificate to the list in the app's network security configuration, in memory only: it is gone when the app is closed.
Clients with their own `TrustManager` or an OkHttp `CertificatePinner` do not use that list. The first requests an app
sends within a moment of starting may come too early. Rebuild it with `scripts/build-agent.sh` (needs Zig), or turn the
feature off in *Settings*.

On phones rooted with `su` (Magisk, KernelSU), *Install HTTPS certificate* adds the certificate to the system store until
the next restart. Allow **Shell** when the phone asks.
