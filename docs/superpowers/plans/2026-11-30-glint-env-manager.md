# glint Environment Manager — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn glint into a FlyEnv-style manager on Windows. It downloads and runs Apache, PHP (multiple versions), MySQL, Composer and mkcert itself, manages `*.test` sites (each with its own PHP version), and imports sites, PHP extensions and databases from Laragon and FlyEnv.

**Architecture:** A new `src/ui/env/` module tree inside the existing eframe GUI (feature `gui`). Downloads and extraction shell out to the `curl.exe`/`tar.exe` that ship with Windows; long jobs run on threads and report over `mpsc` (the pattern in `src/ui/api.rs`). Processes are child processes supervised from `tick()` (the pattern in `src/ui/services.rs`). State is stored as TSV/`key\tvalue` files (the pattern in `services.tsv` and `config.conf`). Two new pages: **Environment** and **Sites**.

**Tech Stack:** Rust 2021, eframe 0.36.2, serde_json (already a `gui` dependency), and the Windows built-ins `curl.exe`, `tar.exe`, `certutil`, `powershell` (UAC only).

**Spec:** `docs/superpowers/specs/2026-11-30-glint-env-manager-design.md`

## Global Constraints

- No new crates. `cargo check --no-default-features` must still build with zero dependencies, and the `ls` CLI output must not change.
- Windows 10 1803+ x64 is the only tested target. All OS-specific commands and paths live in `src/ui/env/platform.rs`. Linux/macOS must still compile; there, functions in that file may return `Err("unsupported on this platform")`.
- Bind every service to `127.0.0.1` only.
- Default ports: Apache `8080`/`8443`, MySQL `3307`. The PHP FastCGI port is `php_port_base + (major*10+minor)*10 + i`, with `php_port_base = 9100` and pool index `i` in `0..4` (PHP 8.3 → 9930–9933, 7.4 → 9840–9843). All of these are editable in Settings.
- Data root defaults to `%LOCALAPPDATA%\glint` (layout in the spec, *Tata letak data*). Settings live in `%APPDATA%\glint` (existing `config_dir()`).
- Never store the MySQL root password or any source-system password. The only stored secret is the random `glint_shutdown` password in `%APPDATA%\glint\mysql-<ver>-shutdown.cnf`. Pass passwords to MySQL tools via `--defaults-extra-file`, never on the command line.
- Write paths into Apache config with forward slashes, quoted.
- Never modify files of the source system during import. The only exception is the temporary source `mysqld` (Task 13).
- **Do not commit.** The user's global rule: no `git commit`/`push` without an explicit request. Each task ends with "stop for review" instead of a commit.
- Run tests with `cargo test <module>::` per task. The orchestrator runs the full `cargo test`, `cargo check --no-default-features` and `cargo build --release` once per milestone.

## Review Focus

1. **Port already in use** (FlyEnv/Laragon/another app on 8080, 3307, or a FastCGI port): start fails with a message naming the port, and no partially started set of processes is left running. Test in Task 6.
2. **Paths with spaces or backslashes** (`C:\Program Files\...`, `D:\My Projects\x`): generated Apache config and commands quote them and use forward slashes. Tests in Tasks 7 and 8.
3. **Interrupted or corrupt download / SHA mismatch:** the version never shows as installed. Extract to `<dir>.partial`, then rename on success. Test in Task 3.
4. **glint closes, or crashed earlier, while MySQL runs:** closing glint shuts MySQL down gracefully. On the next start, a live PID from `logs\<svc>.pid` is detected and shown as running (adopted), so a second `mysqld` is not started. Test in Task 6.
5. **hosts file oddities** (CRLF, UTF-8 BOM, an existing glint block, foreign entries for the same host, read-only file): everything outside the block is kept byte-for-byte, a duplicate is reported, and failures return a readable error. Tests in Task 9.

---

## Milestone 1 — Downloads and PHP

### Task 1: Paths, platform layer, Page wiring

**Files:**
- Create: `src/ui/env/mod.rs`, `src/ui/env/paths.rs`, `src/ui/env/platform.rs`
- Modify: `src/ui.rs:28-97` (enum `Page`: add `Environment`, `Sites`; label "Environment"/"Sites"; subtitle "Download and run PHP, Apache and MySQL" / "Local *.test sites and their PHP versions"; icons `Icon::Server`/`Icon::Link`; group `"STACK"`), `src/ui.rs:100-113` (field `env: env::EnvState`), `src/ui.rs:396-405` (dispatch), and the `ui()` tick next to `self.services.tick`.
- Modify: `src/ui/config.rs` (`Settings`: add `env_root: String` (empty = default), `apache_http: u16`, `apache_https: u16`, `mysql_port: u16`, `php_port_base: u16`, persisted as `env_root`, `apache_http`, `apache_https`, `mysql_port`, `php_port_base`).

**Interfaces:**
- Produces: `pub struct EnvPaths { pub root: PathBuf }` with `fn new(configured: &str) -> Self`, `apps(&self, kind: Kind, ver: &str) -> PathBuf` (`apps\<kind>-<ver>`), `data_mysql(ver) -> PathBuf`, `conf_apache() -> PathBuf`, `vhosts() -> PathBuf`, `certs(host) -> PathBuf`, `logs() -> PathBuf`, `downloads() -> PathBuf`.
- Produces: `platform::default_data_root() -> PathBuf`, `platform::run_hidden(cmd: &mut Command) -> &mut Command` (sets `CREATE_NO_WINDOW` (0x08000000) via `std::os::windows::process::CommandExt` on Windows; no-op elsewhere).
- Produces: `pub struct EnvState` with `fn load(settings: &Settings) -> Self`, `fn tick(&mut self, ctx: &egui::Context)`, `fn show_environment(&mut self, ui: &mut Ui, p: &Palette)`, `fn show_sites(&mut self, ui: &mut Ui, p: &Palette)`. Empty pages are fine in this task.

- [ ] **Step 1: Write failing tests** `env::paths::tests::layout` (with `EnvPaths::new("D:\\g")`, `apps(Kind::Php,"8.3.32")` ends with `apps\php-8.3.32` and `data_mysql("8.4.3")` ends with `data\mysql-8.4.3`) and `config::tests::env_settings_roundtrip` (serialize → parse keeps `mysql_port = 3307`, `php_port_base = 9100`, `env_root = ""`).
- [ ] **Step 2:** `cargo test env::paths:: config::tests::env` → FAIL (missing items).
- [ ] **Step 3:** Implement. `Kind` lives in Task 2's `catalog.rs`; create it here as `pub enum Kind { Php, Apache, Mysql, Composer, Mkcert }` with `fn slug(self) -> &'static str` (`"php"`, `"apache"`, `"mysql"`, `"composer"`, `"mkcert"`).
- [ ] **Step 4:** `cargo test` → PASS. `cargo run -- --ui` shows a "STACK" group with two pages.
- [ ] **Step 5:** Stop for review (no commit).

### Task 2: Version catalog

**Files:** Create `src/ui/env/catalog.rs`

**Interfaces:**
- Produces: `pub struct Release { pub kind: Kind, pub version: String, pub url: String, pub sha256: Option<String>, pub file: String }`.
- Produces: `pub fn builtin() -> Vec<Release>`, a pinned list with at least PHP 7.4.33 (`https://windows.php.net/downloads/releases/archives/php-7.4.33-nts-Win32-vc15-x64.zip`), the latest Apache Lounge VS17/VS18 x64, MySQL 8.4 LTS ZIP (`https://dev.mysql.com/get/Downloads/MySQL-8.4/mysql-8.4.<n>-winx64.zip`), Composer `https://getcomposer.org/download/latest-stable/composer.phar`, and mkcert `v1.4.4` `mkcert-v1.4.4-windows-amd64.exe`.
- Produces: `pub fn php_from_releases_json(text: &str) -> Vec<Release>`, which parses `https://windows.php.net/downloads/releases/releases.json` and keeps only the `nts-vs16-x64`/`nts-vs17-x64` zip entries with their `sha256`.
- Produces: `pub fn merged(builtin: Vec<Release>, live: Vec<Release>) -> Vec<Release>`: deduplicate on `(kind, version)`, with live entries winning, sorted by kind then version descending (numeric compare per dot part).

- [ ] **Step 1: Tests.** `catalog::tests::parses_php_json` uses an inline fixture with one `8.3` entry holding `nts-vs16-x64.zip.path = "php-8.3.32-nts-Win32-vs16-x64.zip"` and `sha256 = "ab…"`, plus a `ts-vs16-x64` entry. Expect exactly 1 release, `version == "8.3.32"`, `url == "https://windows.php.net/downloads/releases/php-8.3.32-nts-Win32-vs16-x64.zip"`, and `sha256 == Some("ab…")`. `catalog::tests::version_order` expects `"8.10.0" > "8.9.1"`.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement with `serde_json::Value`.
- [ ] **Step 4:** Run → PASS.
- [ ] **Step 5:** Stop for review.

### Task 3: Download and install job

**Files:** Create `src/ui/env/fetch.rs`

**Interfaces:**
- Consumes: `Release`, `EnvPaths`, `platform::run_hidden`.
- Produces: `pub enum JobMsg { Progress(String), Done(Result<PathBuf, String>) }` and `pub fn spawn_install(rel: Release, paths: EnvPaths) -> Receiver<JobMsg>`.
- Steps inside: `curl -fL --retry 2 -o downloads\<file>.part <url>` → rename to `<file>` → verify `sha256` when `Some` (`certutil -hashfile <f> SHA256`, compared case-insensitively) → for `.zip`, `tar -xf <f> -C <dest>.partial` → if the archive has a single top-level folder (Apache's `Apache24`), move it up one level → rename `.partial` to `dest`. For `.phar`/`.exe`, copy into `dest`. Composer also gets `composer.bat` containing `@php "%~dp0composer.phar" %*`.
- Produces: `pub fn installed(paths: &EnvPaths, kind: Kind) -> Vec<String>` (versions whose dir exists and does not end in `.partial`), and `pub fn uninstall(paths, kind, ver) -> Result<(), String>`, which refuses while that version is running (check via Task 6's `Supervisor::is_running`).
- Pure helpers for tests: `fn sha_from_certutil(output: &str) -> Option<String>`, `fn single_top_dir(dir: &Path) -> Option<PathBuf>`.

- [ ] **Step 1: Tests.** `fetch::tests::certutil_parse` takes the real certutil output shape (`SHA256 hash of x:\r\nab cd ef…\r\nCertUtil: -hashfile command completed successfully.`) and expects the lowercase hex without spaces. `fetch::tests::partial_not_installed` creates `apps\php-8.3.32.partial` in a temp root and expects `installed(..)` to be empty. `fetch::tests::sha_mismatch_cleans` runs an install against a local `file:///` URL (curl supports it) with a wrong sha and expects `Err` containing `"SHA256"`, with no `apps\` entry left behind.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run → PASS.
- [ ] **Step 5:** Stop for review.

### Task 4: php.ini management

**Files:** Create `src/ui/env/phpini.rs`

**Interfaces:**
- Produces: `pub fn prepare(php_dir: &Path) -> Result<(), String>`. If `php.ini` is missing, copy `php.ini-development` and set `extension_dir = "ext"`. Enable `curl`, `fileinfo`, `gd`, `intl`, `mbstring`, `openssl`, `pdo_mysql`, `mysqli`, `zip`, `sodium`, but only those whose `ext\php_<name>.dll` exists.
- Produces pure text helpers that keep every other line and the original line endings: `pub fn extensions(text: &str) -> Vec<(String, bool)>` (understands both `extension=gd` and `extension=php_gd.dll`; `;extension=` means disabled), `pub fn set_extension(text: &str, name: &str, on: bool) -> String` (uncomment an existing line, or else append under the last `extension=` line), `pub fn get_value(text, key) -> Option<String>`, and `pub fn set_value(text, key, value) -> String`.
- UI (Environment page, PHP card): button "php.ini" opens the file with the existing `open_path`. Button "Extensions" shows a checkbox list from `extensions()` intersected with the DLLs in `ext\`. Toggling writes the file and marks that version "restart needed".

- [ ] **Step 1: Tests.** `phpini::tests::toggle_keeps_crlf` takes `"a=1\r\n;extension=gd\r\n"`, runs `set_extension(..,"gd",true)` and expects `"a=1\r\nextension=gd\r\n"`. `phpini::tests::dll_form` checks that `extensions("extension=php_curl.dll\n")` returns `[("curl", true)]`. `phpini::tests::set_value_adds` checks that `set_value("", "memory_limit", "512M")` contains `memory_limit = 512M`.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run → PASS.
- [ ] **Step 5:** Stop for review.

### Task 5: Environment page (install/uninstall UI)

**Files:** Modify `src/ui/env/mod.rs`

**Interfaces:**
- Consumes: Tasks 2–4.
- On open, `EnvState` fetches `releases.json` once on a thread. If that fails, the page shows only the builtin list and a muted note "offline: showing built-in versions".
- Layout follows the spec's UI sketch: one card per kind, a row per installed version (status dot, port, buttons), and an "Install version ▾" combo built from `merged()`, minus installed versions. Job progress shows in the row, and errors use the existing toast/`last_error` style from `services.rs`. "Uninstall" asks for confirmation.

- [ ] **Step 1:** Manual check: install PHP 8.3 and 7.4 from the page, then confirm `apps\php-8.3.*\php.ini` exists with `extension_dir = "ext"`, and that `apps\php-8.3.*\php.exe -m` lists `pdo_mysql` and `mbstring`.
- [ ] **Step 2:** `cargo test` (all) → PASS, and `cargo check --no-default-features` → OK.
- [ ] **Step 3:** Stop for review. **Milestone 1 done.**

## Milestone 2 — Apache, PHP-CGI pool, Sites (HTTP)

### Task 6: Process supervisor

**Files:** Create `src/ui/env/procs.rs`. Modify `src/ui/services.rs`: make `port_open` `pub(crate)`.

**Interfaces:**
- Produces: `pub enum Svc { PhpCgi { ver: String, i: u8 }, Apache, Mysql { ver: String } }` with `fn key(&self) -> String` (`php-8.3.32-0`, `apache`, `mysql-8.4.3`).
- Produces: `pub struct Supervisor` with `fn start(&mut self, svc: Svc, cmd: Command, ports: &[u16]) -> Result<(), String>`. It fails before spawning if any port is in use (`"port {p} is already in use"`), logs to `logs\<key>.log`, and writes `logs\<key>.pid`.
- `fn stop(&mut self, key: &str, graceful: Option<Box<dyn FnOnce() -> Result<(), String>>>, timeout: Duration)`: run `graceful` if present, wait up to `timeout` for the process to exit, then `taskkill /T /F`.
- `fn is_running(&self, key) -> bool`, `fn tick(&mut self)`: restart a dead `PhpCgi` at most 5 times a minute. `fn adopt(&mut self, logs: &Path)`: read `*.pid` files and keep the live ones as running, without a `Child` handle; stopping those uses the PID.
- `fn start_group(&mut self, items: Vec<(Svc, Command, Vec<u16>)>) -> Result<(), String>`: when any item fails, stop the ones already started, then return the error.
- `impl Drop`: stop everything; MySQL goes through its graceful closure (registered by Task 11) with a 20 s timeout.
- PHP-CGI command: `php-cgi.exe -b 127.0.0.1:<port> -c <php_dir>\php.ini` with env `PHP_FCGI_MAX_REQUESTS=0`, run with `run_hidden`.

- [ ] **Step 1: Tests.** `procs::tests::port_busy_refuses` holds a `TcpListener` on `127.0.0.1:0` and expects `start(.., &[that_port])` to return an `Err` containing that port. `procs::tests::group_rollback` makes the second item use a busy port and expects the first item's process to no longer be running. `procs::tests::adopt_live_pid` writes `std::process::id()` into `x.pid` and expects `adopt` to report `is_running("x")`. Use `cmd /C ping -n 30 127.0.0.1` as the dummy child.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run → PASS.
- [ ] **Step 5:** Stop for review.

### Task 7: Apache config generator

**Files:** Create `src/ui/env/apache.rs`

**Interfaces:**
- Consumes: `Site` (Task 8), `EnvPaths`, `Settings` ports.
- Produces: `pub fn httpd_conf(server_root: &Path, paths: &EnvPaths, http: u16, https: u16, ssl: bool) -> String`. Required contents:
  - `ServerRoot`.
  - `Listen 127.0.0.1:<http>`, plus `Listen 127.0.0.1:<https>` when `ssl`.
  - Modules: `mod_authz_core`, `mod_authz_host`, `mod_dir`, `mod_mime`, `mod_log_config`, `mod_rewrite`, `mod_headers`, `mod_deflate`, `mod_filter`, `mod_alias`, `mod_env`, `mod_setenvif`, `mod_proxy`, `mod_proxy_fcgi`, `mod_proxy_balancer`, `mod_lbmethod_byrequests`, `mod_slotmem_shm`, `mod_access_compat`, `mod_ssl` when `ssl`, and `mod_socache_shmcb` when `ssl`.
  - `IncludeOptional "<vhosts>/*.conf"`.
  - `ErrorLog` pointing into `logs\`.
- Produces: `pub fn vhost_conf(site: &Site, php_ports: &[u16], http: u16, https: u16, cert: Option<(&Path, &Path)>, logs: &Path) -> String`. Each version gets a `<Proxy "balancer://php<maj><min>">` with one `BalancerMember "fcgi://127.0.0.1:<port>"` per port. The PHP block mirrors FlyEnv's (spec, *Yang sudah diputuskan*), with `SetHandler "proxy:balancer://php83"`. Also included: `AllowOverride All`, the DENY FILES block, and a `*:<https>` vhost when `site.ssl` and `cert` are both `Some`.
- Produces: `pub fn write_all(...) -> Result<(), String>`, which rewrites `vhosts\*.conf` for all sites, deleting orphans.

- [ ] **Step 1: Tests.** `apache::tests::paths_quoted` uses root `D:\My Projects\a b` and expects the output to contain `DocumentRoot "D:/My Projects/a b"` and `<Directory "D:/My Projects/a b">`. `apache::tests::balancer_members` uses ports `[9930,9931]` and expects 2 `BalancerMember` lines plus `SetHandler "proxy:balancer://php83"`. `apache::tests::no_ssl_block_without_cert` expects no `*:8443` vhost when `cert` is `None`.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run → PASS.
- [ ] **Step 5:** Stop for review.

### Task 8: Site model and storage

**Files:** Create `src/ui/env/sites.rs`. Modify `src/ui/services.rs`: make `escape`/`unescape` `pub(crate)`.

**Interfaces:**
- Produces: `#[derive(Clone, Debug, PartialEq)] pub struct Site { pub host: String, pub root: PathBuf, pub php: String, pub ssl: bool }`.
- Produces: `pub fn load(path: &Path) -> (Vec<Site>, Option<String>)` and `pub fn save(path: &Path, sites: &[Site]) -> Result<(), String>`. The file is `%APPDATA%\glint\sites.tsv`, header `# glint sites v1`, columns host, root, php, ssl(0/1).
- Produces: `pub fn validate_host(h: &str) -> Result<String, String>` (lowercases; requires labels `[a-z0-9-]`, 1–63 chars, at least one dot, and no leading/trailing `-`), and `pub fn suggest_root(dir: &Path) -> PathBuf` (returns `dir\public` when `dir\artisan` exists, otherwise `dir`).

- [ ] **Step 1: Tests.** `sites::tests::roundtrip` uses a root with a tab and a backslash and expects it to survive save → load. `sites::tests::host_rules` expects `"Pdf.Test"` → `Ok("pdf.test")`, and `"pdf"`, `"-a.test"`, `"a b.test"`, `"a.test\r"` → `Err`. `sites::tests::laravel_public` expects a temp dir containing `artisan` to give `<dir>\public`.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run → PASS.
- [ ] **Step 5:** Stop for review.

### Task 9: hosts file block and elevated helper

**Files:** Create `src/ui/env/hosts.rs`. Modify `src/main.rs:54-70`: before the `ls` argument parsing, under `#[cfg(feature = "gui")]`, handle `--apply-hosts <file>` by calling `ui::env::hosts::apply_from_file`, and return its exit code.

**Interfaces:**
- Produces: `pub fn merge(existing: &str, hosts: &[String]) -> String`. It replaces or appends the `# glint-begin` … `# glint-end` block with `127.0.0.1 <host>` lines, keeps everything else byte-for-byte (BOM, CRLF), and uses the file's dominant line ending for the block.
- Produces: `pub fn foreign_conflicts(existing: &str, hosts: &[String]) -> Vec<String>` (hosts also listed outside the block), and `pub fn validate_block(content: &str) -> Result<(), String>` (inside the block, only `127.0.0.1`/`::1` plus a `validate_host`-valid name are allowed).
- Produces: `pub fn apply_from_file(tmp: &Path) -> i32`. It runs in the elevated process: read the tmp file, `validate_block`, copy `hosts` → `hosts.glint.bak`, write `hosts.glint.tmp` then rename it over `hosts`, clearing the read-only attribute first. Returns 0 on success and 1 on error, with the error written to `<tmp>.err`.
- Produces: `pub fn apply_elevated(new_content: &str) -> Result<(), String>`. It writes the tmp file into `%TEMP%`, runs `powershell -NoProfile -Command "$p = Start-Process -FilePath '<exe>' -ArgumentList '--apply-hosts','<tmp>' -Verb RunAs -Wait -PassThru; exit $p.ExitCode"` (single quotes in paths doubled), and returns `Err("cancelled")` when the user declines UAC.

- [ ] **Step 1: Tests.** `hosts::tests::keeps_foreign` takes `"\u{feff}127.0.0.1 a.test\r\n"` plus a merge of `["b.test"]` and expects the result to start with the BOM line unchanged and contain `# glint-begin\r\n127.0.0.1 b.test\r\n# glint-end\r\n`. `hosts::tests::replaces_block` expects a second merge with `[]` to leave an empty block and no duplicate markers. `hosts::tests::conflict` expects `foreign_conflicts("127.0.0.1 a.test\n", ["a.test"])` to be `["a.test"]`. `hosts::tests::rejects_injection` expects a block line `0.0.0.0 x.test` or `127.0.0.1 x.test evil` to give `Err`.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run → PASS.
- [ ] **Step 5:** Stop for review.

### Task 10: Sites page and "Start stack"

**Files:** Modify `src/ui/env/mod.rs`

**Interfaces:**
- Consumes: Tasks 6–9.
- Sites page: a list as in the spec sketch, with Add/Edit form fields (folder picker via a text field, plus a "Browse" that reuses the Files page path; host prefilled from the folder name + `.test`; PHP combo of installed versions; HTTPS checkbox disabled until Task 11's mkcert is installed). Saving does `sites::save` → `apache::write_all` → `hosts::merge` + `apply_elevated` only when the host set changed → Apache restart if running. Foreign conflicts show as a warning row.
- Row buttons: open `http://<host>:<http>/` (via `open_path`), edit, terminal (Task 15), delete.
- Environment page: "Start stack" uses `start_group` to start php-cgi pools for the versions used by sites, then Apache (`bin\httpd.exe -f <conf>\httpd.conf`, after `httpd -t` passes; on failure show its stderr). "Stop stack" does the reverse. An autostart checkbox is stored in `config.conf` key `env_autostart`.

- [ ] **Step 1:** Manual check: with FlyEnv/Laragon still running, add `tisera-pembeli.test` → `D:\laragon\www\tisera-pembeli` on PHP 8.3. Accept UAC. Start the stack. `curl -s -o NUL -w "%{http_code}" http://tisera-pembeli.test:8080/` should return the same status code as the FlyEnv URL. Open ten tabs at once; none should hang (pool).
- [ ] **Step 2:** `cargo test` → PASS.
- [ ] **Step 3:** Stop for review. **Milestone 2 done (first usable version).**

## Milestone 3 — SSL and MySQL

### Task 11: mkcert and HTTPS

**Files:** Create `src/ui/env/ssl.rs`

**Interfaces:**
- Produces: `pub fn ca_installed(mkcert: &Path) -> bool` (true when the file `mkcert -CAROOT`\`rootCA.pem` exists), `pub fn install_ca(mkcert) -> Result<(), String>` (`mkcert -install`; Windows shows its own confirmation dialog), and `pub fn ensure_cert(mkcert, paths, host) -> Result<(PathBuf, PathBuf), String>` (runs `mkcert -cert-file certs\<host>\cert.pem -key-file certs\<host>\key.pem <host>` only when missing).
- Set `CAROOT=<root>\certs\ca` so glint's CA stays separate from FlyEnv/Laragon (spec: CAs coexist).
- Wire it into Task 10: enable the HTTPS checkbox, and pass `cert` to `vhost_conf`.

- [ ] **Step 1: Test.** `ssl::tests::cert_paths` expects `ensure_cert`'s returned paths to end with `certs\pdf.test\cert.pem`/`key.pem` (pure path helper `cert_paths(paths, host)`).
- [ ] **Step 2:** Run → FAIL → implement → PASS.
- [ ] **Step 3:** Manual: `https://pdf.test:8443/` opens without a browser warning.
- [ ] **Step 4:** Stop for review.

### Task 12: MySQL install, root password, graceful stop

**Files:** Create `src/ui/env/mysql.rs`

**Interfaces:**
- Produces:
  - `pub fn init(mysql_dir, datadir, port) -> Result<(), String>`: runs `bin\mysqld --initialize-insecure --datadir=<d> --console`, then writes `<d>\..\my-<ver>.ini` with `[mysqld] datadir`, `port`, `bind-address=127.0.0.1`, `mysqlx=OFF`.
  - `pub fn secure(mysql_dir, port, root_pw: &str, shutdown_cnf: &Path) -> Result<(), String>`: runs `bin\mysql -uroot --skip-password -h127.0.0.1 -P<port>` with SQL on stdin, `ALTER USER 'root'@'localhost' IDENTIFIED BY '<pw>'; CREATE USER 'glint_shutdown'@'localhost' IDENTIFIED BY '<random32>'; GRANT SHUTDOWN ON *.* TO 'glint_shutdown'@'localhost';`. It then writes `shutdown_cnf` (`[client] user/password/host/port`).
  - `pub fn sql_quote(s: &str) -> String` (escapes `\` and `'`).
  - `pub fn graceful_stop(mysql_dir, shutdown_cnf) -> Result<(), String>`: `bin\mysqladmin --defaults-extra-file=<cnf> shutdown`.
- The random password comes from 32 bytes of `std::collections::hash_map::RandomState`-seeded hashing over time + PID, hex-encoded. `shortcut: not a CSPRNG; it only guards a SHUTDOWN-only local account, upgrade if it ever guards data.`
- UI: on MySQL install, show a dialog asking for the root password (with a note that it can match the projects' `.env`; empty is allowed), then `init` → start → `secure`. The service starts via `Supervisor` with the graceful closure registered (Task 6).

- [ ] **Step 1: Tests.** `mysql::tests::quote` expects `sql_quote("a'b\\c") == "'a\\'b\\\\c'"` (Rust literals). `mysql::tests::ini_contents` expects the generated ini to contain `bind-address=127.0.0.1` and `port=3307` (pure fn `my_ini(datadir, port) -> String`).
- [ ] **Step 2:** Run → FAIL → implement → PASS.
- [ ] **Step 3:** Manual: install MySQL 8.4, set a password, then close glint. `logs\mysql-8.4.*.log` should end with `Shutdown complete`, and must not show "crash recovery" on the next start.
- [ ] **Step 4:** Stop for review.

## Milestone 4 — Import (Laragon first)

### Task 13: Database import engine

**Files:** Create `src/ui/env/import/mod.rs`, `src/ui/env/import/db.rs`

**Interfaces:**
- Produces: `pub enum DbSource { Running { bin: PathBuf, host: String, port: u16, user: String, password: String }, Datadir { bin: PathBuf, datadir: PathBuf } }`. Passwords are held in memory only and written to a temp `--defaults-extra-file` that is deleted afterwards.
- Produces: `pub fn list_databases(src: &DbSource) -> Result<Vec<String>, String>` (drops `mysql`, `sys`, `information_schema`, `performance_schema`), and `pub fn spawn_import(src: DbSource, dbs: Vec<String>, target_bin: PathBuf, target_cnf: PathBuf, overwrite: Vec<String>) -> Receiver<JobMsg>`. Each db is streamed with `mysqldump --single-transaction --routines --triggers --events --databases <db>` piped into the target `mysql`. Dbs that exist in the target and are not in `overwrite` are skipped, with a report.
- `Datadir` mode starts the source `mysqld` with `--no-defaults --datadir=<d> --skip-grant-tables --enable-named-pipe --socket=glint-import-<pid> --skip-networking --console`, connects tools with `--protocol=PIPE --socket=...`, and stops it with `mysqladmin --protocol=PIPE --socket=... shutdown`. It refuses with `"datadir is in use"` when `<d>\*.pid` holds a live PID or the log shows `Unable to lock`.
- Produces: `pub fn datadir_version(d: &Path) -> Option<String>` (reads `mysql_upgrade_history` JSON → last `version`, else `mysql_upgrade_info` text), and `pub fn match_binary(version: &str, bins: &[PathBuf]) -> Option<PathBuf>` (same major.minor; `None` when ambiguous or unknown, so the wizard asks the user).

- [ ] **Step 1: Tests.** `db::tests::upgrade_history` takes the real Laragon shape `{"file_format":"1","upgrade_history":[{"version":"8.4.3",...}]}` and expects `Some("8.4.3")`. `db::tests::match_minor` expects `8.4.3` with bins `[mysql-8.0.30-winx64, mysql-8.4.3-winx64]` to pick the 8.4 one, and version `None` to give `None`. `db::tests::system_dbs_hidden` checks the filter fn.
- [ ] **Step 2:** Run → FAIL → implement → PASS.
- [ ] **Step 3:** Manual: with Laragon MySQL stopped, import one small db from `D:\laragon\data\mysql-8.4` and compare row counts of 3 tables on both sides.
- [ ] **Step 4:** Stop for review.

### Task 14: Laragon and FlyEnv detection and parsers, import wizard

**Files:** Create `src/ui/env/import/laragon.rs`, `src/ui/env/import/flyenv.rs`, and `src/ui/env/import/wizard.rs`

**Interfaces:**
- Produces: `pub struct Found { pub kind: &'static str, pub root: PathBuf, pub sites: Vec<Site>, pub php_bins: Vec<PathBuf>, pub mysql_bins: Vec<PathBuf>, pub datadirs: Vec<PathBuf> }`.
- Produces: `laragon::detect(candidates: &[PathBuf]) -> Option<Found>`. Candidates are `C:\laragon`, `D:\laragon`, and the user's choice; a root needs `laragon.exe`.
- Produces: `laragon::parse_vhost(text: &str) -> Option<(String, PathBuf, bool)>` (host, root, has 443). It supports `define ROOT "..."`/`define SITE "..."` with `${ROOT}`/`${SITE}`, and the plain `DocumentRoot`/`ServerName` form. Nginx `server_name`/`root` go in `parse_nginx`. Sites are deduplicated by host. The PHP version for every Laragon site defaults to the highest `bin\php\php-*`, and the user can change it per row.
- Produces: `flyenv::detect(root: &Path) -> Option<Found>` and `flyenv::parse_vhost(text) -> Option<(String, PathBuf, bool, Option<String>)>`, which maps `proxy:fcgi://127.0.0.1:90XX` to `"X.Y"` (`9074` → `"7.4"`, `9083` → `"8.3"`).
- Produces: `pub fn copy_ini_settings(src_ini: &str, dst_ini: &str, dst_ext_dir: &Path) -> (String, Vec<String>)`. It returns the new text plus a list of skipped extensions, copies enabled `extension=` lines and `memory_limit`, `upload_max_filesize`, `post_max_size`, `max_execution_time`, and uses Task 4's helpers.
- Wizard UI (Environment → "Import"), steps from the spec: Detect (Laragon, FlyEnv, or "Other system" = a `DbSource::Running` form plus manual sites) → Sites (checkboxes, none preselected, with "select all") → PHP mapping (offer to install a matching x.y via Task 3) → Databases (Task 13) → summary → Apply (one UAC) → report.

- [ ] **Step 1: Tests.** `laragon::tests::define_form` uses the exact text of `D:\laragon\etc\apache2\sites-enabled\auto.pdf.test.conf` (copy it into the test as a literal) and expects `("pdf.test", "D:/laragon/www/pdf", true)`. `laragon::tests::plain_form` covers `ServerName a.test` / `DocumentRoot "C:/x"`. `flyenv::tests::fcgi_port` uses a trimmed copy of a FlyEnv vhost with `9074` and expects `Some("7.4")`. `import::tests::ini_copy_skips_missing` expects `extension=imagick` with no DLL to land in skipped and `memory_limit=1G` to be copied.
- [ ] **Step 2:** Run → FAIL → implement → PASS.
- [ ] **Step 3:** Manual: run the import on this laptop's Laragon. 41 sites should be listed, with none checked. Import 2 sites and 1 db, and each opens at `:8080`.
- [ ] **Step 4:** Stop for review. **Milestone 4 done.**

## Milestone 5 — Finishing

### Task 15: Terminal with the right PATH, Settings, docs

**Files:** Modify `src/ui.rs` `spawn_terminal` (add `extra_path: &[PathBuf]`, prepended to `PATH` via `Command::env`), `src/ui/env/mod.rs` (site row "terminal" passes the site's PHP dir, `apps\composer`, and MySQL `bin`), the Settings page (fields for `env_root` and the ports from Task 1, with a note "changing ports rewrites the Apache config and needs a stack restart"), and `NOTES.md` (Windows section: data layout, ports, UAC behaviour, and how to switch to 80/443/3306).

- [ ] **Step 1: Test.** `ui::tests::path_prepend` (pure fn `prepend_path(existing: &OsStr, extra: &[PathBuf]) -> OsString`) puts the extras first, joined with `;` on Windows.
- [ ] **Step 2:** Run → FAIL → implement → PASS.
- [ ] **Step 3:** Manual: the terminal from the `tisera-pembeli.test` row shows `php -v` 8.3 and `composer -V` working.
- [ ] **Step 4:** Orchestrator: full `cargo test`, `cargo check --no-default-features`, `cargo build --release`, and a smoke of all 10 pages.
- [ ] **Step 5:** Stop for review. Report to the user, and do not commit unless asked.
