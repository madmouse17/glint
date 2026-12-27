# Changelog

All notable changes to glint. Versions follow [Semantic Versioning](https://semver.org/).

## Unreleased

### Added
- **More engines install on Linux and macOS:** PostgreSQL (a community
  portable build; start, stop and the database tools work as on
  Windows), MongoDB, Python (python-build-standalone, the builds uv
  installs), Flutter (not Linux arm64), the Android command-line tools,
  Node.js on Intel Macs and the Java JDK on macOS.
- **Nginx, Redis and Memcached on Linux and macOS** use the one your
  package manager installed, as Apache does: **Install** links it, or
  shows the one-time command (`sudo apt install ...`, `brew install ...`).
  glint runs its own instance with its own config and ports and leaves
  the system service alone.

### Fixed
- Version lists skip a pre-release named with a letter right after the
  version (`3.16.0a3`) instead of showing it as the final release.

## 0.13.0 - 2026-12-26

### Added
- **A button beside the logo checks for updates.** With a new version it
  turns into **Update** and opens Settings at the Updates card; the
  result of a check is always said in a toast.
- **AI & MCP: one click connects Cursor** as it does Claude Desktop, and
  Codex gets its `codex mcp add` command next to Claude Code's.
- **Settings: tabs that jump to each card**, and a bar with **Save
  changes** and **Discard changes** that stays in view while there are
  unsaved edits.

- **AI & MCP: one click connects Oh My Pi** (`~/.omp/agent/mcp.json`, or
  `$PI_CODING_AGENT_DIR/mcp.json`), and `omp` is in the list of coding
  clients.
- **Linux: the window opens on Wayland when there is no X display.** With
  an X display (also XWayland) it stays on X11, where the embedded DBX
  window and hiding to the tray work. A Wayland window cannot be hidden,
  so closing it to the tray minimizes it.
- **Linux and macOS: more of the catalogue installs.** Bun, Deno, Go,
  Caddy, cloudflared, Adminer, the Dart SDK and Android platform-tools
  (Linux: x64 only), and on Linux the Java JDK. They were Windows-only.

### Changed
- **Every page shows in the sidebar at the default window size.** The
  rows shrink before the menu has to scroll; Settings and Doctor used to
  sit below the fold. No two pages share an icon any more (Environment
  and API Client have their own), which the collapsed sidebar relies on.
- Sidebar entries have a name for screen readers and show keyboard focus.
- On a short window the sidebar's scroll handle shows without hovering, so
  the pages below the fold are not missed.
- The light/dark switch in the sidebar and the top bar is remembered.
- **Reset to defaults** in Settings resets only that page's settings. It
  used to also clear ports, active versions and the data folder once
  saved.
- Each page keeps its own scroll position.
- Services: one toolbar (Refresh, Open logs folder, Add service), and the
  real log folder is named on every OS.
- "Import from Laragon" on the Dashboard is **Import sites**: the import
  also reads FlyEnv and Herd.
- The settings file and its folder moved from the DBX card to Workspace.
- **Sites: each row is Open, Edit and More.** Terminal, mail settings,
  Share, Export glint.json and Delete are under **More**; with seven
  buttons a row the address was cut down to a few letters.
- **Doctor lists what needs a hand first**, then the passes. Advice in
  words is a line of text; only commands keep the copy field. The row
  about Windows-only checks is gone on Linux and macOS.
- **Catalogue: only engines this OS can install are rows.** The others
  are one line of names per group. **Install from file…** sits in the
  Catalogue header.
- Environment: the per-service ticks say what they do ("Start and Stop
  include:"), and Start stack is the accent button while nothing runs.
- Ports: a busy port of a service that is not installed is one quiet
  line, not a warning that points at a field that is not there.
- Logs opens on the first log; a site with one log file has no "all
  files" entry.
- **Sites: the badge on a row is that site's web server**: Running,
  Stopped, or "No Nginx" when it is not installed. It used to say
  "Running" for every site as soon as anything in the stack ran.
- Add site: a web server that is not installed, or that this OS cannot
  install yet, says so beside its name; the second kind cannot be picked.
- Dashboard: when a web server the sites use is not installed, the banner
  says so and its button opens Environment. It used to offer **Start**,
  which could not help.
- Add site on Linux and macOS: the example folder is a Unix path, not
  `D:/projects/app`.
- On a screen smaller than the default window (1366x768 laptops) the
  window opens maximized instead of hanging off the edge.

### Fixed
- Settings' **Revert** did nothing and its "Unsaved" badge never showed.
- On Windows, `glint --ui DIR` no longer shows and uses a `\\?\` path.
- **Linux: Install and Update no longer fail when `~/.local/bin/glint` is
  a link to a build that is gone** ("Could not copy glint … No such file
  or directory"). The link is replaced by the installed copy.
- `glint --ui DIR` uses `DIR` as the start directory; a path that is not
  a directory is reported instead of ignored.
- PHP 8.3.37 for Windows is fetched from the `archives/` folder it moved
  to, so its size is known before the download starts.
- Doctor's hosts button said "UAC" on Linux and macOS.
- A proxy site's detail line showed an empty box where an arrow was
  meant; it reads "proxy to :5173" now.
- The unit tests pass on Linux and macOS again (a Windows path was split
  with the host's separator), and the weekly link check follows the same
  fallback URLs as an install.

## 0.12.2 - 2026-12-07

### Added
- **glint installs itself**, per user and without administrator rights.
  Started from an unzipped download, it opens a setup window: **Install**
  (Windows: `%LOCALAPPDATA%\Programs\glint` with a Start menu entry and
  an optional Desktop shortcut; Linux: `~/.local/bin/glint` with an app
  menu entry; macOS: `~/Applications/glint.app`), or **Update** an
  installed copy, then the installed glint starts. A running glint must be
  quit first; a start-at-login entry moves to the installed copy. **Run
  without installing** still opens glint from where it is.
- **Uninstall** in Settings > Tray and login: removes the installed copy,
  its shortcuts and its login entry. Sites, engines, databases and
  settings stay.
- `glint --version`.

### Fixed
- A Start menu shortcut or the login entry no longer leaves an empty
  console window open beside glint on Windows.

## 0.12.1 - 2026-12-07

### Fixed
- **Double-clicking `glint.exe` on Windows opens the window.** It used to
  print an `ls` listing into a console that closed at once, so it only
  flashed. Run from a terminal, glint still behaves like `ls`.

## 0.12.0 - 2026-12-05

### Added
- **Port blockers, on every page**: when another program listens on a
  port a glint service needs, a banner names it ("Ports 80, 443 (Apache)
  and 3306 (MySQL) are held by Laragon (httpd.exe, mysqld.exe)") with
  Change ports and, for a known stack, **Stop Laragon**. Checked in the
  background at start, after Start, after saving ports and every 10 s
  while shown.
- **Stop a known stack** (Laragon, XAMPP, WampServer, FlyEnv, Laravel
  Herd, MAMP) in one click: its control panel first, then MySQL/MariaDB
  shut down cleanly with the stack's own `mysqladmin` (ended only if it
  is still up after 20 s), then its other servers. Its terminal, editor
  and HeidiSQL are left alone. Nothing is stopped without the click.
- **Dashboard says why sites can't be opened** ("Apache and PHP 8.3 are
  not running") with Start, or names the program holding their ports.
- After an https site is saved while glint's CA is not trusted, a note
  says browsers will warn until Install CA; the Install CA banner also
  shows on the Dashboard.

### Changed
- Errors also show as a notification, so one from the top of a long page
  is not missed; notifications wrap long text.
- Ports page: unsaved changes show at the top with Save ports and
  Revert, and the changed fields are marked.

### Fixed
- Mail: Delete of one message asks first.

## 0.11.0 - 2026-12-04

### Added
- **Ports page** in the sidebar (Stack): every installed service's ports,
  a one-click "Apache on 80 and 443", and an "In use" list of programs
  outside glint that hold one of those ports (from Doctor). The Ports card
  left the Environment page; a failed save shows its error in place.
- **Browse buttons** beside path fields: site document root, the Laragon
  folder in Import, Settings start directory and DBX executable, and a
  service's working directory. Dialogs open at the field's folder, run off
  the UI thread and leave the field alone when cancelled. Database import
  now picks a dump on Linux and macOS too.
- README: acknowledgements of the projects glint builds on and installs.

### Changed
- On Windows, new installs put Apache on ports 80 and 443, as Laragon
  does; elsewhere it stays on 8080 and 8443. Existing settings are kept.
- Site addresses leave out ports 80 and 443 (`http://site.test`), and
  Open uses https when the site has a certificate.
- The Database page is DBX alone: DBX fills the whole page, its state and
  buttons sit in glint's top bar, and on Windows DBX's own minimize,
  maximize and close are cut off.

### Fixed
- Deleting a site asks first ("Delete site" or "Cancel"). Before, it was
  removed at once and the Windows prompt for the hosts file that followed
  could not undo it.

## 0.10.0 - 2026-12-03

### Added
- **Mail page**: the Mailpit inbox inside glint. A list with sender,
  subject, snippet, time, unread and attachment markers, Mailpit search
  and load more; a message with its headers, text, HTML source, all
  headers and raw source, attachments to save, Open in Mailpit and Delete.
  Mark all read and Delete all in the toolbar. New mail shows up within a
  few seconds while the page is open. HTML mail is shown as source; Open
  in Mailpit shows it rendered.
- Mailpit installs on Linux (x64, arm64) and macOS (Apple Silicon, Intel).

### Changed
- Releases build both macOS zips on one runner, so a release waits for
  one macOS machine instead of two.

## 0.9.0 - 2026-12-02

### Added
- **Tray icon**: Open glint, Start all, Stop all, the number of running
  services and Quit. Closing the window keeps glint running in the tray;
  the first time, a message says how to turn that off. On Linux the icon
  uses StatusNotifierItem (KDE, XFCE and others; GNOME needs the
  AppIndicator extension) and needs no GTK.
- **Start glint when I log in** (Settings, off by default): glint starts
  hidden in the tray.
- Opening glint again brings the running window back instead of a second
  one.
- Logs page: the list of logs folds away behind an arrow, giving the
  entries the full width.

### Fixed
- Services and site processes were not restarted after a crash while the
  window was minimized; they now are, also while it is hidden in the tray.
- Logs page: on a narrow window the entries card ran past the right edge.

## 0.8.0 - 2026-12-02

### Added
- **MCP server**: `glint env mcp` lets AI agents (Claude Code, Claude
  Desktop, Cursor) check status, start and stop services, install engines,
  add and remove sites, read logs with secrets redacted and create
  databases. The AI & MCP page adds glint to Claude Desktop's config
  (other servers kept, `.bak` written) and shows the `claude mcp add` line.
- **Per-project versions**: `php`, `composer`, `node`, `npm`, `python`,
  `go`, `bun`, `deno`, `zig` and `pnpm` use the version a project asks for
  in `glint.json`, `.php-version`, `.node-version`, `.nvmrc`,
  `.python-version`, `.tool-versions` or `herd.yml`, from the current folder
  upwards. A missing version falls back to the default with one line naming
  the install command.
- **`glint.json` and `glint env up|down|init`**: describe a project's
  versions, web server, host, SSL, database and site processes; `up` sets
  it all up and can be run again safely, `down` stops the site processes,
  `init` and "Export glint.json" write the file.
- **Crash log**: a crash is written to `logs/crash.log`, and the next
  launch says where.
- **Builds for Linux (x64, arm64) and macOS (Apple Silicon, Intel)** are
  attached to each release from now on, and the in-app update finds them.
- README, and glint is now licensed under GPL-3.0-or-later (`LICENSE`).

### Fixed
- An open window no longer starts a second copy of a site process started
  by `glint env up`, and does not restart one `glint env down` stopped.
- In-app update on Linux: the zip is extracted with `unzip` when `tar`
  cannot read it.
- `glint env install` accepts a version prefix such as `8.3`.

## 0.7.0 - 2026-12-02

### Added
- **Command line**: `glint env status|start|stop|restart|use|list|install|
  sites|site add|site rm|doctor`, with `--json` for status, list, sites and
  doctor. Services started there keep running after the command exits, and
  an open glint window picks up the changes within 2 seconds. Any other
  arguments still work like `ls`; `glint ./env` lists a file named `env`.
- **Default version per engine**: a "Default" picker on each engine and a
  Defaults card at the top of the Environment page. It shows what a change
  affects and whether glint's shims are on PATH. New sites can default to
  Apache, Nginx or FrankenPHP, and new projects to MySQL, MariaDB or
  PostgreSQL.
- **PostgreSQL database tools**: create a database with an optional login
  role, drop, import `.sql`/`.sql.gz`/`.zip` and custom-format dumps,
  export, snapshots and restore. New project can set up a Laravel app on
  PostgreSQL.
- **Cancel** for running database imports, exports and snapshots.
- **Zig, uv and pnpm** in the catalog. Their caches, uv's Pythons and
  pnpm's store live in glint's data folder.
- **Import from Laravel Herd** (Windows and macOS): sites, per-site PHP,
  HTTPS, php.ini settings, and databases from a running server. Herd's files
  are only read.

### Fixed
- Installing MySQL failed: dev.mysql.com now refuses glint's downloads, so
  they come from cdn.mysql.com.
- Logs page:
  - The list of sites scrolls, and sites without logs fold into one line.
  - An opened stack trace stays open while Follow reloads.
  - The log view uses the window's height.

### Not yet verified
- Herd import was tested against a folder built from Herd's documentation,
  not a real Herd install.
- `glint env site add`/`site rm` with the real hosts file; the CLI and an
  open glint window together.
- Linux and macOS: compile-checked only.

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
