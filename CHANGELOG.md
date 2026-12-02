# Changelog

All notable changes to glint. Versions follow [Semantic Versioning](https://semver.org/).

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
