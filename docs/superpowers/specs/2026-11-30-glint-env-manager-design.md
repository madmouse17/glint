# glint — Environment Manager ala FlyEnv (desain)

Tanggal: 2026-11-30 · Status: disetujui 2026-11-30 (rev. 3: impor dari Laragon/FlyEnv ditambahkan atas permintaan pengguna)

## Maksud dan alasan

Pengguna ingin glint menggantikan FlyEnv/Laragon untuk pekerjaan harian: menjalankan
proyek PHP (Laravel dan CodeIgniter) di `D:\laragon\www` sebagai `nama.test`. Glint
ditulis dengan Rust supaya ringan; FlyEnv adalah aplikasi Electron (~200 MB, Chromium).

Glint **men-download dan mengelola sendiri** semua program, tanpa bergantung ke Laragon
atau FlyEnv. Setiap bagian **diatur sendiri-sendiri seperti di FlyEnv**: tiap situs memilih
versi PHP-nya, dan tiap versi PHP punya `php.ini` dan ekstensi sendiri yang bisa diubah.

Stack yang benar-benar dipakai pengguna lewat FlyEnv (`C:\Program Files\FlyEnv-Data\app`):
Apache 2.4.68, PHP 7.4.33 dan 8.3.32, MySQL 8.1.0, Composer 2.10, dan mkcert. Ada 2 vhost
(`proyek-a.test`, dll.), masing-masing dengan HTTP dan HTTPS.

## Tujuan (versi pertama)

1. **Versi**: menampilkan daftar versi yang tersedia, lalu men-download, memasang, dan
   menghapus versi Apache, PHP, MySQL, Composer, dan mkcert. Beberapa versi PHP dan MySQL
   boleh terpasang bersamaan.
2. **Layanan**: start/stop/restart Apache, MySQL, dan proses PHP-CGI per versi, lengkap
   dengan status, PID, log, dan cek port bentrok. Ada opsi autostart saat glint dibuka.
3. **Situs (vhost)**: tambah/edit/hapus situs berisi nama host (`x.test`), folder
   document root, versi PHP, dan HTTPS on/off. Glint membuat config Apache dan menulis
   entri di file `hosts`.
4. **PHP per versi**: membuka/mengedit `php.ini`, menyalakan/mematikan ekstensi
   (`extension=...`), dan memasang `php.ini` default yang masuk akal saat versi baru
   dipasang (`extension_dir`, ekstensi umum Laravel: `openssl`, `pdo_mysql`, `mbstring`,
   `fileinfo`, `curl`, `gd`, `zip`, `intl`).
5. **SSL lokal**: `mkcert -install` sekali, lalu sertifikat per situs.
6. **Impor database**: form "Impor dari server lama" (host, port, user, password diisi
   pengguna saat itu, tidak disimpan) → `mysqldump` dari server lama (FlyEnv/Laragon yang
   masih jalan) → import ke MySQL glint, per database yang dicentang.
7. **Port bisa diatur** (pengguna memilih glint jalan bersamaan FlyEnv/Laragon): default
   Apache `8080`/`8443`, MySQL `3306`, FastCGI PHP `9100 + (major*10+minor)*10 + i` (pool 4 proses; 8.3 → 9930–9933). Bisa diganti ke 80/443
   di Settings setelah FlyEnv/Laragon dimatikan.
8. **Impor dari sistem lain, terutama Laragon** (lihat bagian *Impor*): satu wizard yang
   mendeteksi Laragon/FlyEnv, lalu memindahkan situs, ekstensi PHP, dan database ke glint.
9. **CLI di terminal**: tombol untuk membuka terminal dengan `PATH` berisi versi PHP,
   Composer, dan MySQL milik situs/versi terpilih, supaya `php artisan` dan `composer`
   memakai versi yang benar.

## Bukan tujuan (versi pertama)

- Nginx, Caddy, FrankenPHP, MariaDB, PostgreSQL, MongoDB, Redis, Memcached, Mailpit,
  Node/Python/Go version manager, DNS server, ngrok/tunnel. Layanan seperti Redis atau
  Mailpit tetap bisa dijalankan lewat halaman **Services** yang sudah ada (perintah bebas).
- Linux dan macOS. Desain tidak boleh menutup jalannya (path dan perintah lewat satu modul
  platform), tetapi versi pertama hanya diuji di Windows 10/11 x64.
- Klien database. Halaman Database yang ada (DBX) tetap seperti sekarang.
- Memakai atau menyalin datadir MySQL lama (database dipindah lewat dump/import).
- Mengimpor sertifikat SSL lama (glint membuat sertifikat baru dengan mkcert).
- Mengimpor user/grant MySQL dan schema sistem (`mysql`, `sys`, dll.).
- Situs otomatis dari folder `www` (pengguna memilih **manual saja**, seperti FlyEnv).
- Akses dari perangkat lain di LAN. Semua layanan bind `127.0.0.1`.
- Start otomatis saat Windows login, dan Apache/MySQL sebagai Windows service.

## Anti-tujuan (gagal walau "jalan")

- Proyek yang memakai `.htaccess` berperilaku beda dari di Laragon/FlyEnv. Ada 31 dari 57
  proyek di `www` yang memakai `.htaccess`, contohnya `proyek-b` dengan 121 baris.
- Data MySQL rusak karena proses dimatikan paksa.
- Halaman yang memanggil beberapa AJAX sekaligus jadi lambat karena PHP melayani satu
  request per waktu.
- Glint menjadi berat: menambah runtime web/Chromium, atau puluhan crate untuk HTTP/zip.
- File `hosts` rusak atau entri milik program lain ikut terhapus.

## Batasan

- **Windows**: menulis `C:\Windows\System32\drivers\etc\hosts` butuh hak admin. Bind
  port 80/443 tidak butuh admin. `mkcert -install` memasang CA ke store user dan
  memunculkan dialog konfirmasi Windows.
- **Port bentrok**: Laragon/FlyEnv mungkin masih jalan di 80/443/3306. Glint harus
  mendeteksinya dan menampilkan pesan yang jelas, bukan gagal diam-diam.
- **Ringan**: tidak ada dependency baru kecuali benar-benar perlu. Download memakai
  `curl.exe` dan ekstrak memakai `tar.exe` bawaan Windows 10 1803+ (bsdtar bisa membuka
  `.zip`). Pola memanggil `curl` lewat `Command` sudah dipakai di `src/ui/api.rs`.
- **Kode yang ada**: GUI eframe 0.36.2, halaman di `enum Page` (`src/ui.rs`), service
  manager di `src/ui/services.rs` (spawn proses, log ke file, `port_open`, `kill_runtime`
  dengan `taskkill /T /F` di Windows), config di `src/ui/config.rs` (`%APPDATA%\glint`).
  CLI `ls` (`src/main.rs`) tidak boleh terpengaruh, dan build `--no-default-features`
  harus tetap tanpa dependency.

## Pendekatan yang dipertimbangkan

| Pendekatan | Kelebihan | Kekurangan |
|---|---|---|
| **Apache + PHP-CGI (FastCGI) + mkcert** — *dipilih* | Membaca `.htaccess`, sama persis dengan FlyEnv/Laragon sekarang, proyek jalan tanpa diubah | Harus membuat config Apache per vhost; SSL lewat mkcert |
| Caddy + PHP-CGI | Satu binary, HTTPS otomatis, config sederhana, lintas platform | Tidak membaca `.htaccess`; aturan di 31 proyek harus diterjemahkan dan bisa beda dari produksi |
| Nginx + PHP-CGI | Ringan | Tidak membaca `.htaccess` dan tidak ada SSL otomatis |

Pengguna memilih **Apache + PHP-CGI + mkcert**, karena kompatibilitas `.htaccess`.

## Yang sudah diputuskan

- **Web server**: Apache dari Apache Lounge (VS17/VS18 x64). PHP dihubungkan lewat
  `mod_proxy_fcgi`. Setiap versi PHP berjalan sebagai php-cgi pada port sendiri, dan setiap
  vhost diarahkan ke port versi PHP-nya. Polanya sama dengan FlyEnv:
  `SetHandler "proxy:fcgi://127.0.0.1:90XX/"` di dalam `<FilesMatch \.php$>` dan
  `<If "-f %{REQUEST_FILENAME}">`, `AllowOverride All`, serta blok deny untuk `.htaccess`,
  `.git`, `.user.ini`.
- **Mandiri**: semua program disimpan di folder glint sendiri; tidak membaca `D:\laragon\bin`.
- **Per versi**: setiap versi PHP punya `php.ini`, daftar ekstensi, port FastCGI, dan log
  sendiri. Setiap situs memilih satu versi PHP yang terpasang.
- **Sumber download resmi**: windows.php.net (build NTS x64 untuk FastCGI), Apache Lounge,
  dev.mysql.com (ZIP "noinstall"), getcomposer.org (`composer.phar`), rilis GitHub
  FiloSottile/mkcert.
- **Download dan ekstrak** memakai `curl.exe` dan `tar.exe` bawaan Windows.
- **Data MySQL lama** dipindah lewat dump/import (tujuan 6), jadi versi MySQL bebas.
- **Situs dibuat manual**, satu per satu.
- **Jalan bersamaan FlyEnv/Laragon** selama peralihan, lewat port yang bisa diatur.

## Keputusan saya (bisa dikoreksi)

- **Siklus hidup proses**: Apache, MySQL, dan PHP-CGI adalah proses anak biasa, bukan
  Windows service, jadi tidak butuh admin. Saat glint ditutup, semuanya dihentikan
  **dengan rapi**: MySQL lewat `mysqladmin shutdown` (lalu tunggu, kill paksa hanya setelah
  timeout), Apache dan PHP-CGI di-terminate. `Drop` di `ServiceManager` yang sekarang
  `taskkill /F` tidak boleh dipakai untuk MySQL. "Autostart" berarti saat glint dibuka.
  Apache reload = stop + start.
- **Password MySQL**: saat pasang, pengguna mengisi password root (boleh sama dengan `.env`
  proyek, boleh kosong). Glint tidak menyimpan password root. Untuk stop yang rapi, glint
  membuat user `glint_shutdown@localhost` yang hanya punya hak `SHUTDOWN`, dengan password
  acak yang disimpan di `%APPDATA%\glint`.
- **Katalog versi**: daftar tetap yang bisa diperbarui (versi → URL → SHA256 bila ada),
  termasuk arsip. PHP 7.4.33 diambil dari `releases/archives`, PHP 8.x dari `releases.json`.
  Default MySQL adalah **8.4 LTS**. Apache Lounge hanya menyediakan build terbaru, jadi
  Apache praktis satu versi (yang terbaru), dan arsip lama disimpan di `downloads\`.
- **File hosts**: entri tidak memuat port, jadi URL selama peralihan adalah
  `http://x.test:8080`. Kalau nama host yang sama sudah ada di luar blok glint (misalnya
  milik FlyEnv), glint memberi peringatan dan tidak mengubahnya.
- **SSL**: CA mkcert milik glint terpisah dari CA FlyEnv; keduanya boleh ada bersamaan.

## Tata letak data (usulan, keputusan saya)

```
%LOCALAPPDATA%\glint\
  apps\php-8.3.32\        binary yang di-download (php.ini tinggal di sini)
  apps\apache-2.4.68\
  apps\mysql-8.1.0\
  apps\composer\composer.phar  (+ composer.bat)
  apps\mkcert\mkcert.exe
  data\mysql-8.1.0\        datadir MySQL per versi
  conf\apache\httpd.conf   dibuat glint dari template
  conf\apache\vhosts\<host>.conf
  certs\<host>\cert.pem, key.pem
  logs\<layanan>.log, logs\vhost\<host>-{access,error}.log
  downloads\               cache arsip, boleh dihapus
%APPDATA%\glint\
  config.conf              (sudah ada) + daftar situs dan versi aktif
```

Alasannya: `%LOCALAPPDATA%` tidak butuh admin (berbeda dengan `C:\Program Files\FlyEnv-Data`)
dan tidak ikut roaming profile. Lokasi root sebaiknya bisa diganti di Settings, karena binary
MySQL dan datadir bisa besar.

## Alur utama (usulan)

1. **Pasang versi**: halaman Versi → pilih PHP 8.3.x → glint mengambil daftar versi dari
   sumber resmi, men-download ke `downloads\`, mengekstrak ke `apps\`, lalu menyiapkan
   `php.ini` dari `php.ini-development` dengan `extension_dir="ext"` dan ekstensi umum.
   MySQL: `mysqld --initialize-insecure --datadir=...` lalu bind `127.0.0.1`.
2. **Tambah situs**: halaman Situs → host `proyek-a.test`, folder, PHP 8.3, HTTPS on
   → glint menulis vhost conf, membuat sertifikat dengan mkcert, menambah entri `hosts`
   (dengan elevasi, lihat di bawah), lalu me-reload Apache.
3. **Start**: menyalakan PHP-CGI untuk versi yang dipakai situs aktif, lalu Apache dan MySQL.
   Status dan log tampil seperti di halaman Services.
4. **Stop**: Apache `httpd -k stop`, atau terminate kalau tidak dijalankan sebagai service.
   MySQL dihentikan dengan aman lewat `mysqladmin shutdown`; kill paksa hanya fallback
   setelah timeout, dengan peringatan. PHP-CGI di-kill.

## Impor dari Laragon dan sistem lain

Permintaan pengguna: impor dari sistem lain harus **mudah, terutama dari Laragon**.

**Prinsip**: impor tidak pernah mengubah file milik sistem sumber; data hanya dibaca. Satu
pengecualian ada pada database, lihat langkah 4. Sebelum apa pun diterapkan, wizard
menampilkan ringkasan "yang akan dibuat". Glint tetap mandiri: binary sumber hanya dipakai
sementara saat impor database, tidak dipakai untuk menjalankan apa pun sesudahnya.

**Alur wizard** (halaman Environment → *Import*):

1. **Deteksi**: mencari Laragon (`C:\laragon`, `D:\laragon`, atau folder pilihan pengguna yang
   berisi `laragon.exe`), FlyEnv (`C:\Program Files\FlyEnv-Data`) dan Laravel Herd (lihat
   di bawah). Pengguna juga bisa
   memilih *Sistem lain* (lihat di bawah).
2. **Situs**: daftar situs dengan checkbox (sesuai keputusan "manual", tidak ada yang
   dicentang otomatis; tersedia tombol "pilih semua").
   - Laragon: parse `etcpache2\sites-enabled\*.conf`. Ada dua bentuk: bentuk
     `define ROOT "..."` / `define SITE "..."`, seperti `auto.pdf.test.conf`, dan bentuk
     biasa `DocumentRoot`/`ServerName`. Juga baca `etc
ginx\sites-enabled\*.conf`. Kalau
     host yang sama ditemukan di keduanya, ambil satu.
   - FlyEnv: `server\host.json` terenkripsi, jadi glint mem-parse vhost yang dibuat FlyEnv di
     `serverhostpache\*.conf` (`ServerName`, `DocumentRoot`, blok `*:443` = HTTPS,
     `proxy:fcgi://127.0.0.1:90XX` → PHP X.Y, contoh `9074` → 7.4).
   - Nama host dipertahankan (`pdf.test` tetap `pdf.test`), document root tetap menunjuk
     folder proyek asli (tidak disalin).
3. **PHP**: Laragon memakai satu versi PHP global, sedangkan FlyEnv per situs. Untuk setiap
   versi sumber (misalnya 8.3.33), wizard mengusulkan versi glint dengan seri yang sama
   (8.3.x) dan menawarkan untuk men-download-nya kalau belum terpasang. Baris `extension=`
   yang aktif di `php.ini` sumber diterapkan ke `php.ini` versi glint. Ekstensi yang DLL-nya
   tidak ada di versi baru dilewati dan dilaporkan. Setting lain di `php.ini`
   (`memory_limit`, `upload_max_filesize`, `post_max_size`, `max_execution_time`) disalin
   bila ada.
4. **Database**: daftar database sumber dengan checkbox, tanpa schema sistem.
   - Kalau MySQL sumber sedang jalan: konek ke sana (default Laragon `127.0.0.1:3306`, user
     `root`, password kosong). Kalau gagal, minta password; password tidak disimpan.
   - Kalau tidak jalan: glint menjalankan `mysqld` milik sumber **sementara** dengan datadir
     sumber di port bebas yang hanya bind `127.0.0.1`, melakukan dump, lalu menghentikannya
     dengan rapi. Ini satu-satunya saat file sumber ikut tersentuh: mysqld menulis log/redo
     di datadir-nya, sama seperti saat Laragon menyalakannya. Wizard menolak cara ini kalau
     datadir sedang dipakai proses lain.
   - Dump memakai `mysqldump --single-transaction --routines --triggers --events` dari
     binary sumber, lalu import dengan `mysql` milik glint. Database yang sudah ada di glint
     tidak ditimpa tanpa konfirmasi.
5. **Terapkan**: buat situs → satu prompt UAC untuk blok `hosts` → buat sertifikat →
   reload Apache → laporan per item (berhasil, dilewati, gagal + alasan).

**Sistem lain**: (a) server MySQL apa pun lewat host/port/user/password (tujuan 6), dan
(b) folder proyek apa pun lewat form tambah situs. Format sistem lain (XAMPP) bisa
ditambah nanti sebagai parser baru di wizard yang sama.

**Laravel Herd** (Windows `%USERPROFILE%\.config\herd`, macOS
`~/Library/Application Support/Herd`; Linux tidak ada build Herd): dibaca dari layout Valet di
`config\valet`: `config.json` (`tld`, `paths` = folder parked), `Sites\<nama>` (link), file
`Nginx\<nama>.<tld>` (baris pertama `# ISOLATED_PHP_VERSION=…` = PHP per situs), dan
`Certificates\<nama>.<tld>.crt` (= HTTPS). Host = nama folder + tld Herd. Situs tanpa isolasi
memakai seri PHP Herd tertinggi. `php.ini` dari `bin\php<NN>` (Windows) atau
`config/php/<NN>` (macOS). Database Herd Pro hanya lewat dump dari server yang sedang jalan;
datadir dan kredensial Herd tidak pernah dibaca.

## File hosts (usulan)

Glint hanya mengelola blok bertanda:

```
# glint-begin
127.0.0.1 proyek-a.test
# glint-end
```

Isi di luar blok tidak pernah disentuh. Penulisan memakai helper yang ditinggikan:
`glint.exe --apply-hosts <file-sementara>` dijalankan lewat UAC (`ShellExecute` verb
`runas`, atau `powershell Start-Process -Verb RunAs`). Helper memvalidasi isi (hanya
`127.0.0.1`/`::1` dan nama host valid), membuat backup `hosts.glint.bak`, lalu menulis
secara atomik. Akibatnya setiap perubahan daftar situs memunculkan satu prompt UAC.

## UI (usulan)

Dua halaman baru di sidebar, mengikuti gaya kartu dan tabel yang sudah ada:

```
Environment                                   Sites
┌ PHP ─────────────────────────────┐          ┌──────────────────────────────────────┐
│ 8.3.32  ● running :9083  [ini][ext][stop] │ │ proyek-a.test  PHP 8.3  HTTPS ● │
│ 7.4.33  ○ stopped        [ini][ext][start]│ │ D:\laragon\www\proyek-a         │
│ [+ Install version ▾]                     │ │ [open] [edit] [terminal] [delete]     │
├ Apache 2.4.68  ● :80 :443  [conf][log]    │ ├──────────────────────────────────────┤
├ MySQL 8.1.0    ● :3306     [log][stop]    │ │ [+ Add site]                          │
├ Composer 2.10  mkcert 1.4 (CA installed)  │ └──────────────────────────────────────┘
└──────────────────────────────────────────┘
```

Halaman Services yang ada tetap dipakai untuk perintah bebas (Redis, Mailpit, `npm run dev`).

## Yang diserahkan ke builder

- Struktur modul Rust. Saran: `src/ui/env/` (versi, download, layanan, situs, hosts, ssl),
  dengan kode khusus platform di satu tempat.
- Cara mengambil daftar versi: parsing `https://windows.php.net/downloads/releases/releases.json`,
  halaman Apache Lounge, dan sebagainya. Boleh memakai daftar versi tetap kalau sumbernya
  rapuh, asalkan URL bisa diperbarui.
- **Concurrency PHP-CGI**: satu `php-cgi -b` di Windows hanya melayani satu request per
  waktu, dan keluar setelah `PHP_FCGI_MAX_REQUESTS`. FlyEnv memakai `php-cgi-spawner.exe`.
  Builder memilih caranya (pool beberapa proses + restart otomatis, atau socket bersama),
  asalkan anti-tujuan "AJAX paralel lambat" terpenuhi.
- Template `httpd.conf` (modul yang dimuat, `Listen`, `ServerRoot`, include vhosts).
- Verifikasi hash/signature download sejauh sumber menyediakannya (PHP menyediakan SHA256).
- Pengujian: unit test untuk parser vhost Laragon (kedua bentuk) dan FlyEnv, pemetaan
  port FastCGI → versi PHP, dan penyalinan `extension=`; untuk generator config, parser/penulis blok `hosts`, dan parser
  `php.ini`; smoke test manual untuk pasang → situs → buka di browser.

## Tambahan 2026-12-01 (permintaan pengguna)

Permintaan: "buat sedinamis dan sepowerfull mungkin" — port bisa diatur, engine bisa
di-upgrade (termasuk upload arsip dari UI), pilih tool/versi yang aktif, DBX bawaan seperti
HeidiSQL di Laragon, MySQL di port **3306**, UI bergaya kartun.

1. **Port**: Apache HTTP/HTTPS, MySQL (default 3306), basis FastCGI PHP bisa diubah dari
   halaman Environment (bukan hanya Settings). Validasi 1–65535, tidak boleh bentrok satu
   sama lain. Menyimpan port menulis ulang config Apache/`my-<ver>.ini`/cnf shutdown dan
   menawarkan restart layanan yang terdampak.
2. **Upgrade dan upload**: selain download dari katalog, setiap jenis engine bisa dipasang
   dari arsip lokal — drag & drop file ke jendela glint, atau tombol "Install from file…"
   (dialog Windows lewat PowerShell `OpenFileDialog`, tanpa crate baru). Jenis dan versi
   ditebak dari nama file (`php-8.4.1-nts-Win32-vs17-x64.zip`, `httpd-2.4.x-…-Win64-VS18.zip`,
   `mysql-8.4.x-winx64.zip`, `DBX_0.6.x_x64-portable.zip`, `composer.phar`,
   `mkcert-v…-windows-amd64.exe`); kalau tidak bisa ditebak, pengguna memilih jenis dan
   mengetik versi. Pemasangan memakai jalur ekstrak yang sama (`.partial` → rename).
   Upgrade MySQL ke versi baru memakai datadir baru + fitur impor database dari versi lama.
3. **Versi aktif dan komponen aktif**: tiap jenis punya satu versi **aktif** (disimpan di
   `config.conf`, `active_<kind>`): Apache aktif yang dijalankan, MySQL aktif yang ikut
   "Start stack", PHP aktif = default untuk situs baru, terminal, dan Composer, DBX aktif
   yang dibuka halaman Database. Komponen stack bisa dicentang aktif/non-aktif seperti
   Laragon (Apache, MySQL); PHP-CGI ikut otomatis sesuai situs.
4. **DBX bawaan**: `Kind::Dbx`, sumber `https://github.com/t8y2/dbx/releases` aset
   `DBX_<ver>_x64-portable.zip` (versi terbaru dari GitHub API `releases/latest`, dengan
   versi tetap 0.6.76 sebagai cadangan). Halaman Database meluncurkan DBX aktif milik glint;
   tidak lagi mencari `dbx` di sistem. Data koneksi DBX tidak boleh hilang saat upgrade
   (bawa folder data portable ke versi baru, atau arahkan ke satu folder data bersama).

## Tambahan 2026-12-01 (b): stack selengkap mungkin, tiga OS, API client

Permintaan pengguna: stack/environment selengkap mungkin; semua fitur harus jalan di
Windows, Linux, dan macOS; halaman Files dihapus; API client memakai Hurl; shim + PATH.
Ini membatalkan daftar "Bukan tujuan" versi pertama untuk engine tambahan.

**Engine didefinisikan sebagai data** (satu tabel: jenis, sumber rilis per OS/arsitektur,
cara menemukan executable, port default, perintah start/stop, apakah boleh multi-versi),
supaya menambah engine tidak menambah cabang kode di UI.

Urutan pengerjaan (tiap gelombang harus teruji nyata sebelum lanjut):

1. Gelombang 1 (inti, sedang dikerjakan): Apache, PHP, MySQL, Composer, mkcert, DBX, Hurl.
2. Gelombang 2 (layanan yang sudah dipakai pengguna di Laragon): Nginx (pilihan web server
   per situs; `.htaccess` tetap hanya di Apache), MariaDB, Redis, Memcached, Mailpit,
   Node.js (multi-versi, masuk shim).
3. Gelombang 3: PostgreSQL, MongoDB, Adminer (satu file PHP, dilayani stack sendiri),
   tunnel (cloudflared), ekstensi PHP tambahan (Xdebug dkk. dari PECL untuk Windows).
4. Gelombang 4: runtime lain (Python, Bun, Go) bila masih diinginkan.

Setiap engine: versi aktif, port bisa diatur, autostart per engine, log, pasang dari file,
shim CLI. Engine tanpa rilis resmi untuk suatu OS memakai sumber alternatif yang dicatat di
`2026-12-01-glint-linux-macos-engines.md`, atau ditandai "tidak tersedia di OS ini" di UI.

## Tambahan 2026-12-01 (c): gelombang A dari riset referensi

Sumber: `2026-12-01-glint-feature-references.md`. Dikerjakan setelah gelombang 2 engine:
Doctor page (+ blokir `.env` di vhost), deteksi framework untuk document root, alat database
(buat DB/user, impor/ekspor, snapshot), proses per situs, penampil log Laravel/CI, tray +
mode latar belakang.

Keputusan pengguna (2026-12-01): **mulai saat login** tersedia sebagai pilihan di Settings,
**mati secara default**. Ini mengganti butir "Bukan tujuan: start otomatis saat Windows
login" di versi pertama. Glint tidak pernah mendaftarkan dirinya ke startup tanpa pengguna
menyalakan pilihan itu.

## Tambahan 2026-12-01 (d): versioning, release, tombol update

- Semver di `Cargo.toml`, `CHANGELOG.md`, tag git `v<versi>`. Aset release per OS:
  `glint-<versi>-windows-x64.zip` + `.sha256` (Linux/macOS menyusul dengan nama sepola).
- **Tombol update** (Settings → About, dan lencana "Update available" di sidebar): cek
  `https://api.github.com/repos/madmouse17/glint/releases/latest` hanya saat diklik atau
  sekali sehari bila pengguna menyalakan "Check for updates" (default mati: tidak ada
  panggilan jaringan tanpa izin). Bandingkan semver dengan versi berjalan, tampilkan
  catatan rilis, lalu atas klik "Update": hentikan stack dengan rapi → download zip →
  verifikasi SHA256 dari aset `.sha256` → ganti `glint.exe` (rename exe berjalan ke
  `glint.old.exe`, taruh yang baru, hapus `.old` saat start berikutnya) → restart.
  Gagal di langkah mana pun = exe lama tetap utuh. Data pengguna di `%APPDATA%\glint` dan
  `%LOCALAPPDATA%\glint` tidak disentuh.
- Engine juga mendapat lencana "update available" per seri (patch baru), dipasang hanya
  atas klik.

Revisi (permintaan pengguna): Settings → Updates punya dua mode.
- **Manual** (default): cek hanya saat tombol "Check for updates" diklik.
- **Otomatis**: setiap glint dibuka, cek di thread latar belakang (tidak menahan jendela,
  timeout 10 detik, gagal = diam). Bila ada versi baru: lencana di sidebar + toast; download
  dan pemasangan tetap menunggu klik "Update" karena pemasangan menghentikan stack.
  Pilihan tambahan "Download otomatis" menyiapkan zip terverifikasi sehingga klik "Update"
  tinggal ganti exe dan restart. Tersedia "Lewati versi ini".
Menggantikan butir "cek sekali sehari" di atas.
