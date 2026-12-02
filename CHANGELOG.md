# Changelog

All notable changes to glint. Versions follow [Semantic Versioning](https://semver.org/).

## 0.6.0 - 2026-12-02

### Added
- **Rust** as a runtime: any channel (stable, beta, nightly) or release
  installs as a toolchain through a rustup kept inside glint's data folder,
  and the active version is `rustup default`. Shims for `cargo`, `rustc`,
  `rustup`, `rustfmt` and clippy. Your own `~/.rustup` and `~/.cargo` are
  never touched. Doctor shows which `cargo` wins on PATH and checks the
  MSVC linker on Windows; the GNU toolchain needs no Visual Studio.
- **Xdebug** per PHP version: one switch on the PHP detail page downloads
  the matching DLL (checksum verified), enables debug mode with trigger on
  port 9003 and restarts running pools. Includes a VS Code `launch.json`
  snippet and a PhpStorm hint.
- **New project** on the Sites page: Laravel, CodeIgniter 4, WordPress,
  Vite (npm or Bun), empty PHP or a git clone, created with glint's tools
  and registered as `<name>.test`. Laravel can get a MySQL database and
  its `.env` `DB_*` values in the same step.
- **Mail per site**: point a Laravel or CI4 site's `.env` at Mailpit (only
  the mail keys change, with a `.env.glint-bak` backup), or copy the
  values for other frameworks. Opens the Mailpit inbox.
- **Share a site** through a cloudflared quick tunnel, with a warning when
  `APP_DEBUG` is on, the public URL to copy, and Stop.
- **Resources** card on the Dashboard: CPU and RAM per running service,
  counted over its whole process tree.

### Fixed
- "Use in php.ini" (Mailpit) no longer doubles carriage returns in a
  Windows `php.ini`.

### Not yet verified
- No public tunnel was opened during testing; the URL parsing was tested
  with sample output.
- Xdebug is not available for the static PHP builds on Linux and macOS.
- New project: CodeIgniter 4, WordPress, Vite with Bun, git clone and the
  MySQL database step were unit-tested only.
- Mailpit and cloudflared have Windows sources only.
- Linux and macOS: compile-checked only.

## 0.5.0 - 2026-12-02

### Added
- **FrankenPHP** as a third per-site web server (Apache | Nginx | FrankenPHP).
  One FrankenPHP process serves every FrankenPHP site from a generated
  Caddyfile (own HTTP/HTTPS ports, default 8090/8453, mkcert certificates,
  the same secret-file rules as Apache/Nginx, proxy sites with WebSockets,
  a `custom.caddy` and a per-site custom include). The PHP it embeds is
  shown in the version picker (Windows builds) and on the site form; its
  loaded extensions are listed on its detail page, and the form warns when
  composer.json requires an `ext-*` it lacks. The site's terminal and site
  processes run `php`/`composer` with that PHP; the `frankenphp-php` shim
  runs it anywhere. Worker mode for Laravel Octane when
  `public/frankenphp-worker.php` exists. The config is checked with
  `frankenphp validate` before every start.
- **Laravel Octane helper** on the site form of a Laravel folder: shows
  whether Octane is installed and for which server, installs it for
  FrankenPHP or RoadRunner with the output in a log panel, and turns a
  RoadRunner/Swoole app into a proxy site with an `octane:start` site process.
  Swoole is reported as unavailable on Windows.
- **RoadRunner** (`rr`) as an installable tool for Octane.

### Changed
- New PHP installs enable `pdo_sqlite` and `sqlite3` by default (a fresh
  Laravel app uses SQLite for sessions).

### Not yet verified
- FrankenPHP and RoadRunner on Linux and macOS: compile-checked only.
- Whether glint's static PHP builds for Linux/macOS include Swoole.
- The "Use octane:start" flow for RoadRunner/Swoole was not run end to end.
- Intel Macs get FrankenPHP 1.13.1, the last release with an Intel Mac build.

## 0.4.0 - 2026-12-02

### Added
- **Reverse-proxy sites**: a site can forward `name.test` to a dev server
  (Vite, Next, Nuxt, Astro, SvelteKit, Bun, Node, Flutter web) on Apache or
  Nginx, over HTTP and HTTPS, with WebSocket/HMR upgrades. The dev port and
  command are detected from the project, and the command can run as a site
  process. The Sites list shows the target and whether it is reachable.

### Changed
- MySQL and MariaDB are set up with `root` and no password by default, like
  Laragon (they listen on 127.0.0.1 only). "Set up with password" is still
  available. Database tools try the empty password first.

### Fixed
- Embedded DBX:
  - It is recovered after glint was killed.
  - Toasts and menus are no longer hidden behind it.
  - Ctrl+B and Ctrl+Q work while it has focus.
  - It no longer flashes as a separate window at launch.
  - A hung DBX is detached so glint stays responsive.
  - Its saved window position is no longer the embedded one.

### Not yet verified
- Real key presses into embedded DBX and dragging its title bar.
- Linux and macOS: compile-checked only.

## 0.3.0 - 2026-12-02

Windows x64 is the tested platform. Linux and macOS now build and have a
platform layer, but have not been run on a real machine yet.

### Added
- **Doctor** page: port conflicts with the owning process, Visual C++
  runtime, hosts block, PATH order, stale and orphan processes, disk space,
  Defender advice. A second glint window on the same data folder no longer
  adopts or stops the first window's services.
- **Database tools** for MySQL and MariaDB: create a database and user,
  drop, import `.sql`/`.sql.gz`/`.zip`, export, named snapshots and restore.
- **Site processes**: queue workers, schedulers and dev servers that start
  and stop with the stack and restart after a crash.
- **Logs** page: Laravel and CodeIgniter logs parsed into entries, with
  level filter, search, folded stack traces and live tail.
- **Framework detection** picks the document root (Laravel, CodeIgniter 3
  and 4, WordPress).
- **DBX inside glint**: the Database page shows DBX in place on Windows and
  Linux X11, with Detach/Reattach. macOS and Wayland open it in its own
  window.
- **Collapsible sidebar** with Ctrl+B (Cmd+B on macOS).
- **Linux and macOS platform layer**: process groups, PHP-FPM from
  static-php builds, system Apache with glint's config, MySQL sockets,
  hosts edits via pkexec/osascript, terminal with PATH, shims, extraction.
  See `docs/superpowers/specs/2026-12-02-linux-macos-test-guide.md`.

### Changed
- Importing databases from a data folder now copies it first; the source
  folder is never modified.
- Apache and Nginx vhosts (HTTP and HTTPS) deny `.env`, `.git`, Composer
  files and private framework folders.

### Not yet verified
- Linux and macOS: compile-checked only.
- DBX embedding on Linux X11: compile-checked only.
- Doctor's hosts and PATH fix buttons were not clicked during testing.
- PostgreSQL has no database tools yet.

## 0.2.0 - 2026-12-01

First release of the local dev stack manager. Windows x64 is the tested platform.

### Added
- **Environment**: engine catalogue where nothing is preinstalled. Pick an engine and any
  version it offers, or install from a local archive (drag and drop or file dialog).
  Version lists are fetched on demand and cached for 24 hours.
- **Engines run as services**: Apache, Nginx, PHP (FastCGI pool per version), MySQL,
  MariaDB, PostgreSQL, Redis, Memcached, Mailpit.
- **Engines installed as tools**: Composer, mkcert, Node.js, Bun, Deno, Go, Python, DBX,
  Hurl, cloudflared, Caddy, Adminer, MongoDB. Catalogue entries for Dart, Flutter, Java JDK
  and Android tools.
- **Sites**: `*.test` hosts with a PHP version and web server (Apache or Nginx) per site,
  HTTPS certificates from mkcert, and a managed block in the hosts file.
- **Per engine**: active version, editable ports, start with the stack, config editor with
  backup and validation, log tail.
- **Command line**: shims for the active versions in one folder, with an opt-in button to
  add it to the user PATH.
- **Import** wizard for Laragon and FlyEnv: sites, php.ini settings and databases.
- **Database** page launches the bundled DBX. **API Client** page runs `.hurl` files.
- **Updates**: manual or automatic check against GitHub releases, verified by SHA256.
- **Look**: cartoon theme, crab logo, translucent panels over a background image that can
  be changed in Settings.

### Changed
- MySQL default port is 3306.
- Dashboard shows the stack instead of a file browser.

### Removed
- Files page and the curl-based API client.

### Fixed
- Windows: stopping a service now stops its whole process tree.
- Windows: `ls -l` shows correct permission columns and a non-zero total.

### Not yet verified
- Linux and macOS: sources are listed for some engines, but nothing was run there.
- Flutter, Java JDK, Dart and Android tools were not installed during testing.
- The update flow was tested against a local fake release, not GitHub.
