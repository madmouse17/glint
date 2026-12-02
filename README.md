# glint

glint is a local development stack manager in the spirit of Laragon and FlyEnv: one native
window (Rust, egui) that downloads web servers, PHP, databases and runtimes into its own
folder, runs them as services, and serves your projects as `*.test` sites. The same binary
also works as a small `ls` and as a command line (`glint env`) for the stack.

Windows x64 is the tested platform. Linux and macOS builds exist and have a platform layer,
but have had far less testing; expect rough edges there.

## Install

1. Download the zip for your system from
   [Releases](https://github.com/madmouse17/glint/releases):
   `glint-<version>-windows-x64.zip`, `linux-x64`, `linux-arm64`, `macos-arm64` or
   `macos-x64`. Each zip has a `.sha256` next to it.
2. Unzip it anywhere you can write to (glint updates itself in place). The zip holds
   `glint` (`glint.exe`), `CHANGELOG.md` and `OFL-Nunito.txt`.

- **Windows**: the binary is not code-signed, so SmartScreen may warn on first start
  ("More info", then "Run anyway").
- **Linux**: `chmod +x glint` if the executable bit was lost while unzipping.
- **macOS**: the binary is not signed or notarized. Remove the quarantine flag before the
  first start: `xattr -d com.apple.quarantine ./glint`.

## First run

```sh
glint --ui
```

Without `--ui` glint behaves like `ls` (see below), so a shortcut or desktop entry should
pass `--ui`. Nothing is preinstalled: open **Environment**, pick an engine and a version,
and glint downloads it. Version lists are read from each project's own index when a
version picker opens, and cached; an engine can also be installed from a local archive
(drag and drop or file dialog).

glint can check GitHub Releases for a newer version (Settings), verify the download's
SHA256 and replace its own binary.

## Engines

Services: Apache, Nginx, FrankenPHP, PHP (a FastCGI pool per version), MySQL, MariaDB,
PostgreSQL, Redis, Memcached, Mailpit.

Tools and runtimes: Composer, mkcert, Node.js, Bun, Deno, Go, Python, Rust (through a rustup
kept inside glint's folder), Zig, uv, pnpm, Caddy, cloudflared, Adminer, MongoDB,
RoadRunner, Hurl, DBX, Dart, Flutter, Java JDK (Temurin), Android command-line tools and
platform-tools.

Per engine: active and default version, editable ports, whether it starts with the stack, a
config editor with backup and validation, and a log tail. Shims for the active versions live
in one `bin` folder, which a button can add to your user PATH. Not every engine has a build
for every OS; the Environment page says so.

Xdebug can be switched on per PHP version (Windows PHP builds).

## Sites

Each site is a folder served as `<name>.test`, with its own PHP version and web server
(Apache, Nginx or FrankenPHP), optional HTTPS with a mkcert certificate, and an entry in a
managed block of the hosts file (changing it asks for admin rights). glint detects Laravel,
CodeIgniter 3/4 and WordPress to pick the document root.

Also on the Sites page:

- Reverse-proxy sites that forward `name.test` to a dev server (Vite, Next, Nuxt, Astro,
  SvelteKit, Bun, Node, Flutter web), including WebSockets/HMR.
- New project: Laravel, CodeIgniter 4, WordPress, Vite, empty PHP or a git clone.
- Site processes (queue workers, schedulers, dev servers) that start and stop with the stack.
- Mail per site through Mailpit, Laravel Octane helper, and sharing a site through a
  cloudflared quick tunnel.

The **Logs** page reads Laravel and CodeIgniter logs of every site plus glint's own.

## Databases

MySQL and MariaDB are set up with `root` and no password by default, listening on
127.0.0.1 only. For MySQL, MariaDB and PostgreSQL glint can create and drop databases (with
a user or login role), import `.sql`, `.sql.gz` and `.zip` dumps, export, and take and
restore named snapshots. The **Database** page shows the DBX desktop client, embedded in the
window on Windows and Linux X11, in its own window elsewhere.

## Import from Laragon, FlyEnv or Herd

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
glint env --help
```

`<engine>` is a slug such as `php`, `mysql`, `redis` or `mailpit`. Services started from
the command line keep running after it exits, and an open glint window picks up the
change. Exit codes: 0 ok, 1 error, 2 usage.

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
(also "Export glint.json" on the Sites page).

### MCP server

`glint env mcp` is a Model Context Protocol server on stdin/stdout for AI agents such as
Claude Code, Claude Desktop or Cursor. Its tools cover status, engines, sites, Doctor,
start/stop/restart, switching and installing versions, adding and removing sites, reading
logs and creating databases. To register it with Claude Code:

```sh
claude mcp add --scope user glint -- /path/to/glint env mcp
```

The **AI & MCP** page shows the exact command for your install and can add glint to Claude
Desktop's config.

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
`downloads` and `cache` (version lists). If glint panics, the details are appended to `logs/crash.log` there, and
the next launch shows where to find them.

## Building from source

Rust stable:

```sh
cargo build --release          # target/release/glint
cargo test
cargo build --no-default-features   # the ls part only, no dependencies
```

On Linux the GUI's libraries are loaded at run time, so no `-dev` packages should be needed
to build; the CI installs the usual X11/Wayland/GL ones anyway (see
`.github/workflows/ci.yml`). The GUI uses X11 (it also runs under XWayland).

## License

glint is free software under the GNU General Public License, version 3 or any later
version (`GPL-3.0-or-later`, see `LICENSE`). The bundled Nunito font is under the SIL Open Font License
(`assets/fonts/OFL.txt`, shipped as `OFL-Nunito.txt`).
