# glint di Linux dan macOS: sumber engine, alur, dan perubahan kode

Tanggal riset: 2026-12-01. Dikerjakan dari mesin Windows (tanpa WSL, tanpa Docker), jadi:

- **VERIFIED** = dibuktikan hari ini dengan request HTTP nyata atau dengan membedah file yang diunduh (header ELF/Mach-O, isi arsip). Bukti ada di Lampiran A, dirujuk sebagai `[V1]`..`[V25]`.
- **UNVERIFIED** = belum dijalankan di Linux/macOS sungguhan, atau berasal dari pengetahuan umum. Setiap butir UNVERIFIED punya langkah uji di bagian (e).

Tidak ada binary Linux/macOS yang dieksekusi dalam riset ini. Semua klaim "bisa jalan" untuk Linux/macOS berstatus UNVERIFIED sampai uji di bagian (e) lolos.

---

## (a) Tabel rekomendasi

Target: Linux x86_64 + aarch64 (glibc; catatan musl), macOS arm64 + x86_64.

| Engine | OS | Sumber yang direkomendasikan | Pola URL | Versi terverifikasi | Catatan penting | Keyakinan |
|---|---|---|---|---|---|---|
| PHP (tahap 1) | Linux x86_64/aarch64 | static-php-cli hosted, direktori `bulk` (static musl, jalan di glibc dan musl). Dua arsip per versi: `fpm` + `cli` | `https://dl.static-php.dev/static-php-cli/bulk/php-{ver}-{fpm\|cli}-linux-{x86_64\|aarch64}.tar.gz` | 8.5.8, 8.4.23, 8.3.32, 8.2.32, 8.1.34, 8.0.30 `[V1]` | Tanpa 7.4. Tanpa php-cgi (hanya cli/fpm/micro). Ekstensi tertanam, tidak bisa on/off. Tanpa xdebug, **tanpa pdo_sqlite/pdo_pgsql** `[V2]`. Tertinggal 5 patch dari php.net `[V7]`. Tanpa sha256 dari penyedia. Sama dengan yang dipakai FlyEnv `[V6]` | Tinggi (arsip ada), sedang (runtime) |
| PHP (tahap 2, setelah spike) | Linux x86_64/aarch64 | Paket Alpine (`.apk` = tar.gz) + loader musl bawaan paketnya. php-cgi **dan** php-fpm, tiap ekstensi satu `.so` | `https://dl-cdn.alpinelinux.org/alpine/{v3.x}/{main\|community}/{x86_64\|aarch64}/{paket}-{ver}.apk`, versi dibaca dari `APKINDEX.tar.gz` | 7.4.33 (v3.15), 8.0.30 (v3.16), 8.1.34 (v3.19), 8.2.35 (v3.22), 8.3.37 / 8.4.28 / 8.5.13 (v3.24) `[V11]` | Satu-satunya jalur yang memberi 7.4 + on/off ekstensi + xdebug tanpa root dan tanpa kompilasi. ±83 paket, 29 MB unduh, 89 MB terpasang per versi `[V12]`. Dijalankan lewat `ld-musl-*.so.1 --library-path … --argv0 …` `[V13]`. Runtime UNVERIFIED | Tinggi (paket ada), **rendah sampai spike lolos** |
| PHP | macOS arm64/x86_64 | static-php-cli hosted `bulk`, `fpm` + `cli` | `…/bulk/php-{ver}-{fpm\|cli}-macos-{aarch64\|x86_64}.tar.gz` | sama dengan Linux tahap 1 `[V1]` | Hanya dylib sistem, bertanda tangan, minimum macOS 12 `[V5]`. Batasan sama: tanpa 7.4, tanpa toggle ekstensi, tanpa pdo_sqlite | Tinggi (arsip), sedang (runtime) |
| PHP 7.4 | macOS | Tidak ada binary portabel. Fallback: pengguna pasang `shivammathur/php/php@7.4` lewat Homebrew, glint mendaftarkan path-nya ("Tambah PHP yang sudah ada") | bottle `ghcr.io/v2/shivammathur/php` `[V10]` | 7.4.33 (arm64, tanpa Intel) | Butuh Homebrew. Bukan self-managed | Sedang |
| Apache httpd | Linux | 1) binary sistem bila sudah ada (`/usr/sbin/apache2` atau `/usr/sbin/httpd`), dijalankan sebagai user dengan config glint. 2) Bila tidak ada: paket Alpine + loader musl (setelah spike). 3) Tampilkan perintah `sudo apt install apache2` / `sudo dnf install httpd` | Alpine: `…/alpine/v3.24/main/{arch}/apache2-2.4.71-r0.apk` + `apache2-proxy`, `apache2-ssl`, `apr`, `apr-util`, `pcre2`, `libexpat`, `libuuid`, `zlib`, `libcrypto3`, `libssl3`, `musl` | 2.4.71 (Alpine v3.21..v3.24) `[V11]`; Debian trixie 2.4.71 `[V14]` | 14 paket, 5,3 MB unduh `[V12]`. Proyek Apache hanya merilis source; conda-forge **tidak punya** httpd `[V8]`; bottle Homebrew tidak relocatable `[V9]` | Sedang |
| Apache httpd | macOS | 1) `/usr/sbin/httpd` bawaan macOS dengan `-f` config glint. 2) Fallback: `$(brew --prefix)/opt/httpd/bin/httpd` | tidak diunduh | Apple merilis httpd 2.4.66 di proyek `apache-886` `[V15]`; Homebrew 2.4.71 `[V9]` | Keberadaan dan versi di macOS pengguna UNVERIFIED (perlu `httpd -v` di Mac). Modul di `/usr/libexec/apache2/` | Sedang |
| MySQL 8.4 LTS | Linux x86_64 | Tarball generik resmi, varian `minimal` | `https://dev.mysql.com/get/Downloads/MySQL-8.4/mysql-{ver}-linux-glibc2.28-x86_64-minimal.tar.xz` | 8.4.13.1, 79.749.324 byte `[V17]` | Butuh `libaio.so.1` dan `libnuma.so.1` dari sistem `[V18]`. Ubuntu 24.04+/Debian 13 hanya punya `libaio.so.1t64` `[V20]`. glibc >= 2.28. Tidak ada build musl | Tinggi |
| MySQL 8.4 LTS | Linux aarch64 | Tarball generik resmi, **tidak ada varian minimal** | `…/mysql-{ver}-linux-glibc2.28-aarch64.tar.xz` | 8.4.13.1, 823.816.924 byte `[V17]` | Unduhan 824 MB (berisi binary debug). Sama butuh libaio/libnuma | Tinggi (arsip), sedang |
| MySQL 8.4 LTS | macOS arm64 | Tarball resmi | `…/mysql-{ver}-macos15-arm64.tar.gz` | 8.4.13.1, 165.361.031 byte `[V17]` | Label `macos15`; jalan di macOS lebih baru UNVERIFIED | Tinggi (arsip) |
| MySQL 8.4 LTS | macOS x86_64 | Tarball resmi, **berhenti di 8.4.11** | `https://cdn.mysql.com/archives/mysql-8.4/mysql-8.4.11-macos15-x86_64.tar.gz` | 8.4.11, 171.974.960 byte `[V17]` | 8.4.12, 8.4.13, 8.4.13.1 untuk Intel Mac: 404. Tidak ada pembaruan keamanan lagi | Tinggi |
| Composer | semua | phar resmi | `https://getcomposer.org/download/latest-stable/composer.phar` (+ `.sha256sum`) | 2.11.3 `[V21]` | Sama dengan Windows; shim `sh` menggantikan `composer.bat` | Tinggi |
| mkcert | semua | Binary tunggal GitHub | `https://github.com/FiloSottile/mkcert/releases/download/v1.4.4/mkcert-v1.4.4-{linux-amd64\|linux-arm64\|darwin-amd64\|darwin-arm64}` | 1.4.4 `[V22]` | Tanpa digest. `-install` memanggil `sudo` di Linux **dan** macOS `[V22]`, gagal dari GUI tanpa terminal; lihat (b) | Tinggi (arsip), sedang (trust) |
| Hurl | Linux | tar.gz GitHub | `…/hurl/releases/download/{ver}/hurl-{ver}-{x86_64\|aarch64}-unknown-linux-gnu.tar.gz` | 8.1.0, sha256 dari `digest` API `[V23]` | Butuh `libxml2.so.2` dan `libcurl.so.4` dari sistem `[V23]`. Tidak ada build musl. Tata letak `bin/hurl` | Tinggi (arsip), sedang |
| Hurl | macOS | tar.gz GitHub | `…/hurl-{ver}-{aarch64\|x86_64}-apple-darwin.tar.gz` | 8.1.0 `[V23]` | | Tinggi (arsip) |
| DBX | Linux | AppImage, diekstrak saat pasang (`--appimage-extract`) agar tidak butuh FUSE | `…/t8y2/dbx/releases/download/v{ver}/DBX_{ver}_{amd64\|arm64}.AppImage` | 0.6.76, 125.233.656 / 121.719.304 byte `[V24]` | `DBX_DATA_DIR` di build desktop Linux UNVERIFIED. Kunci kredensial memakai Secret Service | Sedang |
| DBX | macOS | `.app.tar.gz` (atau `.dmg` lewat `hdiutil`) | arm64: `DBX_{ver}-beta.{tgl}.1_arm64.app.tar.gz`; x64: `DBX_x64.app.tar.gz`; `.dmg`: `DBX_{ver}_{arm64\|x64}.dmg` | 0.6.76 `[V24]` | Nama aset `.app.tar.gz` tidak konsisten: ambil URL dari `latest.json` (`darwin-aarch64`, `darwin-x86_64`). Notarisasi UNVERIFIED | Sedang |

Ringkasan keputusan:

1. **PHP**: tahap 1 pakai static-php `bulk` di kedua OS (jalur yang sama dengan FlyEnv). Jalankan **php-fpm**, bukan pool php-cgi.
2. **PHP di Linux tahap 2**: jalur Alpine + loader musl, karena hanya itu yang memenuhi "7.4, on/off ekstensi, xdebug, tanpa root, tanpa kompilasi". Jangan dikerjakan sebelum spike (e.2) lolos di mesin Linux pengguna.
3. **Apache**: tidak ada binary portabel resmi. macOS pakai httpd bawaan. Linux pakai binary sistem bila ada; kalau tidak, jalur Alpine (setelah spike) atau perintah pasang satu kali.
4. **MySQL**: tarball resmi. Intel Mac terkunci di 8.4.11.
5. Tidak ada web server Rust yang menghormati `.htaccess` secara setara `[V16]`.

---

## Jawaban atas pertanyaan kunci

### 1. PHP relocatable per versi tanpa root dan tanpa kompilasi?

Ya, dengan dua jalur yang sifatnya berbeda.

**static-php-cli hosted (`dl.static-php.dev`)** — VERIFIED `[V1]..[V5]`

- Direktori: `common`, `bulk`, `minimal` (Linux musl static + macOS), `gnu-bulk` (Linux glibc dinamis saja), `windows`.
- SAPI: `cli`, `fpm`, `micro`. Tidak ada `cgi` (`--disable-cgi` terlihat di baris configure) `[V4]`.
- Versi: 8.0..8.5. Tidak ada 7.4 dan belum ada 8.6. Pembaruan terakhir 2026-07-07, sementara php.net sudah 8.4.28 / 8.3.37 / 8.5.13 / 8.6.0 (19 Nov 2026) `[V7]`.
- Ekstensi `bulk` `[V2]`: apcu, bcmath, bz2, calendar, ctype, curl, dba, dom, event, exif, fileinfo, filter, ftp, gd, gmp, iconv, imagick, imap, intl, mbregex, mbstring, mysqli, mysqlnd, opcache, openssl, opentelemetry, pcntl, pdo, pdo_mysql, pgsql, phar, posix, protobuf, readline, redis, session, shmop, simplexml, soap, sockets, sodium, sqlite3, swoole (+hook mysql/pgsql/sqlite), sysvmsg, sysvsem, sysvshm, tokenizer, xml, xmlreader, xmlwriter, xsl, zip, zlib.
- Ekstensi `common` `[V2]`: lebih sedikit; punya pdo_sqlite dan pdo_pgsql, tapi **tanpa** intl, mysqli, sodium, opcache.
- Tidak ada satu direktori yang punya `pdo_sqlite` sekaligus `intl`/`mysqli`/`sodium`.
- Toggle ekstensi: tidak bisa. Build `--disable-shared --enable-static` `[V4]`. Yang bisa hanya `disable_functions` atau pengaturan ini per ekstensi (mis. `opcache.enable=0`).
- `bulk` Linux: ELF static tanpa section header (hasil `--with-upx-pack`) `[V3]`. Jalan di distro glibc maupun musl (UNVERIFIED runtime).
- `gnu-bulk` Linux: dinamis terhadap glibc >= 2.17, butuh `libcrypt.so.1` dan `libstdc++.so.6` `[V4]`. `libcrypt.so.1` tidak ada secara bawaan di Fedora/Arch baru. Pakai `bulk`, bukan `gnu-bulk`.
- Arsip hanya berisi satu file (`php-fpm` atau `php`). Tidak ada `php.ini-development`, jadi glint harus membawa templat `php.ini` sendiri.
- Tidak ada sha256 dari penyedia.

**FlyEnv di Linux/macOS** — VERIFIED `[V6]`

- PHP: API `https://api.one-env.com/api/version/fetch` mengembalikan URL `dl.static-php.dev/static-php-cli/bulk/php-{ver}-fpm-{os}-{arch}.tar.gz`, lalu mengunduh arsip `cli` terpisah, menaruhnya di `static-php-{ver}/sbin/php-fpm` dan `…/bin/php`. Selain itu mendeteksi PHP dari Homebrew/MacPorts/direktori lokal.
- Apache: API mengembalikan 0 item untuk Linux dan macOS. FlyEnv hanya mendeteksi `apachectl`/`httpd` yang sudah terpasang (Homebrew, MacPorts, paket distro) dan meminta elevasi untuk port rendah di Linux.
- MySQL: macOS dari `dev.mysql.com` (tarball `macos15-arm64`); Linux 0 item (pakai paket sistem/Homebrew).

**Paket Alpine + loader musl** — paket VERIFIED `[V11]..[V13]`, runtime UNVERIFIED

- `.apk` adalah tar.gz; `tar -xzf` GNU mengekstraknya (hanya peringatan header `APK-TOOLS.checksum.SHA1`) `[V13]`.
- Semua binary Alpine ber-interpreter `/lib/ld-musl-x86_64.so.1`, yang tidak ada di distro glibc. Solusinya memanggil loader dari paket `musl` secara eksplisit:
  `rootfs/lib/ld-musl-x86_64.so.1 --library-path rootfs/lib:rootfs/usr/lib --argv0 <shim> rootfs/usr/bin/php84 "$@"`.
  Opsi `--library-path` dan `--argv0` ada di loader musl 1.2.2 (v3.15) dan 1.2.6 (v3.24) `[V13]`.
- `php-cgi84` butuh libxml2, libpcre2-8, libz, libedit, libargon2; ekstensi berupa `usr/lib/php84/modules/{nama}.so` dengan `etc/php84/conf.d/NN_{nama}.ini` berisi `extension={nama}` `[V13]`.
- Path bawaan terkompilasi (`/etc/php84`, `/usr/lib/php84/modules`) `[V13]` harus ditimpa: `-c <php.ini>`, env `PHP_INI_SCAN_DIR=` (kosong), dan `extension_dir` absolut di `php.ini`.
- Tiap versi PHP berasal dari rilis Alpine yang berbeda, jadi tiap instalasi membawa `rootfs` sendiri (musl + library versinya). Tidak ada berbagi library antar versi.
- Rilis Alpine lama (v3.15, v3.16, v3.19) tidak lagi diperbarui, tapi indeks dan paketnya masih tersedia (`Last-Modified` v3.15: 16 Mei 2026) `[V11]`.

**Yang ditolak**

- conda-forge `php`: hanya satu garis versi yang bergerak (8.5.x → 8.6.0); 7.4.27 hanya `linux-64` dari 2021 `[V8]`.
- shivammathur/homebrew-php dan bottle Homebrew: cellar tetap (`/opt/homebrew/Cellar`, `/home/linuxbrew/.linuxbrew/Cellar`), tidak relocatable, tidak ada bottle Intel Mac `[V9][V10]`. Hanya berguna bila Homebrew memang sudah terpasang.
- ondrej PPA / sury / Remi: butuh root untuk menambah repo, khusus distro. Tidak diperiksa (UNVERIFIED), hanya layak sebagai "PHP yang sudah ada" yang didaftarkan pengguna.

**Yang hilang dibanding Windows (jalur static-php)**: PHP 7.4, on/off ekstensi, memasang ekstensi PECL tambahan, xdebug, pdo_sqlite, patch terbaru, sha256 dari penyedia, php-cgi.

### 2. Apache httpd relocatable?

- Proyek Apache hanya merilis source. Tidak ada padanan Apache Lounge untuk Linux/macOS.
- **conda-forge**: `httpd`, `apache`, `apache2`, `apache-httpd`, `mod_fcgid` semuanya "could not be found" `[V8]`. Hanya `apr` yang ada.
- **Bottle Homebrew tanpa brew**: `httpd` 2.4.71 punya `cellar: /opt/homebrew/Cellar` (macOS) dan `/home/linuxbrew/.linuxbrew/Cellar` (Linux), jadi path prefix tertanam; 6 dependensi (`apr`, `apr-util`, `brotli`, `libnghttp2`, `openssl@4`, `pcre2`), `apr-util` juga non-relocatable; tidak ada bottle Intel Mac `[V9]`. Tidak layak.
- **macOS bawaan**: Apple masih merilis proyek `apache` (tag `apache-886`, httpd 2.4.66) `[V15]`. Klaim "masih ada di macOS 15/26, punya `mod_proxy_fcgi.so` dan `mod_ssl.so` di `/usr/libexec/apache2`, bisa `httpd -f <conf> -DFOREGROUND` sebagai user di port tinggi" berstatus UNVERIFIED, uji di (e.3).
- **Paket distro Debian** (dibedah, tidak dijalankan) `[V14]`: `apache2-bin_2.4.71-1~deb13u1_amd64.deb` (1,4 MB) berisi `/usr/sbin/apache2` yang hanya butuh `libpcre2-8.so.0`, `libaprutil-1.so.0`, `libapr-1.so.0`, `libc.so.6`; 118 modul shared termasuk `mod_proxy_fcgi`, `mod_rewrite`, `mod_ssl`, `mod_mpm_event`. Modul bawaan (built-in): `mod_log_config`, `mod_logio`, `mod_so`, `mod_unixd`, `mod_version`, `mod_watchdog`. Bisa dipakai tanpa root lewat `apt-get download apache2-bin libapr1t64 libaprutil1t64` + `dpkg-deb -x` + `LD_LIBRARY_PATH` (UNVERIFIED), tapi khusus keluarga Debian.
- **Paket Alpine** `[V11][V13]`: `apache2-2.4.71-r0.apk`; `httpd` butuh `libpcre2-8`, `libaprutil-1`, `libapr-1`, musl; 86 modul shared; built-in hanya `mod_so`. Satu jalur kode untuk semua distro dan kedua arsitektur. Runtime UNVERIFIED.
- **Build dari source**: butuh gcc, make, header pcre2/openssl/expat, beberapa menit. Bertentangan dengan "ringan, tanpa kompilasi". Hanya fallback terakhir, tidak direkomendasikan.
- **Alternatif Rust yang menghormati `.htaccess`**: pencarian crates.io `htaccess` hanya menemukan `webrunner` (122 unduhan, "zero-config dev server with CGI and .htaccess support") dan crate yang tidak relevan `[V16]`. Tidak ada yang mengimplementasikan `mod_rewrite`, `Options`, `<FilesMatch>`, `php_value`, `Header`, `AllowOverride` secara setara. Caddy/FrankenPHP/nginx tidak membaca `.htaccess`. Kesimpulan: tetap Apache.

Rekomendasi per OS:

| OS | Urutan |
|---|---|
| macOS | `/usr/sbin/httpd` → `$(brew --prefix)/opt/httpd/bin/httpd` → pesan "pasang Homebrew httpd" |
| Linux | binary sistem (`apache2`, `httpd` di `/usr/sbin`, `/usr/bin`) → paket Alpine + loader musl (bila spike lolos) → tampilkan perintah pasang satu kali (`sudo apt install apache2 && sudo systemctl disable --now apache2`, atau `sudo dnf install httpd`) |

Jalur "binary sistem" adalah yang dipakai FlyEnv. glint tidak pernah menyentuh service sistem atau `/etc/apache2`; glint menjalankan instance sendiri dengan config sendiri sebagai user.

### 3. MySQL 8.4 LTS

- Versi saat ini 8.4.13.1 (empat komponen; `catalog::valid_version` sudah menerimanya). `[V17]`
- Linux x86_64: `mysql-8.4.13.1-linux-glibc2.28-x86_64-minimal.tar.xz` 79.749.324 byte (sha256 hasil unduh: `88a70ec3dd9b55a79c0767b352022de95ff9b6ba7db439b6a7577544b4dce160`); penuh 834.301.444 byte.
- Linux aarch64: hanya penuh, 823.816.924 byte. `…-aarch64-minimal.tar.xz` → 404.
- `glibc2.17` untuk 8.4.13.1 → 404 (masih ada untuk 8.4.8 di `archives`).
- macOS arm64: `mysql-8.4.13.1-macos15-arm64.tar.gz` 165.361.031 byte. Varian `macos14`, `macos26` → 404.
- macOS x86_64: terakhir `mysql-8.4.11-macos15-x86_64.tar.gz` (ada di `Downloads/MySQL-8.4/` dan `archives/mysql-8.4/`). 8.4.12 ke atas → 404.
- Library sistem yang dibutuhkan (dari header ELF) `[V18]`:
  - `mysqld`: `libaio.so.1`, `libnuma.so.1`, glibc, `libstdc++.so.6`, `libgcc_s.so.1`. OpenSSL, protobuf, abseil dibawa di `lib/private` (RUNPATH `$ORIGIN/../lib/private`).
  - `mysql` (klien): tambahan `libncurses.so.6`, `libtinfo.so.6`.
  - `mysqladmin`, `mysqldump`: hanya glibc/libstdc++.
- Ubuntu 24.04 (noble) dan Debian 13 (trixie): paket `libaio1t64` hanya berisi `libaio.so.1t64` `[V20]`, jadi `mysqld` gagal mencari `libaio.so.1`. Perbaikan tanpa root (UNVERIFIED): buat symlink `apps/mysql-{ver}/lib/private/libaio.so.1` → `/usr/lib/{triplet}/libaio.so.1t64` (RUNPATH mencakup `lib/private`). Bila libaio/libnuma sama sekali tidak terpasang: tampilkan `sudo apt install libaio1t64 libnuma1` / `sudo dnf install libaio numactl-libs`.
- Opsi `--console` ada di binary Linux ("Write error output on screen; don't remove the console window on windows.") `[V19]`, jadi `mysql::start_command` dan `init` tidak perlu diubah untuk itu.
- `--enable-named-pipe` **tidak ada** di binary Linux `[V19]`; mysqld akan menolak opsi tak dikenal. Di Unix ganti dengan socket: `--socket=<path>` di server, `--protocol=SOCKET --socket=<path>` di klien, tetap `--skip-networking`.
- Path socket Unix dibatasi ±107 byte (Linux) / 104 byte (macOS) (UNVERIFIED, pengetahuan umum). Pakai path pendek: `$XDG_RUNTIME_DIR/glint/…` di Linux, `$TMPDIR` di macOS; jangan di bawah `~/Library/Application Support/glint/...`.
- Server utama: tetap TCP `127.0.0.1:{port}` seperti Windows, ditambah `socket=<data>/mysql.sock` dan `pid-file` di ini supaya tidak jatuh ke `/tmp/mysql.sock` bawaan (bentrok dengan MySQL sistem).
- Shutdown: `mysqladmin --defaults-file=<cnf> shutdown` lewat TCP sama persis. Di Unix `SIGTERM` ke `mysqld` juga shutdown bersih (UNVERIFIED), jadi `Supervisor::drop` tidak lagi mematikan paksa.
- `lower_case_table_names`: bawaan Windows 1, macOS 2, Linux 0, dan hanya bisa diatur saat `--initialize`. Lihat (d).
- musl: tidak ada build resmi. Alpine hanya punya MariaDB (`mysql` = paket meta MariaDB 11.8.10) `[V11]`.

### 4. Composer, mkcert, Hurl, DBX

- **Composer** `[V21]`: `composer.phar` 3.820.169 byte, versi 2.11.3, sha256 di `composer.phar.sha256sum` (`04f8b003da4e3a2459056591fbfebd02b4dc3e5adeb158616b90cf55a65113ec`). Katalog saat ini `sha256: None`; bisa diisi dari file `.sha256sum`.
- **mkcert** `[V22]`: aset `mkcert-v1.4.4-linux-amd64` (4.788.866), `linux-arm64` (4.633.188), `darwin-amd64` (5.303.728), `darwin-arm64` (5.174.450). Rilis 2022, tanpa digest. Perlu `chmod +x`.
  - Linux: `truststore_linux.go` menulis ke store sistem lewat `commandWithSudo("tee", …)` dan `update-ca-certificates` / `update-ca-trust` / `trust extract-compat`; NSS (`~/.pki/nssdb`, dipakai Chrome/Chromium dan Firefox) lewat `certutil` tanpa root.
  - macOS: `truststore_darwin.go` memakai `commandWithSudo("security", "add-trusted-cert", "-d", "-k", "/Library/Keychains/System.keychain", …)`.
  - Dari GUI tanpa terminal `sudo` tidak bisa meminta password. Alur pengganti ada di (b).
- **Hurl** `[V23]`: `hurl-8.1.0-{x86_64,aarch64}-unknown-linux-gnu.tar.gz` (3.313.040 / 3.097.315), `hurl-8.1.0-{aarch64,x86_64}-apple-darwin.tar.gz` (2.874.067 / 3.155.228); digest sha256 tersedia di API GitHub (kode `github_latest` sudah membacanya). Isi: `hurl-{ver}-{target}/bin/hurl`, `bin/hurlfmt`, `man/`, `completions/`. Binary Linux butuh `libxml2.so.2` dan `libcurl.so.4` sistem. Distro yang sudah pindah ke soname libxml2 baru tidak punya `libxml2.so.2` (UNVERIFIED distro mana saja); tampilkan pesan jelas bila `hurl --version` gagal.
- **DBX** `[V24]`: v0.6.76 (28 Nov 2026).
  - Linux: `DBX_0.6.76_amd64.AppImage` (125.233.656), `DBX_0.6.76_arm64.AppImage` (121.719.304), `.deb` (±51 MB), `.rpm`. `.deb` butuh webkit2gtk sistem; AppImage membawa sendiri.
  - Tanpa FUSE: `./DBX.AppImage --appimage-extract` menghasilkan `squashfs-root/`, lalu jalankan `squashfs-root/AppRun` (UNVERIFIED untuk AppImage ini; mekanisme standar AppImage tipe 2). Alternatif saat jalan: env `APPIMAGE_EXTRACT_AND_RUN=1`.
  - macOS: `.dmg` (arm64 46.720.398, x64 51.908.482) dan `.app.tar.gz` (`darwin-aarch64` → `DBX_0.6.76-beta.20261128.1_arm64.app.tar.gz`, `darwin-x86_64` → `DBX_x64.app.tar.gz`, dari `latest.json`). Ekstrak `.app.tar.gz` dengan `tar`; `.dmg` dengan `hdiutil attach -nobrowse -readonly -mountpoint <dir>` lalu `cp -R` (tanpa admin, UNVERIFIED).
  - Data dir: README hanya mendokumentasikan `DBX_DATA_DIR` untuk portable Windows, `dbx-web`, dan MCP. Untuk build desktop Linux/macOS UNVERIFIED. Bila tidak dihormati, data jatuh ke direktori aplikasi Tauri bawaan dan koneksi tidak ikut pindah bersama data root glint.
  - Kredensial: build desktop memakai Keychain (macOS) / Secret Service (Linux) menurut README; di Linux tanpa keyring daemon perilakunya UNVERIFIED.

### 5. Mekanika platform

| Kebutuhan | Linux | macOS | Status |
|---|---|---|---|
| Edit hosts + elevasi | `/etc/hosts`. `pkexec <glint absolut> --apply-hosts <tmp>` (dialog polkit). Fallback: `sudo -A` bila `SUDO_ASKPASS` ada; kalau tidak, buka terminal dengan `sudo <glint> --apply-hosts <tmp>` | `/etc/hosts`. `osascript -e 'do shell script "<glint> --apply-hosts <tmp>" with administrator privileges'` (pakai `quoted form of` untuk path) | UNVERIFIED |
| Port < 1024 | Tidak boleh untuk user biasa. Bawaan glint 8080/8443 (`config.rs:39-40`), jadi tidak wajib. Opsi satu kali dengan root: `sysctl net.ipv4.ip_unprivileged_port_start=80` (+ file di `/etc/sysctl.d/`), atau `setcap cap_net_bind_service=+ep <httpd>` (tidak cocok untuk jalur loader musl: capability harus di loader) | Sejak 10.14 boleh, tapi setahu saya hanya bila bind ke semua interface (`Listen 80`), bukan `Listen 127.0.0.1:80` | UNVERIFIED |
| Terminal dengan PATH khusus | Urutan: `$TERMINAL`, `x-terminal-emulator`, `kgx`, `ptyxis`, `gnome-terminal`, `konsole`, `xfce4-terminal`, `alacritty`, `kitty`, `foot`, `xterm`. `gnome-terminal`/`kgx`/`ptyxis` adalah klien D-Bus: env dan cwd proses pemanggil **tidak** diteruskan. Tulis skrip `<root>/bin/glint-shell` (`export PATH=…; cd "$1"; exec "${SHELL:-/bin/sh}"`) dan jalankan `<term> -- <skrip> <cwd>` / `-e` | `open -a Terminal <cwd>` tidak meneruskan env (kode sekarang kehilangan PATH). Tulis `<root>/bin/glint-shell.command` (chmod +x) lalu `open -a Terminal <file>.command`; tidak memicu izin Automation. Alternatif: `osascript … tell application "Terminal" to do script …` (memicu izin) | UNVERIFIED |
| Dialog file/folder tanpa crate | `zenity --file-selection [--directory] --filename=<start>/` → `kdialog --getopenfilename <start>` / `--getexistingdirectory <start>`; exit 1 = batal. Tidak ada keduanya: kembalikan error, kolom teks manual tetap dipakai | `osascript -e 'POSIX path of (choose file with prompt "…")'`, `… (choose folder default location POSIX file "<start>")`; batal = exit 1 (`-128`) | UNVERIFIED |
| Kill pohon proses | Spawn dengan `CommandExt::process_group(0)` (std, sudah dipakai di `services.rs:191`), lalu `kill -TERM -- -<pid>`, tunggu, `kill -KILL -- -<pid>` | sama | VERIFIED pola sudah ada di repo (`services.rs:590-600`); perilaku UNVERIFIED |
| Proses masih hidup | `kill -0 <pid>` (exit 0 = hidup); nama: `ps -p <pid> -o comm=` | sama | UNVERIFIED |
| PATH pengguna | `~/.profile` (+ `~/.bash_profile` bila ada, karena bash login mengabaikan `~/.profile` kalau file itu ada), `~/.zprofile` bila ada, `~/.config/fish/conf.d/glint.fish` (`fish_add_path -g <dir>`). Berlaku setelah login ulang | `~/.zprofile` (buat bila belum ada; zsh adalah shell bawaan), `~/.profile`/`~/.bash_profile` bila ada, fish sama | UNVERIFIED |
| SHA256 | `sha256sum <file>` | `shasum -a 256 <file>`; fallback `openssl dgst -sha256` | UNVERIFIED (format keluaran: 64 hex di token pertama / terakhir) |
| Ekstraksi | `tar -xf` menangani `.tar.gz`, `.tar.xz` (butuh `xz` terpasang), `.apk`. GNU tar **tidak** membuka `.zip`: pakai `unzip`, fallback `bsdtar`/`python3 -m zipfile -e` | `tar` = bsdtar, menangani `.tar.gz`, `.tar.xz`, `.zip` | `.apk` dan `.tar.xz` VERIFIED dengan GNU tar 1.35 di Git Bash `[V13][V18]`; sisanya UNVERIFIED |
| Embed jendela DBX | Belum ada kode embed di repo saat ini (grep `SetParent`/`embed` kosong). eframe glint dibangun dengan fitur `x11` saja, tanpa `wayland` (`Cargo.toml`), jadi di sesi Wayland glint jalan lewat XWayland. `XReparentWindow` secara teknis mungkin bila DBX dipaksa `GDK_BACKEND=x11`, tapi butuh FFI Xlib mentah, pencarian window lewat `_NET_WM_PID`, dan `raw-window-handle` sebagai dependensi langsung (eframe tidak me-reekspornya `[V25]`). Rapuh (fokus keyboard, dekorasi GTK, HiDPI). Tidak direkomendasikan | Tidak mungkin: tidak ada reparent NSWindow lintas proses | Analisis, UNVERIFIED |

### 6. Kode yang masih khusus Windows

Lihat bagian (c). Daftar file:baris lengkap ada di sana.

---

## (b) Alur pasang dan jalan per OS

### Tata letak yang sama di semua OS

Tujuan: kode pemanggil cukup `dir.join(platform::exe("php"))`. Caranya, setiap installer di Unix menormalkan hasil ekstraksi ke tata letak relatif yang sama dengan Windows, memakai launcher `sh` satu baris bila perlu:

```
apps/php-8.4.23/php            (binary static, atau launcher loader musl)
apps/php-8.4.23/php-fpm        (idem)
apps/php-8.4.23/php.ini        (dari templat glint, atau dari paket Alpine)
apps/php-8.4.23/ext/*.so       (hanya jalur Alpine; kosong pada static)
apps/apache-2.4.71/bin/httpd   (launcher/symlink ke binary sistem atau Alpine)
apps/apache-2.4.71/modules     (symlink ke direktori modul yang benar)
apps/mysql-8.4.13.1/bin/{mysqld,mysql,mysqladmin,mysqldump}
apps/hurl-8.1.0/hurl           (symlink ke bin/hurl)
apps/mkcert/mkcert
apps/dbx-0.6.76/DBX            (launcher ke squashfs-root/AppRun atau DBX.app/Contents/MacOS/…)
```

Launcher memakai `exec`, jadi PID yang dicatat supervisor adalah PID proses sebenarnya.

### Linux

1. **Prasyarat yang diperiksa glint saat mulai** (tanpa memasang apa pun): `curl`, `tar`, `xz`, `sha256sum`; untuk MySQL: `libaio.so.1` (atau `.1t64`) dan `libnuma.so.1` lewat `ldconfig -p`; untuk Hurl: `libxml2.so.2`, `libcurl.so.4`; untuk dialog: `zenity` atau `kdialog`; untuk trust NSS: `certutil`. Yang kurang ditampilkan sebagai satu perintah siap salin.
2. **PHP tahap 1 (static-php)**: unduh `…/bulk/php-{ver}-fpm-linux-{arch}.tar.gz` dan `…-cli-…`; `tar -xf` masing-masing ke `apps/php-{ver}/`; `chmod 755`; tulis `php.ini` dari templat tertanam; tulis `conf/php/{ver}/php-fpm.conf`:
   ```ini
   [global]
   daemonize = no
   error_log = <logs>/php-{ver}-fpm.log
   pid = <run>/php-{ver}-fpm.pid
   [www]
   listen = 127.0.0.1:{port}
   pm = static
   pm.max_children = 4
   clear_env = no
   catch_workers_output = yes
   ```
   Jalankan: `apps/php-{ver}/php-fpm -F -y <fpm.conf> -c apps/php-{ver}/php.ini`. Satu proses master per versi, bukan empat php-cgi.
3. **PHP tahap 2 (Alpine)**: baca `APKINDEX.tar.gz` (`main` + `community`) dari rilis yang memuat versi itu, hitung closure dependensi (`D:` dan `p:`), unduh semua `.apk` (curl mendukung banyak URL sekali panggil), `tar -xzf` ke `apps/php-{ver}/rootfs/`, tulis launcher `php`, `php-cgi`, `php-fpm`, salin `rootfs/etc/php{NN}/php.ini`, set `extension_dir` absolut ke `rootfs/usr/lib/php{NN}/modules`, tulis baris `extension=` dari daftar modul. On/off ekstensi = baris `extension=`/`;extension=` yang sama seperti Windows.
4. **Apache**:
   - Cari `apache2`/`httpd` di `/usr/sbin`, `/usr/bin`, `PATH`. Bila ada: buat `apps/apache-{ver}/bin/httpd` (symlink) dan `modules` → `/usr/lib/apache2/modules` (Debian) atau `/usr/lib64/httpd/modules` (Fedora) (path Fedora UNVERIFIED). Versi dari `httpd -v`.
   - Bila tidak ada dan spike lolos: paket Alpine ke `apps/apache-{ver}/rootfs/`, launcher loader musl, `modules` → `rootfs/usr/lib/apache2`.
   - Config: lihat "Perbedaan httpd.conf" di bawah.
   - Jalankan: `bin/httpd -d <conf/apache> -f <conf/apache/httpd.conf> -DFOREGROUND`. Tanpa `-DFOREGROUND` httpd Unix menjadi daemon dan lepas dari supervisor.
5. **MySQL**: unduh tarball, `tar -xf`, perbaiki `libaio.so.1` bila hanya ada `.1t64`, `mysqld --defaults-file=<ini> --initialize-insecure --console`, lalu jalan seperti Windows. Ini ditambah `socket=` dan `pid-file=`.
6. **Composer, mkcert, Hurl**: unduh; mkcert `chmod +x`; Hurl diekstrak lalu symlink `hurl` → `bin/hurl`.
7. **DBX**: unduh AppImage, `chmod +x`, `--appimage-extract` di `apps/dbx-{ver}/`, launcher `DBX` → `squashfs-root/AppRun`.
8. **Hosts**: tulis tmp, `pkexec <glint> --apply-hosts <tmp>`. Bila glint sendiri dikemas AppImage, path `current_exe` ada di mount FUSE yang tidak terbaca root; pakai salinan binary atau `$APPIMAGE` (UNVERIFIED).
9. **SSL**: `CAROOT=<certs/ca> TRUST_STORES=nss mkcert -install` sebagai user (butuh `certutil`); cukup untuk Chrome/Chromium/Firefox. Store sistem (curl, php, wget) opsional: `pkexec env CAROOT=<…> TRUST_STORES=system <mkcert> -install` (UNVERIFIED). Cek "terpercaya": file `/usr/local/share/ca-certificates/mkcert_*.crt` atau `/etc/pki/ca-trust/source/anchors/mkcert_*.pem` ada, atau `certutil -d sql:$HOME/.pki/nssdb -L` memuat nama CA.

### macOS

1. **Prasyarat**: `curl`, `tar`, `shasum`, `osascript`, `hdiutil`, `security` adalah bawaan sistem (UNVERIFIED untuk versi macOS pengguna).
2. **PHP**: sama dengan Linux tahap 1, URL `macos-{aarch64|x86_64}`. File yang diunduh `curl` tidak diberi atribut karantina, jadi Gatekeeper tidak memblokir (UNVERIFIED). Binary arm64 sudah bertanda tangan `[V5]`.
3. **Apache**: `/usr/sbin/httpd`, `modules` → `/usr/libexec/apache2`. Fallback Homebrew: `$(brew --prefix)/opt/httpd/bin/httpd`, modul di `$(brew --prefix)/opt/httpd/lib/httpd/modules` (UNVERIFIED).
4. **MySQL**: tarball arm64 (atau 8.4.11 untuk Intel), sisanya sama.
5. **DBX**: `.app.tar.gz` → `apps/dbx-{ver}/DBX.app`; launcher memanggil `DBX.app/Contents/MacOS/<nama binary>`; nama binary dibaca dari `Info.plist` (`CFBundleExecutable`) (UNVERIFIED).
6. **Hosts**: `osascript … with administrator privileges`.
7. **SSL**: jangan panggil `mkcert -install` langsung (ia memanggil `sudo`). Pilihan:
   - `security add-trusted-cert -r trustRoot -k ~/Library/Keychains/login.keychain-db <certs/ca/rootCA.pem>`: trust tingkat user, macOS menampilkan dialog otorisasi sendiri (UNVERIFIED).
   - atau `osascript -e 'do shell script "CAROOT=… <mkcert> -install" with administrator privileges'`: mkcert jalan sebagai root sehingga tidak memanggil `sudo` (UNVERIFIED).
   - Cek "terpercaya": `security verify-cert -c <rootCA.pem>` exit 0 (UNVERIFIED).
8. **Port**: bawaan 8080/8443 aman. Bila pengguna memilih 80/443, `Listen` harus tanpa alamat (lihat tabel 5).

### Perbedaan httpd.conf (Unix terhadap Windows)

`apache.rs` sekarang menulis `LoadModule x_module "modules/mod_x.so"` relatif terhadap `ServerRoot` instalasi Apache. Di Unix:

- `ServerRoot` = `conf/apache` milik glint (binary sistem tidak punya root yang bisa ditulisi). Path modul jadi absolut: `LoadModule x_module "<modules_dir>/mod_x.so"`.
- Bungkus tiap `LoadModule` dengan `<IfModule !x_module>`. Di Debian `log_config` dan `unixd` built-in `[V14]`; memuatnya lagi menghasilkan galat. Di Alpine semuanya shared `[V13]`.
- Tambahan wajib Unix: satu MPM (`mpm_event`, fallback `mpm_prefork`), `unixd`, lalu:
  ```apache
  PidFile "<run>/httpd.pid"
  DefaultRuntimeDir "<run>"
  Mutex default:<run>
  ```
  Tanpa ini httpd mencoba menulis ke `/run/apache2` atau `/var/run` `[V13][V14]` dan gagal sebagai user.
- `TypesConfig`: Windows memakai `conf/mime.types` relatif ServerRoot bawaan. Di Unix tunjuk absolut (`/etc/mime.types`, `/etc/apache2/mime.types`, `/private/etc/apache2/mime.types`, atau `rootfs/etc/apache2/mime.types`) atau bawa salinan kecil sendiri.
- Handler PHP untuk FPM (lebih sederhana daripada blok GENERIC php-cgi sekarang):
  ```apache
  <FilesMatch \.php$>
      SetHandler "proxy:fcgi://127.0.0.1:{port}"
  </FilesMatch>
  ```
  Balancer tidak diperlukan karena FPM mengelola worker sendiri. Blok `ProxyFCGIBackendType GENERIC` + regex `SCRIPT_FILENAME` (`apache.rs:66-77`) hanya untuk php-cgi dan path `C:/`.
- `Listen 127.0.0.1:{port}` tetap; kecuali macOS dengan port < 1024.

---

## (c) Perubahan kode per file

Abstraksi terkecil, semuanya di `src/ui/env/platform.rs` kecuali disebut lain. Tanpa crate baru.

```rust
pub fn exe(name: &str) -> String            // name + std::env::consts::EXE_SUFFIX
pub fn target() -> (&'static str, &'static str) // (OS, ARCH) dari std::env::consts
pub fn spawn_prep(cmd: &mut Command)        // Windows: CREATE_NO_WINDOW; Unix: process_group(0)
pub fn kill_tree(pid: u32, force: bool)     // Windows: taskkill /T [/F]; Unix: kill -TERM|-KILL -- -pid
pub fn process_alive(pid: u32) -> bool      // Windows: tasklist; Unix: kill -0
pub fn process_name(pid: u32) -> Option<String> // Windows: tasklist CSV; Unix: ps -p pid -o comm=
pub fn sha256(file: &Path) -> Result<String, String> // certutil | sha256sum | shasum -a 256
pub fn extract(file: &Path, dest: &Path) -> Result<(), String> // tar -xf; .zip di Linux: unzip
pub fn make_executable(path: &Path)         // Unix: chmod 755; Windows: no-op
pub fn hosts_path() -> Result<PathBuf, String>
pub fn run_elevated(exe: &Path, args: &[&OsStr]) -> Result<i32, String> // RunAs | pkexec | osascript
pub fn open_terminal(cwd: &Path, extra_path: &[PathBuf]) -> Result<(), String>
pub fn ca_trusted(pem: &Path) -> bool
pub fn trust_ca(mkcert: &Path, caroot: &Path) -> Result<(), String>
```

Katalog: `Release` mendapat `parts: Vec<Part { url, file, sha256 }>` (PHP static = 2 bagian, Alpine = N bagian) dan `builtin()` menjadi tabel per `(os, arch)`.

| File:baris | Sekarang (khusus Windows) | Pengganti |
|---|---|---|
| `src/ui/env/platform.rs:30-43` | `run_hidden`: `CREATE_NO_WINDOW`, no-op di Unix | ganti nama/perluas jadi `spawn_prep`: di Unix `process_group(0)` supaya `kill_tree` bisa mematikan grup |
| `src/ui/env/platform.rs:45-64` | `pick_file`/`pick_folder`: skrip PowerShell WinForms | Linux `zenity` → `kdialog`; macOS `osascript choose file/folder`; filter ekstensi tambah `.tar.gz`, `.tar.xz`, `.AppImage`, `.dmg` |
| `src/ui/env/platform.rs:66-86` | `dialog`: non-Windows mengembalikan `Err("unsupported on this platform")` | implementasi per OS di atas; `Ok(None)` saat exit 1 |
| `src/ui/env/procs.rs:124-125` | `run_hidden(&mut cmd)` sebelum spawn | `platform::spawn_prep` |
| `src/ui/env/procs.rs:340-350` | `kill`: `taskkill /PID /T /F` **tanpa `cfg`**, di Unix gagal diam-diam sehingga tidak ada proses yang berhenti | `platform::kill_tree(pid, force)` |
| `src/ui/env/procs.rs:352-368` | `process_alive`: `tasklist`; non-Windows selalu `false` (adopsi pid setelah restart glint tidak pernah jalan) | `platform::process_alive` |
| `src/ui/env/procs.rs:150-181` | `stop(None)` langsung kill paksa | Unix: `kill_tree(pid, false)` (SIGTERM), tunggu `timeout`, baru `kill_tree(pid, true)`. Apache dan mysqld berhenti bersih dengan SIGTERM |
| `src/ui/env/procs.rs:380` (test) | `Command::new("cmd")` | `cfg(windows)` atau `sh -c` |
| `src/ui/env/hosts.rs:141-150` | `hosts_path`: `%SystemRoot%\System32\drivers\etc\hosts` | `platform::hosts_path()`: Unix `/etc/hosts` |
| `src/ui/env/hosts.rs:174-192` | `apply_inner`: tulis `hosts.glint.tmp` lalu `rename` menimpa | Unix: tulis di tempat (truncate + write) setelah backup. `rename` mengganti inode: hilang konteks SELinux, dan gagal bila `/etc/hosts` adalah bind mount/symlink |
| `src/ui/env/hosts.rs:194-229` | `ps_quote`, `apply_elevated`: `powershell Start-Process -Verb RunAs`; pesan "could not find glint.exe" (206) | `platform::run_elevated(exe, ["--apply-hosts", tmp])` |
| `src/ui/env/fetch.rs:36-41` | fallback `windows.php.net/.../archives/` | biarkan (tidak berbahaya); tambah loop unduh untuk `parts` |
| `src/ui/env/fetch.rs:109-113` | hanya `.zip` yang diekstrak, selain itu disalin | ekstrak juga `.tar.gz`, `.tgz`, `.tar.xz`, `.apk`; `.AppImage` → salin + chmod + `--appimage-extract` |
| `src/ui/env/fetch.rs:122-160` | `extract` memanggil `tar -xf` (di Linux tidak membuka `.zip`) | `platform::extract` |
| `src/ui/env/fetch.rs:166-173` | `composer.bat`, `mkcert.exe` | `composer.bat` hanya `cfg(windows)`; `platform::exe("mkcert")` + `make_executable` |
| `src/ui/env/fetch.rs:187-222` | `file_sha256` lewat `certutil`, `sha_from_certutil` | `platform::sha256`; parser digeneralkan: token 64-hex pertama di baris mana pun (cocok untuk certutil, `sha256sum`, `shasum`, `openssl dgst`) |
| `src/ui/env/fetch.rs:233-237` | `single_top_dir` mengenali akar lewat `.exe/.dll/.phar` | tambah: file tanpa ekstensi yang executable (`php-fpm`, `php`) berarti akar |
| `src/ui/env/fetch.rs:244-248` | penanda terpasang `mkcert.exe` | `platform::exe("mkcert")` |
| `src/ui/env/fetch.rs:323-362` (test) | `php.exe`, `httpd.exe`, `mysqld.exe`, `composer.bat`, `DBX.exe`, `hurl.exe` | `cfg(windows)` atau `platform::exe` |
| `src/ui/env/catalog.rs:16-80` | `builtin()`: hanya aset Windows | tabel per `(os, arch)` sesuai tabel (a) |
| `src/ui/env/catalog.rs:84-117` | `github_latest`: `DBX_{v}_x64-portable.zip`, `hurl-{v}-x86_64-pc-windows-msvc.zip` | nama aset per target; DBX macOS ambil dari `latest.json` |
| `src/ui/env/catalog.rs:120-152` | `guess_file`: hanya `.zip` dan `.exe` (139-142) | terima `.tar.gz`, `.tar.xz`, `.AppImage`, nama `mkcert-v…-{os}-{arch}` |
| `src/ui/env/catalog.rs:161-205` | `php_from_releases_json`: format `windows.php.net` (`nts-vs18-x64` …) | khusus Windows; tambah `php_from_static_index` untuk `https://dl.static-php.dev/static-php-cli/bulk/?format=json` (array `{name,size,last_modified,is_dir}` `[V1]`) dan, tahap 2, `php_from_apkindex` |
| `src/ui/env/mod.rs:249-255` | `active_exe`: `php.exe`, `bin\httpd.exe`, `bin\mysql.exe`, `mkcert.exe`, `DBX.exe`, `hurl.exe` | `platform::exe(...)` |
| `src/ui/env/mod.rs:283-296` | `launch_dbx`: spawn langsung + `DBX_DATA_DIR` | tetap; di Linux tambah `GDK_BACKEND`/`APPIMAGE_EXTRACT_AND_RUN` bila perlu |
| `src/ui/env/mod.rs:343` | `mkcert.exe` | `platform::exe("mkcert")` |
| `src/ui/env/mod.rs:1593`, `1654` | `bin\httpd.exe` | `platform::exe("httpd")`; argumen tambah `-d <ServerRoot>` dan `-DFOREGROUND` di Unix |
| `src/ui/env/mod.rs:1657-1712` | pool `php-cgi.exe -b 127.0.0.1:{port}` (1674, 1675, 1704), N proses per versi | Unix: satu `php-fpm -F -y … -c …` per versi; `procs::Svc` tambah varian `PhpFpm { ver }` atau pakai `PhpCgi { i: 0 }` |
| `src/ui/env/mod.rs:781` | komentar `<root>\bin\*.cmd` | kosmetik |
| `src/ui/env/mod.rs:2038-2058` | daftar ekstensi disaring dengan `ext\php_{name}.dll` (2048) | `phpini::ext_file(name)`; build static: tampilkan hasil `php -m` hanya-baca |
| `src/ui/env/mod.rs:2133-2258` (test) | `hurl.exe`, `*.cmd`, `Command::new("cmd")`, `mysql.exe` | `cfg(windows)` |
| `src/ui/env/mysql.rs:27-32` | `my_ini`: datadir, port, bind, mysqlx | Unix tambah `socket=`, `pid-file=`, dan (keputusan (d)) `lower_case_table_names` |
| `src/ui/env/mysql.rs:51`, `64`, `104`, `128` | `mysqld.exe`, `mysql.exe`, `mysqladmin.exe` | `platform::exe(...)` |
| `src/ui/env/apache.rs:11-13` | `module()`: path relatif `modules/mod_x.so` | terima `modules_dir`, bungkus `<IfModule !x_module>` |
| `src/ui/env/apache.rs:15-64` | `httpd_conf` | Unix: MPM, `unixd`, `PidFile`, `DefaultRuntimeDir`, `Mutex`, `TypesConfig` |
| `src/ui/env/apache.rs:66-90` | `php_block` (GENERIC + regex) dan `balancer_block` | Unix + FPM: `SetHandler "proxy:fcgi://127.0.0.1:{port}"` |
| `src/ui/env/phpini.rs:18-38` | `prepare`: butuh `php.ini-development`, `extension_dir = "ext"`, cek `ext\php_{name}.dll` (28-32) | static: templat tertanam, tanpa baris `extension=`; Alpine: `extension_dir` absolut, cek `{name}.so` |
| `src/ui/env/phpini.rs:63-69` | `parse_extension` membuang `.dll` dan `php_` | buang juga `.so` |
| `src/ui/env/ssl.rs:42-60` | `trusted`: PowerShell X509Store `CurrentUser\Root`; non-Windows selalu `false` (62-65) | `platform::ca_trusted` |
| `src/ui/env/ssl.rs:68-70` | `install_ca`: `mkcert -install` | `platform::trust_ca` (lihat (b)) |
| `src/ui/env/shims.rs:180-222` | `user_path` non-Windows: `~/.profile` + `~/.zprofile` bila ada; `read()` hanya membaca file pertama | tambah `~/.bash_profile` bila ada, buat `~/.zprofile` di macOS, `~/.config/fish/conf.d/glint.fish`; `read()` memeriksa semua file |
| `src/ui/env/shims.rs:21`, `49-52`, `63` | sudah bercabang `windows` | tidak berubah; launcher `sh` sudah benar |
| `src/ui/env/shims.rs:239-246`, `260-269` (test) | path `C:\…` | sebagian sudah `cfg(windows)`; sisanya parametris, cukup dicek |
| `src/ui/env/import/db.rs:181-195` | `mysqld_alive`: `tasklist`; non-Windows selalu `false` (datadir yang sedang dipakai dianggap bebas) | `platform::process_name(pid)` berisi `mysqld` |
| `src/ui/env/import/db.rs:284-312` | mysqld sementara: `--enable-named-pipe`, `--socket=<nama pipe>`, klien `--protocol=PIPE` | Unix: `--socket=<path pendek di runtime dir>`, klien `--protocol=SOCKET --socket=<path>`; hapus `--enable-named-pipe` `[V19]` |
| `src/ui/env/import/flyenv.rs:16`, `25` | mencari `php.exe`, `bin\mysqld.exe` | tata letak FlyEnv Windows; lihat (d) |
| `src/ui/env/import/laragon.rs:9`, `12`, `37` | `laragon.exe`, `php.exe`, `mysqld.exe` | Laragon hanya ada di Windows; sembunyikan di OS lain |
| `src/ui/env/import/mod.rs:44` | `php_{name}.dll` | `phpini::ext_file` |
| `src/ui/env/paths.rs:111-117` (test) | `EnvPaths::new("D:\\g")`, `ends_with("apps\\php-8.3.32")` | bangun path harapan dengan `Path::join` |
| `src/ui.rs:1300-1338` | `spawn_terminal`: macOS `open -a Terminal <cwd>` (env PATH tidak sampai); Linux daftar 5 terminal dengan env/cwd proses (tidak sampai ke `gnome-terminal`) | `platform::open_terminal` dengan skrip `glint-shell` / `.command` |
| `src/ui.rs:1267-1290` | `launch_dbx`: sudah bercabang `unix` | tidak berubah |
| `src/ui.rs:502-522` | `open_path`: sudah per OS (`cmd /C start`, `open`, `xdg-open`) | tidak berubah |
| `src/ui/services.rs:185-199`, `590-612` | sudah per OS (`sh -c` + `process_group(0)`, `kill -TERM -- -pid`) | tidak berubah; bisa dialihkan ke `platform::kill_tree` |
| `src/ui/config.rs:175-230`, `src/ui/ai.rs:361-381`, `src/main.rs` | sudah per OS | tidak berubah |

Catatan: `apache.rs:8` (`q()`), `mysql.rs:9` (`slashes()`), `mysql.rs:72` (`sql_quote`), `import/db.rs:160` mengganti `\` menjadi `/` atau meng-escape-nya. Di Unix ini tidak berpengaruh kecuali nama file memang berisi `\`; tidak perlu diubah.

---

## (d) Yang tidak bisa disetarakan, dan fallback-nya

| Fitur Windows | Linux | macOS | Fallback |
|---|---|---|---|
| PHP 7.4 | Hanya lewat jalur Alpine (7.4.33, v3.15) | Tidak ada binary portabel | macOS: "Tambah PHP yang sudah ada" menunjuk `php-fpm` dari Homebrew `shivammathur/php/php@7.4` (hanya arm64) |
| On/off ekstensi dan ekstensi PECL tambahan | static-php: tidak bisa. Alpine: bisa | Tidak bisa | Tampilkan daftar `php -m` hanya-baca; jelaskan bahwa ekstensi tertanam |
| xdebug | static-php: tidak ada. Alpine: `php{NN}-pecl-xdebug` | Tidak ada | macOS: PHP Homebrew + `pecl install xdebug` di luar glint |
| `pdo_sqlite` | `bulk` tidak punya; Alpine punya | `bulk` tidak punya | Bangun PHP static sendiri dengan `spc` di CI proyek dan host di rilis glint (bisa memilih ekstensi, versi patch terbaru, mungkin `--build-cgi`) (UNVERIFIED) |
| Patch PHP terbaru | static-php tertinggal (8.4.23 vs 8.4.28); Alpine v3.24 mutakhir | tertinggal | sama dengan baris di atas |
| Apache yang diunduh dan dikelola sendiri | Hanya lewat jalur Alpine; kalau tidak, binary sistem | Binary sistem Apple atau Homebrew | Versi Apache mengikuti OS; glint hanya mengelola config dan proses |
| MySQL 8.4 terbaru di Intel Mac | n/a | Berhenti di 8.4.11 | Tetap 8.4.11, atau Homebrew `mysql@8.4` (bottle hanya arm64 `[V9]`), atau terima tidak ada pembaruan |
| MySQL minimal di Linux aarch64 | Unduhan 824 MB | n/a | Terima ukuran, atau MySQL dari paket distro |
| MySQL di distro musl (Alpine) | Tidak ada build resmi | n/a | MariaDB dari distro; bukan 8.4 |
| `lower_case_table_names` sama dengan Windows | Bawaan Linux 0 (peka huruf besar/kecil), Windows 1 | Bawaan 2 | Keputusan pengguna saat init. Usul: set `lower_case_table_names=1` di Linux agar database hasil impor dari Windows berperilaku sama; catat bahwa server produksi Linux umumnya 0. Tidak bisa diubah setelah init |
| Named pipe untuk impor | Socket Unix | Socket Unix | Setara secara fungsi |
| Trust CA tanpa prompt admin (Windows: store `CurrentUser`) | NSS user tanpa root (butuh `certutil`); store sistem butuh root | Login keychain dengan dialog otorisasi macOS | CLI (`curl`, `php`) di Linux tetap tidak percaya tanpa langkah root |
| Port 80/443 | Butuh langkah root satu kali | Mungkin tanpa root tapi tidak bisa bind hanya ke 127.0.0.1 | Bawaan 8080/8443 |
| Dialog file/folder selalu ada | Butuh `zenity` atau `kdialog` | selalu ada | Kolom teks manual |
| PATH pengguna berlaku segera di terminal baru (Windows: `WM_SETTINGCHANGE`) | Baru setelah login ulang / shell login baru | Terminal baru (login shell) langsung | Tombol "Terminal" glint sudah menyetel PATH sendiri |
| Impor dari Laragon | Laragon hanya Windows | sama | Sembunyikan |
| Impor dari FlyEnv | Tata letak data FlyEnv Linux/macOS belum dipetakan (UNVERIFIED) | sama | Tahap berikutnya; hanya impor database lewat koneksi yang sedang jalan |
| DBX portable dengan data dir di samping binary | `DBX_DATA_DIR` UNVERIFIED | UNVERIFIED | Bila tidak dihormati: biarkan direktori bawaan Tauri dan tampilkan lokasinya |
| Embed jendela DBX | Hanya mungkin di X11/XWayland, rapuh | Tidak mungkin | Jendela terpisah di semua OS non-Windows |
| sha256 dari penyedia untuk tiap unduhan | static-php, mkcert, paket Alpine, MySQL: tidak ada sha256 yang mudah dipakai | sama | HTTPS saja (sama dengan entri `sha256: None` yang sudah ada), atau sematkan hash di katalog bawaan |
| Hurl tanpa dependensi sistem | Butuh `libxml2.so.2`, `libcurl.so.4` | UNVERIFIED | Pesan yang menyebut paket yang kurang |

---

## (e) Yang hanya bisa dicek-kompilasi dari Windows, dan cara mengujinya

### e.1 Dari mesin Windows

- Yang bisa: test unit murni yang sudah ada (pembentuk config, parser, `shim_files(…, false)`), ditambah test baru untuk pembentuk `httpd.conf` Unix, `php-fpm.conf`, parser indeks static-php dan `APKINDEX`, parser keluaran `sha256sum`/`shasum`.
- `cargo check --target x86_64-unknown-linux-gnu` dan `--target aarch64-apple-darwin` (setelah `rustup target add`) hanya memeriksa tipe pada cabang `cfg` itu. Apakah build script dependensi eframe lolos tanpa sysroot target: UNVERIFIED (tidak dijalankan; agen lain sedang mengompilasi).
- Yang tidak bisa: menjalankan binary apa pun, elevasi, dialog, sinyal proses, socket Unix, trust store.
- Tanpa Mac: satu-satunya uji nyata adalah CI (mis. runner `macos-latest` arm64 dan runner Intel) yang menjalankan `cargo test` dan skrip smoke di e.3. Butuh izin commit/push dari pengguna.

### e.2 Spike di mesin Linux pengguna (±10 menit, tanpa root, tidak menyentuh sistem)

Jalankan sebelum memutuskan jalur Alpine. Semua di direktori sementara.

```sh
set -e; W=$(mktemp -d); cd "$W"; ARCH=$(uname -m)
A=https://dl-cdn.alpinelinux.org/alpine/v3.24
for r in main community; do curl -fsSL "$A/$r/$ARCH/APKINDEX.tar.gz" | tar -xzO APKINDEX > $r.idx 2>/dev/null; done
ver(){ awk -v p="$1" -v RS= -F'\n' '{n="";v="";for(i=1;i<=NF;i++){if($i~/^P:/)n=substr($i,3);if($i~/^V:/)v=substr($i,3)} if(n==p)print v}' "$2"; }
get(){ curl -fsSLO "$A/$1/$ARCH/$2-$(ver $2 $1.idx).apk"; }
mkdir r
for p in musl apache2 apache2-proxy apr apr-util pcre2 libexpat libuuid zlib libcrypto3 libssl3 libxml2 xz-libs libedit ncurses-libs libncursesw ncurses-terminfo-base argon2-libs; do get main $p || echo "lewati $p"; done
for p in php84 php84-common php84-cgi php84-fpm php84-pdo php84-pdo_mysql php84-mysqlnd php84-openssl; do get community $p || echo "lewati $p"; done
for f in *.apk; do tar -xzf "$f" -C r 2>/dev/null || true; done
LD="r/lib/ld-musl-$ARCH.so.1"; LP="r/lib:r/usr/lib"
"$LD" --library-path "$LP" r/usr/sbin/httpd -v
"$LD" --library-path "$LP" r/usr/sbin/httpd -l
PHP_INI_SCAN_DIR= "$LD" --library-path "$LP" r/usr/bin/php84 -n -d extension_dir="$PWD/r/usr/lib/php84/modules" -d extension=pdo -d extension=mysqlnd -d extension=pdo_mysql -m
"$LD" --library-path "$LP" r/usr/sbin/php-fpm84 -v
```

Potongan `ver()` sudah dicoba terhadap indeks v3.24 di Git Bash `[V12]`; daftar paket dependensi di atas adalah perkiraan closure minimal dan mungkin kurang satu-dua library (galat `Error loading shared library …` menunjukkan namanya). Lolos bila: `httpd -v` mencetak 2.4.71, `php84 -m` memuat `pdo_mysql`, `php-fpm84 -v` jalan. Lanjutan: jalankan httpd dengan config minimal + `SetHandler proxy:fcgi` ke php-fpm, lalu `curl` sebuah `index.php` dengan `.htaccess` berisi `RewriteRule`.

Uji `--argv0` (penting untuk Composer, yang memanggil ulang `PHP_BINARY`):

```sh
printf '#!/bin/sh\nexec "%s" --library-path "%s" --argv0 "$0" "%s" "$@"\n' "$PWD/$LD" "$PWD/r/lib:$PWD/r/usr/lib" "$PWD/r/usr/bin/php84" > php && chmod +x php
./php -n -r 'echo PHP_BINARY, "\n";'      # harus mencetak path launcher ./php, bukan r/usr/bin/php84
```

### e.3 Daftar uji per fitur

| # | Uji | Linux | macOS |
|---|---|---|---|
| 1 | static-php jalan | `curl -fLO https://dl.static-php.dev/static-php-cli/bulk/php-8.4.23-fpm-linux-$(uname -m).tar.gz && tar -xf php-*.tar.gz && ./php-fpm -v && ./php-fpm -m` | sama dengan `macos-aarch64`/`macos-x86_64` |
| 2 | php-fpm sebagai user | `./php-fpm -F -y fpm.conf -c php.ini` dengan conf di (b); `ss -ltnp \| grep 9100` | `lsof -iTCP:9100 -sTCP:LISTEN` |
| 3 | Apache sistem sebagai user | `/usr/sbin/apache2 -v` atau `httpd -v`; `httpd -l` (modul built-in); jalankan dengan conf glint `-d <dir> -f <conf> -DFOREGROUND` di port 8080 | `/usr/sbin/httpd -v`; `ls /usr/libexec/apache2/mod_proxy_fcgi.so /usr/libexec/apache2/mod_ssl.so`; jalankan sama |
| 4 | `.htaccess` + PHP | `curl -H 'Host: x.test' http://127.0.0.1:8080/rute-rewrite` | sama |
| 5 | MySQL | `ldconfig -p \| grep -E 'libaio\|libnuma'`; `bin/mysqld --defaults-file=my.ini --initialize-insecure --console`; start; `bin/mysqladmin … shutdown` | init/start/stop yang sama |
| 6 | Impor lewat socket | `mysqld --no-defaults --datadir=… --skip-grant-tables --skip-networking --socket=$XDG_RUNTIME_DIR/g.sock --console` + `mysql --protocol=SOCKET --socket=…` | sama dengan `$TMPDIR` |
| 7 | Kill grup | start stack, `kill -TERM -- -<pid>`, `pgrep -f php-fpm` harus kosong | sama |
| 8 | Hosts | `pkexec $(realpath glint) --apply-hosts /tmp/x.txt`; cek `/etc/hosts`, izin 0644 | `osascript -e 'do shell script "…" with administrator privileges'` |
| 9 | mkcert | `TRUST_STORES=nss CAROOT=… ./mkcert -install`; buka situs https di Chrome | `security add-trusted-cert -r trustRoot -k ~/Library/Keychains/login.keychain-db rootCA.pem`; `security verify-cert -c rootCA.pem` |
| 10 | Dialog | `zenity --file-selection --directory; echo $?` | `osascript -e 'POSIX path of (choose folder)'; echo $?` |
| 11 | Terminal + PATH | tombol Terminal lalu `which php` di GNOME Terminal dan Konsole | `open -a Terminal glint-shell.command` lalu `which php` |
| 12 | Hurl | `./bin/hurl --version` | sama |
| 13 | DBX | `./DBX_*.AppImage --appimage-extract && DBX_DATA_DIR=$PWD/d squashfs-root/AppRun`; cek `d/dbx.db` muncul | `tar -xf *.app.tar.gz && DBX_DATA_DIR=$PWD/d DBX.app/Contents/MacOS/*`; cek `d/dbx.db` |
| 14 | Port rendah | n/a (bawaan 8080) | `Listen 127.0.0.1:80` vs `Listen 80` sebagai user |
| 15 | PATH pengguna | tambah, login ulang, `echo $PATH` di bash/zsh/fish | Terminal baru, `echo $PATH` |

---

## Lampiran A: bukti verifikasi (2026-12-01)

Semua perintah dijalankan dari Git Bash di Windows; keluaran diringkas.

- **[V1]** `curl -sL "https://dl.static-php.dev/static-php-cli/{common,bulk,minimal,gnu-bulk}/?format=json"` → array JSON. Varian per direktori: `php-{ver}-{cli,fpm,micro}-{linux,macos}-{x86_64,aarch64}.tar.gz`; `gnu-bulk` hanya Linux. Patch terbaru: 8.0.30 (2024-11-01), 8.1.34 (2026-03), 8.2.32, 8.3.32, 8.4.23, 8.5.8 (semua 2026-07-07). `curl -sIL` (302 → 302 → 200) `Content-Length`: `bulk/php-8.4.23-fpm-linux-x86_64` 31.051.105; `…-linux-aarch64` 31.522.690; `…-macos-aarch64` 36.200.205; `…-macos-x86_64` 37.169.118; `bulk/php-8.4.23-cli-macos-aarch64` 36.179.860; `gnu-bulk/php-8.4.23-cli-linux-x86_64` 40.839.997.
- **[V2]** `curl -sL …/bulk/build-extensions.json`, `…/common/build-extensions.json`, `…/bulk/README.txt` → daftar ekstensi seperti di bagian 1; perintah build `bin/spc build --build-cli --build-micro --build-fpm … --with-upx-pack`. `bulk` tidak memuat `pdo_sqlite`/`pdo_pgsql`; `common` tidak memuat `intl`/`mysqli`/`sodium`/`opcache`.
- **[V3]** Unduh `bulk/php-8.4.23-fpm-linux-x86_64.tar.gz` (sha256 `40e341db82e5e90450122462aa6038fe653b63da951c1da1f10b15d0da4a26a0`); `tar -tzf` → satu file `php-fpm`; `file php-fpm` → `ELF 64-bit LSB executable, x86-64, statically linked, no section header`.
- **[V4]** Unduh `gnu-bulk/php-8.4.23-fpm-linux-x86_64.tar.gz`; `file` → `dynamically linked, interpreter /lib64/ld-linux-x86-64.so.2`; DT_NEEDED (parser ELF Python): `librt.so.1 libresolv.so.2 libutil.so.1 libpthread.so.0 libdl.so.2 libm.so.6 libcrypt.so.1 libstdc++.so.6 libgcc_s.so.1 libc.so.6`; simbol versi tertinggi `GLIBC_2.17`; string configure memuat `'--disable-shared' '--enable-static' '--disable-all' '--enable-cli' '--enable-fpm' '--disable-cgi' '--with-config-file-path=/usr/local/etc/php' … 'PHP_BUILD_PROVIDER=static-php-cli 2.8.6'`.
- **[V5]** Unduh `bulk/php-8.4.23-fpm-macos-aarch64.tar.gz`; `file` → `Mach-O 64-bit arm64 executable`; load command: dylib hanya `/usr/lib/libc++.1.dylib`, `libSystem.B.dylib`, `libresolv.9.dylib`, dan framework sistem (CoreServices, CoreFoundation, Kerberos, SystemConfiguration); `LC_CODE_SIGNATURE` ada; `LC_BUILD_VERSION` minos 12.0.
- **[V6]** `curl -s -X POST -H 'Content-Type: application/json' -d '{"app":"php","os":"linux","arch":"x86"}' https://api.one-env.com/api/version/fetch` → 6 item, URL `https://dl.static-php.dev/static-php-cli/bulk/php-8.5.8-fpm-linux-x86_64.tar.gz` dst. `app=apache` untuk `linux` dan `mac` → 0 item. `app=mysql,os=linux` → 0 item; `os=mac,arch=arm` → 15 item termasuk `mysql-8.4.13.1-macos15-arm64.tar.gz`. Sumber: `src/fork/module/Base/index.ts` (`_fetchOnlineVersion`), `src/fork/module/Php/index.ts` (`static-php-{ver}/sbin/php-fpm`, arsip `-cli` terpisah), `src/fork/module/Apache/index.ts` dan `Launch.ts` di `raw.githubusercontent.com/xpf0000/FlyEnv/master`.
- **[V7]** `curl -s "https://www.php.net/releases/index.php?json&version=8.4"` dst. → 8.1.34 (18 Des 2025), 8.2.36, 8.3.37, 8.4.28, 8.5.13, 8.6.0 (semua 19 Nov 2026), 7.4.33 (3 Nov 2022).
- **[V8]** `curl -s https://api.anaconda.org/package/conda-forge/{httpd,apache,apache2,apache-httpd,mod_fcgid}` → `"… could not be found"`. `…/php` → terbaru 8.6.0 untuk linux-64, linux-aarch64, osx-64, osx-arm64, win-64; versi lama: 7.4.20..7.4.27 hanya `linux-64`. `…/mysql-server` → 9.7.4.
- **[V9]** `curl -s https://formulae.brew.sh/api/formula/httpd.json` → 2.4.71; dependensi `apr, apr-util, brotli, libnghttp2, openssl@4, pcre2`; bottle `arm64_golden_gate`, `arm64_tahoe`, `arm64_sequoia` dengan `cellar: /opt/homebrew/Cellar`; `arm64_linux`, `x86_64_linux` dengan `cellar: /home/linuxbrew/.linuxbrew/Cellar`; tidak ada bottle Intel Mac. `mysql@8.4.json` → 8.4.13.1, pola cellar sama. `apr-util.json` → cellar tetap juga.
- **[V10]** `curl -sL https://raw.githubusercontent.com/shivammathur/homebrew-php/master/Formula/php@7.4.rb` → `version "7.4.33"`, `root_url "https://ghcr.io/v2/shivammathur/php"`, bottle `arm64_golden_gate`, `arm64_tahoe`, `arm64_sequoia`, `arm64_linux`, `x86_64_linux`.
- **[V11]** `curl -sL https://dl-cdn.alpinelinux.org/alpine/{v3.15,…,v3.25,latest-stable}/{main,community}/x86_64/APKINDEX.tar.gz`, diurai: v3.15 `php7=7.4.33-r1` (+`php7-cgi`, `php7-fpm`), `php8=8.0.25`; v3.16 `php8=8.0.30`, `php81=8.1.22`; v3.19 `php81=8.1.34`, `php82=8.2.35`, `php83=8.3.36`; v3.22 `php82=8.2.35`, `php83=8.3.36`, `php84=8.4.27`; v3.24 (= `latest-stable`, musl 1.2.6-r3) `php83=8.3.37`, `php84=8.4.28`, `php85=8.5.13`; `apache2=2.4.71-r0` di v3.21..v3.25; `mysql` = paket meta MariaDB. Ekstensi PECL v3.25 antara lain `pecl-xdebug`, `pecl-redis`, `pecl-imagick`, `pecl-apcu`, `pecl-swoole`. `curl -sI` → 200 untuk `v3.24/main/aarch64/apache2-2.4.71-r0.apk` (906.754), `v3.24/community/aarch64/php84-cgi-8.4.28-r0.apk` (1.928.149), `v3.15/community/aarch64/php7-fpm-7.4.33-r1.apk` (1.875.015), `v3.15/community/x86_64/php7-cgi-7.4.33-r1.apk` (1.846.709). `Last-Modified` indeks community: v3.15 16 Mei 2026, v3.19 23 Okt 2026, v3.24 1 Des 2026.
- **[V12]** Closure dependensi dari `APKINDEX` (skrip Python): Apache (`apache2 apache2-proxy apache2-ssl`) di v3.24 → 15 paket (termasuk busybox yang tidak diperlukan), 5,3 MB unduh, 13,2 MB terpasang. PHP 8.4 + cgi + fpm + 24 ekstensi umum → 83 paket, 29,0 MB / 89,3 MB; dengan xdebug 84 paket. PHP 7.4 (v3.15) → 71 paket, 30,0 MB / 93,6 MB. PHP 8.1 (v3.19) → 81 paket, 23,5 MB. PHP 8.2 (v3.22) → 82 paket, 25,4 MB. Fungsi `ver()` awk mengembalikan `musl=1.2.6-r3 apache2=2.4.71-r0 apr=1.7.6-r0 apr-util=1.6.4-r0 pcre2=10.49-r0 libexpat=2.11.0-r0 libuuid=2.42.3-r1 zlib=1.4-r0 libcrypto3=3.5.9-r2 libssl3=3.5.9-r2 php84-fpm=8.4.28-r0`.
- **[V13]** Unduh dan `tar -xzf` (GNU tar 1.35) `apache2-2.4.71-r0.apk`, `musl-1.2.6-r3.apk`, `musl-1.2.2-r9.apk`, `php84-cgi-8.4.28-r0.apk`, `php84-fpm-8.4.28-r0.apk`, `php84-pdo_mysql-8.4.28-r0.apk`, `php84-common-8.4.28-r0.apk` → sukses (peringatan `Ignoring unknown extended header keyword 'APK-TOOLS.checksum.SHA1'`; galat symlink `var/www/logs` hanya karena NTFS). `usr/sbin/httpd`: interp `/lib/ld-musl-x86_64.so.1`, NEEDED `libpcre2-8.so.0 libaprutil-1.so.0 libapr-1.so.0 libc.musl-x86_64.so.1`; 86 file `usr/lib/apache2/mod_*.so` termasuk `mod_mpm_event`, `mod_mpm_prefork`, `mod_unixd`, `mod_log_config`, `mod_rewrite`, `mod_authz_core`; built-in hanya `mod_so.c`; string `/run/apache2/httpd.pid`, `/etc/apache2/httpd.conf`. `usr/bin/php-cgi84`: NEEDED `libxml2.so.2 libpcre2-8.so.0 libz.so.1 libedit.so.0 libargon2.so.1 libc.musl-x86_64.so.1`; string `/etc/php84`, `/etc/php84/conf.d`, `/usr/lib/php84/modules`. `usr/sbin/php-fpm84` sama + `libacl.so.1`. `usr/lib/php84/modules/pdo_mysql.so` + `etc/php84/conf.d/02_pdo_mysql.ini` (`extension=pdo_mysql`). `etc/php84/php.ini` ada di `php84-common`. `lib/ld-musl-x86_64.so.1` (1.2.2 dan 1.2.6) memuat string `library-path`, `argv0`, `preload`.
- **[V14]** `curl -sL https://deb.debian.org/debian/pool/main/a/apache2/` → `apache2-bin_2.4.71-1~deb13u1_{amd64,arm64}.deb`, `…2.4.68-1~deb12u1…`, `…2.4.62-1~deb11u1…`. Unduh `apache2-bin_2.4.71-1~deb13u1_amd64.deb` (1.419.548), bedah `ar` → `data.tar.xz`; `usr/sbin/apache2` NEEDED `libpcre2-8.so.0 libaprutil-1.so.0 libapr-1.so.0 libc.so.6`; 118 modul di `usr/lib/apache2/modules/`; built-in `mod_log_config.c mod_logio.c mod_so.c mod_unixd.c mod_version.c mod_watchdog.c`; string `/etc/apache2`, `/var/run/apache2`; `control`: `Depends: … libapr1t64, libaprutil1t64, … libc6 (>= 2.38) …`.
- **[V15]** `curl -sL "https://api.github.com/repos/apple-oss-distributions/apache/tags?per_page=5"` → `apache-886`, `apache-884`, …; `curl -sL https://raw.githubusercontent.com/apple-oss-distributions/apache/apache-886/apache.plist` → `OpenSourceVersion 2.4.66`, `https://archive.apache.org/dist/httpd/httpd-2.4.66.tar.bz2`.
- **[V16]** `curl -sL "https://crates.io/api/v1/crates?q=htaccess&per_page=10"` → `webrunner 0.8.1` (122 unduhan), `marty` (CGI untuk shared hosting), `utilvo-apache-shield` (modul Apache), `reeve-cli` (pengelola stack), `pasir` (PHP app server), lainnya tidak relevan.
- **[V17]** `curl -sIL https://dev.mysql.com/get/Downloads/MySQL-8.4/mysql-8.4.13.1-…` (302 → `cdn.mysql.com` → 200): `macos15-arm64.tar.gz` 165.361.031 (Last-Modified 9 Nov 2026); `linux-glibc2.28-x86_64.tar.xz` 834.301.444; `linux-glibc2.28-aarch64.tar.xz` 823.816.924; `linux-glibc2.28-x86_64-minimal.tar.xz` 79.749.324 (10 Nov 2026); `winx64.zip` 281.355.352. 404: `macos15-x86_64`, `macos14-*`, `macos13-x86_64`, `macos26-*`, `linux-glibc2.17-*`, `linux-glibc2.34-*`, `linux-glibc2.28-aarch64-minimal`. `mysql-8.4.{10,11}-macos15-x86_64.tar.gz` → 200 (8.4.11: 171.974.960); `8.4.12`, `8.4.13` x86_64 → 404 di `Downloads` dan `archives`. `https://cdn.mysql.com/archives/mysql-8.4/mysql-8.4.8-linux-glibc2.17-x86_64-minimal.tar.xz` → 200.
- **[V18]** Unduh `mysql-8.4.13.1-linux-glibc2.28-x86_64-minimal.tar.xz` (sha256 `88a70ec3dd9b55a79c0767b352022de95ff9b6ba7db439b6a7577544b4dce160`), `tar -tJf` → 425 entri, satu direktori atas. DT_NEEDED `bin/mysqld`: `libpthread libssl.so.3 libcrypto.so.3 librt libprotobuf-lite.so.24.4.0 libabsl_*.so libaio.so.1 libnuma.so.1 libdl libstdc++.so.6 libm libgcc_s libc`, RUNPATH `$ORIGIN/../lib/private`. `bin/mysql`: `… libncurses.so.6 libtinfo.so.6 …`. `lib/private/` berisi `libssl.so.3`, `libcrypto.so.3`, `libprotobuf*.so.24.4.0`, `libabsl_*`, `libfido2`, krb5, ldap, sasl; **tidak** berisi libaio/libnuma.
- **[V19]** Pencarian string di `bin/mysqld` Linux: `Write error output on screen; don't remove the console window on windows.` (opsi `console` ada); `enable-named-pipe` tidak ditemukan; `lower_case_table_names` ada.
- **[V20]** `curl -sL https://packages.ubuntu.com/noble/amd64/libaio1t64/filelist` dan `https://packages.debian.org/trixie/amd64/libaio1t64/filelist` → `/usr/lib/x86_64-linux-gnu/libaio.so.1t64`, `…/libaio.so.1t64.0.2` (tidak ada `libaio.so.1`).
- **[V21]** `curl -sI https://getcomposer.org/download/latest-stable/composer.phar` → 200, 3.820.169 byte; `https://getcomposer.org/versions` → stable 2.11.3; `…/composer.phar.sha256sum` → `04f8b003da4e3a2459056591fbfebd02b4dc3e5adeb158616b90cf55a65113ec`.
- **[V22]** `curl -sL https://api.github.com/repos/FiloSottile/mkcert/releases/latest` → `v1.4.4` (2022-04-26), aset `mkcert-v1.4.4-{darwin-amd64,darwin-arm64,linux-amd64,linux-arm,linux-arm64,windows-amd64.exe,windows-arm64.exe}`, tanpa `digest`. Sumber `raw.githubusercontent.com/FiloSottile/mkcert/v1.4.4/`: `truststore_darwin.go:53` `commandWithSudo("security", "add-trusted-cert", "-d", "-k", "/Library/Keychains/System.keychain", …)`; `truststore_linux.go:65,70` `commandWithSudo("tee", …)`, `commandWithSudo(SystemTrustCommand...)`, path `/etc/pki/ca-trust/source/anchors/%s.pem`, `/usr/local/share/ca-certificates/%s.crt`, `/etc/ca-certificates/trust-source/anchors/%s.crt`, `/usr/share/pki/trust/anchors/%s.pem`; `truststore_nss.go` memakai `certutil` terhadap `~/.pki/nssdb`.
- **[V23]** `curl -sL https://api.github.com/repos/Orange-OpenSource/hurl/releases/latest` → `8.1.0` (2026-10-28); aset dan ukuran seperti di bagian 4; tidak ada aset musl. Unduh `hurl-8.1.0-x86_64-unknown-linux-gnu.tar.gz` (sha256 `b497e7ab328100c507f1f3323ebe7cc5990d831ae4f9473b74d40b02971da4ca`, cocok dengan `digest` API); isi `hurl-8.1.0-x86_64-unknown-linux-gnu/{bin/hurl,bin/hurlfmt,man/,completions/}`; DT_NEEDED `bin/hurl`: `libxml2.so.2 libcurl.so.4 libgcc_s.so.1 libm.so.6 libc.so.6`.
- **[V24]** `curl -sL https://api.github.com/repos/t8y2/dbx/releases/latest` → `v0.6.76` (2026-11-28); aset dan ukuran seperti di bagian 4, semuanya ber-`digest` sha256. `curl -sL https://github.com/t8y2/dbx/releases/download/v0.6.76/latest.json` → `linux-x86_64` `…_amd64.AppImage`, `linux-aarch64` `…_arm64.AppImage`, `darwin-x86_64` `DBX_x64.app.tar.gz`, `darwin-aarch64` `DBX_0.6.76-beta.20261128.1_arm64.app.tar.gz`. `README.md`: `DBX_DATA_DIR` disebut untuk portable Windows (baris 324), `dbx-web`/Docker (444, 467); kredensial desktop memakai "macOS Keychain, Windows Credential Manager, or Linux Secret Service" (441-443); dependensi build Linux `libwebkit2gtk-4.1-dev libgtk-3-dev` (527).
- **[V25]** `D:\glint\Cargo.toml`: `eframe = { version = "=0.36.2", default-features = false, features = ["default_fonts", "glow", "x11", "accesskit"] }` (tanpa `wayland`). `eframe-0.36.2/src/epi.rs:17,104,704`: `Frame` dan `CreationContext` mengimplementasikan `HasWindowHandle` dari `raw_window_handle`; `src/lib.rs` tidak memuat `pub use raw_window_handle`. `grep -rn -i "embed\|SetParent\|FindWindow" D:\glint\src` → tidak ada hasil.

## Lampiran B: yang belum diperiksa sama sekali

- ondrej PPA, packages.sury.org, Remi (PHP per distro dengan root).
- Tata letak data FlyEnv di Linux/macOS (untuk fitur impor).
- Path modul httpd di Fedora/Arch/openSUSE dan di Homebrew.
- Perilaku SELinux/AppArmor terhadap httpd/mysqld yang dijalankan dari direktori home.
- Apakah `spc` versi sekarang masih bisa membangun PHP 7.4 atau SAPI cgi.
- Distro mana yang sudah tidak menyediakan `libxml2.so.2`.
