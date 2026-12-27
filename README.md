<p align="center">
  <img src="assets/logo-256.png" alt="glint" width="140">
</p>

<h1 align="center">glint</h1>

<p align="center">
  <strong>A fast, native local development stack for PHP, JavaScript and more.</strong><br>
  Web servers, PHP, databases and runtimes in one small window, with <code>*.test</code> sites,<br>
  per-project versions, a command line and an MCP server for AI agents.
</p>

<p align="center">
  <a href="https://github.com/madmouse17/glint/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/madmouse17/glint?style=flat-square&color=f25c3b&label=release"></a>
  <a href="https://github.com/madmouse17/glint/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/madmouse17/glint/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <a href="https://github.com/madmouse17/glint/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/madmouse17/glint/total?style=flat-square&color=2ea44f"></a>
  <a href="LICENSE"><img alt="License: GPL-3.0-or-later" src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue?style=flat-square"></a>
</p>

<p align="center">
  <img alt="Windows" src="https://img.shields.io/badge/Windows-x64-0078D6?style=flat-square&logo=windows&logoColor=white">
  <img alt="Linux" src="https://img.shields.io/badge/Linux-x64%20%7C%20arm64-FCC624?style=flat-square&logo=linux&logoColor=black">
  <img alt="macOS" src="https://img.shields.io/badge/macOS-Apple%20Silicon%20%7C%20Intel-000000?style=flat-square&logo=apple&logoColor=white">
  <img alt="Rust" src="https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square&logo=rust&logoColor=black">
  <img alt="MCP" src="https://img.shields.io/badge/MCP-server-6f42c1?style=flat-square">
  <a href="https://github.com/madmouse17/glint/commits/main"><img alt="Last commit" src="https://img.shields.io/github/last-commit/madmouse17/glint?style=flat-square"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#features">Features</a> ·
  <a href="#command-line">Command line</a> ·
  <a href="#mcp-server">MCP server</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <img src="docs/screenshots/glint.png" alt="glint window: sidebar with Dashboard, Database, Services, Environment, Sites and more" width="900">
</p>

---

glint is a local development stack manager in the spirit of Laragon and FlyEnv. It is a
single native binary (Rust and egui, no Electron, no background installer) that downloads
web servers, PHP, databases and runtimes into its own folder, runs them as supervised
services, and serves your projects as `*.test` sites. The same binary is also a command
line for the stack (`glint env`), an MCP server for AI agents, and a small `ls`.

## Highlights

| | |
|---|---|
| **Everything in one window** | Apache, Nginx, FrankenPHP, PHP FastCGI pools, MySQL, MariaDB, PostgreSQL, Redis, Memcached, Mailpit and 20+ tools and runtimes, installed on demand. |
| **Sites that just work** | `name.test` per folder, its own PHP version and web server, HTTPS through mkcert, framework detection for Laravel, CodeIgniter and WordPress. |
| **Per-project versions** | `php`, `node`, `python` and friends follow `.php-version`, `.nvmrc`, `.tool-versions` or `glint.json` in the folder you are in. |
| **One command per project** | `glint env up` sets up the site, services, database and workers that `glint.json` describes. |
| **Built for AI agents** | `glint env mcp` lets Claude Code, Claude Desktop, Cursor or Oh My Pi check status, start services, read logs and create databases. |
| **Lives in the tray** | Closing the window keeps the stack supervised from the tray; optionally starts when you log in. Both can be turned off. |
| **Easy to move in** | Imports sites, PHP settings and databases from Laragon, FlyEnv and Laravel Herd without touching their folders. |
| **Stays out of the way** | Nothing preinstalled; engines, data and logs live in glint's own folder. System changes (hosts file, PATH, certificate trust) happen only when you approve them. Self-updates with SHA256 verification. |

## Install

Download the zip for your system from the
[latest release](https://github.com/madmouse17/glint/releases/latest) and unzip it anywhere
you can write to (glint updates itself in place).

| System | Asset |
|---|---|
| Windows x64 | `glint-<version>-windows-x64.zip` |
| Linux x64 / arm64 | `glint-<version>-linux-x64.zip` / `glint-<version>-linux-arm64.zip` |
| macOS Apple Silicon / Intel | `glint-<version>-macos-arm64.zip` / `glint-<version>-macos-x64.zip` |

Each zip has a `.sha256` next to it and holds `glint` (`glint.exe`), `CHANGELOG.md`,
`LICENSE.txt` and `OFL-Nunito.txt`.

Then start it: double-click `glint.exe` on Windows, or run `./glint --ui` on Linux and macOS.
Started from the unzipped folder, glint opens a small setup window first. **Install** copies
it for your user only, no administrator rights needed, and starts the installed copy:

| System | Installed to | Entry |
|---|---|---|
| Windows | `%LOCALAPPDATA%\Programs\glint\glint.exe` | Start menu, optional Desktop shortcut |
| Linux | `~/.local/bin/glint` | App menu (`~/.local/share/applications/glint.desktop`) |
| macOS | `~/Applications/glint.app` | Applications in your home folder, Spotlight |

When glint is already installed, the same window offers **Update** instead (quit the running
glint first: tray icon > Quit). **Run without installing** opens glint from where it is.
**Settings > Tray and login > Uninstall** removes the installed copy, its shortcuts and its
login entry; sites, engines, databases and settings stay.

> [!NOTE]
> The binaries are not code-signed yet.
> - **Windows:** SmartScreen may warn on first start; choose *More info*, then *Run anyway*.
> - **macOS:** remove the quarantine flag first: `xattr -d com.apple.quarantine ./glint`.
> - **Linux:** `chmod +x glint` if the executable bit was lost while unzipping.

### Platform status

| Platform | Status |
|---|---|
| Windows x64 | Primary platform, tested end to end. |
| Linux x64 / arm64 | Built and unit-tested in CI; less real-world testing. The GUI uses X11 (also under XWayland), and Wayland when there is no X display. |
| macOS Apple Silicon / Intel | Built and unit-tested in CI; less real-world testing. |

## Quick start

```sh
glint --ui
```

1. Open **Environment**, pick an engine and a version: glint downloads and verifies it.
   Version lists come from each project's own index; an engine can also be installed from
   a local archive.
2. Open **Sites**, add a folder (or create a new Laravel, CodeIgniter, WordPress or Vite
   project) and press **Start**.
3. Visit `http://<folder>.test`.

On Windows, double-clicking `glint.exe` opens the window. Run from a terminal without `--ui`, glint behaves like `ls`, so a shortcut or desktop entry on Linux and macOS should pass `--ui`.

## Features

### Engines

| Kind | Engines |
|---|---|
| Web servers | Apache, Nginx, FrankenPHP, Caddy |
| PHP | A FastCGI pool per version, Composer, Xdebug toggle (Windows builds), RoadRunner |
| Databases | MySQL, MariaDB, PostgreSQL, MongoDB, Redis, Memcached |
| JavaScript | Node.js, Bun, Deno, pnpm |
| Other runtimes | Python, uv, Go, Rust (rustup kept inside glint's folder), Zig, Java JDK (Temurin), Dart, Flutter, Android command-line tools and platform-tools |
| Tools | mkcert, Mailpit, cloudflared, Adminer, Hurl, DBX |

Per engine: active and default version, editable ports, start with the stack, a config
editor with backup and validation, and a log tail. Shims for the active versions live in one
`bin` folder, which a button can add to your user PATH. Not every engine has a build for
every OS; the Environment page says so. Windows has them all. On Linux and macOS, Apache,
Nginx, Redis and Memcached have no portable build: glint uses the one your package manager
installed (apt, dnf, pacman, zypper or Homebrew; **Install** shows the command when it is
missing) and runs it with its own config and ports, never the system service. PostgreSQL
there is a community build, marked as such in the list. MariaDB is Windows-only for now,
Flutter has no Linux arm64 archive, and Android platform-tools on Linux is x64 only.

### Sites

Each site is a folder served as `<name>.test`, with its own PHP version and web server
(Apache, Nginx or FrankenPHP), optional HTTPS with a mkcert certificate, and an entry in a
managed block of the hosts file (changing it asks for admin rights).

- Reverse-proxy sites that forward `name.test` to a dev server (Vite, Next, Nuxt, Astro,
  SvelteKit, Bun, Node, Flutter web), including WebSockets and HMR.
- New project: Laravel, CodeIgniter 4, WordPress, Vite, empty PHP or a git clone.
- Site processes (queue workers, schedulers, dev servers) that start and stop with the stack.
- Mail per site through Mailpit, a Laravel Octane helper, and sharing a site through a
  cloudflared quick tunnel.
- The **Logs** page reads the Laravel and CodeIgniter logs of every site plus glint's own.
- The **Mail** page shows the Mailpit inbox: search, read (text, HTML source, headers, raw),
  save attachments, mark read and delete. HTML mail opens rendered in Mailpit's web UI.

### Databases

MySQL and MariaDB start with `root` and no password, listening on 127.0.0.1 only. For MySQL,
MariaDB and PostgreSQL glint creates and drops databases (with a user or login role),
imports `.sql`, `.sql.gz` and `.zip` dumps, exports, and takes and restores named
snapshots. The **Database** page shows the DBX desktop client, embedded in the window on
Windows and Linux X11 and in its own window elsewhere.

### Tray and start at login

glint keeps running in the tray when its window is closed, with Open, Start all, Stop all,
the number of running services and Quit in the tray menu. **Start glint when I log in**
(off by default) starts it hidden in the tray. Both are in Settings. On Linux the tray icon
uses StatusNotifierItem (KDE, XFCE and most desktops; GNOME needs the AppIndicator
extension); without a tray host, closing the window quits as before. A Wayland window cannot
be hidden, so there it is minimized instead.

### Import from Laragon, FlyEnv or Herd

The import wizard reads sites, per-site PHP versions, php.ini settings and databases from
Laragon, FlyEnv and Laravel Herd (Herd on Windows and macOS), or databases from any running
MySQL server. Source folders are only read; data folders are copied before use.

## Command line

```sh
glint env status [--json]
glint env start|stop|restart [<engine>]
glint env use <engine> <version>
glint env list [<engine>] [--available] [--json]
glint env install <engine> <version|latest>
glint env sites [--json]
glint env site add <folder> [--host h] [--php v] [--web apache|nginx|frankenphp] [--ssl]
glint env site rm <host>
glint env doctor [--json]
glint env up|down|init [<folder>]
glint env mcp
glint env --help
```

`<engine>` is a slug such as `php`, `mysql`, `redis` or `mailpit`. Services started from
the command line keep running after it exits, and an open glint window picks up the
change. Exit codes: `0` ok, `1` error, `2` usage.

### Per-project versions and `glint.json`

The `php`, `composer`, `node`, `npm`, `npx`, `python`, `go`, `bun`, `deno`, `zig` and
`pnpm` commands in glint's `bin` folder use the version the project asks for, looking from
the current folder upwards in `glint.json`, `.php-version`, `.node-version`, `.nvmrc`,
`.python-version`, `.tool-versions` or Herd's `herd.yml`. `8.3` means the newest installed
8.3.x. A version that is not installed falls back to the default, with one line on stderr
naming the `glint env install` command.

`glint.json` in a project's root describes the project:

```json
{
  "php": "8.4",
  "node": "22",
  "web": "apache",
  "host": "blog.test",
  "ssl": false,
  "db": { "engine": "mysql", "name": "blog" },
  "processes": ["php artisan queue:work"]
}
```

`glint env up` creates or updates the site, starts what it needs, creates the database and
starts the site processes; running it again changes nothing. It never downloads by itself:
missing versions are listed with their install commands. `glint env down` stops the
project's site processes, and `glint env init` writes `glint.json` for an existing site
(also *More > Export glint.json* on a site's row).

## MCP server

`glint env mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server on
stdin/stdout for AI agents such as Claude Code, Claude Desktop, Cursor, Codex or Oh My Pi.

| Tools | |
|---|---|
| Read-only | `status`, `list_engines`, `list_sites`, `doctor`, `tail_log` (secrets redacted) |
| Changes | `start`, `stop`, `restart`, `use_version`, `install`, `add_site`, `remove_site`, `create_database` |

Register it with Claude Code:

```sh
claude mcp add --scope user glint -- /path/to/glint env mcp
```

Or with Codex:

```sh
codex mcp add glint -- /path/to/glint env mcp
```

The **AI & MCP** page shows the exact commands for your install, and its **Add** button
writes glint into the config of Claude Desktop, Cursor or Oh My Pi (`~/.omp/agent/mcp.json`),
keeping the other servers and a
`.bak` of the file.

## `ls` mode

Any arguments other than `env` and `--ui` make glint a minimal `ls`:
`glint [-aAlhrtSRd1] [FILE]...`, plus `--help`. `glint ./env` lists a file named `env`.

## Where glint keeps its files

| | Windows | macOS | Linux |
|---|---|---|---|
| Settings (`config.conf`) | `%APPDATA%\glint` | `~/Library/Application Support/glint` | `$XDG_CONFIG_HOME/glint` or `~/.config/glint` |
| Data (engines, sites, certificates, logs) | `%LOCALAPPDATA%\glint` | `~/Library/Application Support/glint` | `$XDG_DATA_HOME/glint` or `~/.local/share/glint` |

The data folder can be moved with the `env_root` key in `config.conf`. Inside it: `apps`
(installed engines), `data` (database files), `conf`, `certs`, `bin` (shims), `logs`,
`downloads` and `cache` (version lists). If glint crashes, the details are appended to
`logs/crash.log` there, and the next launch shows where to find them.

## Building from source

Requires Rust stable.

```sh
cargo build --release               # target/release/glint
cargo test
cargo build --no-default-features   # the ls part only, no dependencies
```

On Linux the GUI's libraries are loaded at run time, so no `-dev` packages should be needed
to build; the CI installs the usual X11, Wayland and GL ones anyway (see
[`ci.yml`](.github/workflows/ci.yml)). Every push is built and tested on Windows, Linux x64
and arm64, and macOS Apple Silicon and Intel, and the built glint is then run there: the
`ls` mode, the stack CLI, a real service (Mailpit installed, started, switched and stopped)
and the window. Every engine download link is checked weekly by
[`links.yml`](.github/workflows/links.yml).

### Releasing

The version in `Cargo.toml` is the one source. To release:

```sh
python scripts/bump.py 0.13.0   # Cargo.toml, Cargo.lock, and "## Unreleased" becomes "## 0.13.0 - <today>"
git commit -am "release: glint 0.13.0"
```

Merge that to `main`. When CI is green there and the version has no tag yet, CI creates the
tag `v0.13.0` and [`release.yml`](.github/workflows/release.yml) builds the five zips with
their `.sha256` files and publishes the GitHub release, with that CHANGELOG.md section as
its notes. A push that does not change the version releases nothing. CI fails on a pull
request whose version has no CHANGELOG.md section, so a release cannot lack notes.

`gh workflow run release.yml --ref <branch>` is a dry run: the same build and zips as
artifacts, nothing published. `gh workflow run release.yml -f tag=v0.13.0` builds again a
release that failed half way.

## Acknowledgements

glint stands on the work of many projects. It is not affiliated with or endorsed by any of
them. Engines are **not bundled**: glint downloads them on request from the sources below,
and each stays under its own license.

### Built with

| Project | By | Used for |
|---|---|---|
| [egui / eframe](https://github.com/emilk/egui) | Emil Ernerfeldt and contributors | The whole user interface |
| [tray-icon](https://github.com/tauri-apps/tray-icon) | The Tauri Programme | Tray icon (with [ksni](https://github.com/iovxw/ksni) on Linux) |
| [serde_json](https://github.com/serde-rs/json) | David Tolnay and contributors | JSON (CLI, MCP, version indexes) |
| [image](https://github.com/image-rs/image) | The image-rs developers | Logo and background images |
| [zbus](https://github.com/dbus2/zbus) | The zbus developers | Finding a tray host on Linux |
| [Nunito](https://github.com/googlefonts/nunito) | Vernon Adams, Cyreal and Jacques Le Bailly | Interface font (SIL OFL) |

### Engines and tools glint can install

| Project | By | Downloaded from |
|---|---|---|
| [Apache HTTP Server](https://httpd.apache.org) | The Apache Software Foundation | Windows builds by [Apache Lounge](https://www.apachelounge.com) |
| [Nginx](https://nginx.org) | F5 / NGINX | nginx.org |
| [FrankenPHP](https://frankenphp.dev) | Kévin Dunglas and The PHP Foundation | GitHub releases |
| [Caddy](https://caddyserver.com) | Matt Holt and the Caddy team | GitHub releases |
| [PHP](https://www.php.net) | The PHP Group | [windows.php.net](https://windows.php.net); Linux and macOS builds by [static-php-cli](https://github.com/crazywhalecc/static-php-cli) |
| [Composer](https://getcomposer.org) | Nils Adermann, Jordi Boggiano and contributors | getcomposer.org |
| [Xdebug](https://xdebug.org) | Derick Rethans | xdebug.org |
| [RoadRunner](https://roadrunner.dev) | Spiral Scout | GitHub releases |
| [MySQL](https://www.mysql.com) | Oracle | cdn.mysql.com |
| [MariaDB](https://mariadb.org) | MariaDB Foundation | archive.mariadb.org |
| [PostgreSQL](https://www.postgresql.org) | The PostgreSQL Global Development Group | Windows binaries by [EDB](https://www.enterprisedb.com); Linux and macOS builds by [postgresql-binaries](https://github.com/theseus-rs/postgresql-binaries) |
| [MongoDB](https://www.mongodb.com) | MongoDB, Inc. | fastdl.mongodb.org |
| [Redis](https://redis.io) | Redis Ltd. | Windows builds by [redis-windows](https://github.com/redis-windows/redis-windows) |
| [Memcached](https://memcached.org) | The Memcached developers | Windows builds by [memcached-windows](https://github.com/jefyt/memcached-windows) |
| [Mailpit](https://mailpit.axllent.org) | Ralph Slooten | GitHub releases |
| [mkcert](https://github.com/FiloSottile/mkcert) | Filippo Valsorda | GitHub releases |
| [cloudflared](https://github.com/cloudflare/cloudflared) | Cloudflare | GitHub releases |
| [Adminer](https://www.adminer.org) | Jakub Vrána | GitHub releases |
| [DBX](https://github.com/t8y2/dbx) | t8y2 and contributors | GitHub releases |
| [Hurl](https://hurl.dev) | Orange | GitHub releases |
| [Node.js](https://nodejs.org) | OpenJS Foundation | nodejs.org |
| [pnpm](https://pnpm.io) | Zoltan Kochan and contributors | GitHub releases |
| [Bun](https://bun.sh) | Oven | GitHub releases |
| [Deno](https://deno.com) | Deno Land | GitHub releases |
| [Python](https://www.python.org) | Python Software Foundation | The official NuGet packages; Linux and macOS builds by [python-build-standalone](https://github.com/astral-sh/python-build-standalone) |
| [uv](https://github.com/astral-sh/uv) | Astral | GitHub releases |
| [Go](https://go.dev) | Google and the Go authors | go.dev |
| [Rust / rustup](https://www.rust-lang.org) | The Rust Foundation and the Rust project | static.rust-lang.org |
| [Zig](https://ziglang.org) | Zig Software Foundation | ziglang.org |
| [Java (Eclipse Temurin)](https://adoptium.net) | Eclipse Adoptium | GitHub releases |
| [Dart](https://dart.dev) and [Flutter](https://flutter.dev) | Google and the Flutter and Dart authors | Google storage |
| [Android SDK tools](https://developer.android.com/tools) | Google | dl.google.com |

### Inspiration

glint's idea comes from [Laragon](https://laragon.org) (Leo Khoa), [FlyEnv](https://github.com/xpf0000/FlyEnv)
(xpf0000) and [Laravel Herd](https://herd.laravel.com) (Beyond Code), and it can import their
sites and databases.

## License

glint is free software under the GNU General Public License, version 3 or any later version
(`GPL-3.0-or-later`); see [`LICENSE`](LICENSE). The bundled Nunito font is under the SIL Open
Font License ([`assets/fonts/OFL.txt`](assets/fonts/OFL.txt), shipped as `OFL-Nunito.txt`).
