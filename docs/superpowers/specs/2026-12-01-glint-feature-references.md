# glint — Referensi fitur dari tool lain (di luar FlyEnv dan Laragon)

Tanggal: 2026-12-01 · Status: riset, belum disetujui · Penulis: agent riset

Dokumen ini menjawab permintaan pengguna: "cari referensi selain FlyEnv dan Laragon supaya
project ini powerful". Isinya: ide fitur yang layak diambil, keluhan pengguna tool lain,
usulan roadmap 3 gelombang, dan daftar yang sebaiknya tidak dibuat.

## Cara membaca

- Yang **sudah ada atau sudah direncanakan** di `2026-11-30-glint-env-manager-design.md`
  (termasuk dua tambahan 2026-12-01) tidak diusulkan ulang: pasang multi-versi, situs `*.test`
  dengan PHP per situs, mkcert, blok `hosts`, editor config dan log per engine, shim + PATH
  (global, mengikuti versi aktif), impor Laragon/FlyEnv, DBX, halaman API (Hurl), Services
  bebas, pasang dari file, port bisa diatur, engine gelombang 2–4 (Nginx, MariaDB, Redis,
  Memcached, Mailpit, Node, PostgreSQL, MongoDB, Adminer, cloudflared, Xdebug dari PECL).
  Untuk engine yang sudah direncanakan, dokumen ini hanya mengusulkan **alur pakainya**
  (misalnya tombol "Share" per situs, bukan "pasang cloudflared").
- Keadaan kode yang saya cek (hanya dibaca): shim di `src/ui/env/shims.rs` bersifat global
  (belum membaca folder kerja); belum ada tray, halaman doctor, atau subcommand CLI selain
  `--apply-hosts` dan `--ui`; dependency hanya `eframe`, `serde_json`, `image`.
- **Sumber**: setiap klaim punya URL. Klaim bertanda **UNVERIFIED** berasal dari ingatan saya
  dan halamannya tidak berhasil atau tidak sempat dibuka pada sesi ini; periksa dulu sebelum
  dijadikan dasar keputusan.
- Ukuran: **S** = sampai ±1 hari, **M** = beberapa hari, **L** = lebih dari seminggu atau
  menyentuh banyak modul. Prioritas: **now / next / later / skip**.

## Ringkasan pendapat

1. Kekuatan glint yang tidak dimiliki Herd: **Apache + `.htaccess`** dan **database gratis**.
   Herd memakai nginx dan menaruh MySQL/Redis/Mail di Herd Pro ($99/tahun). Jangan mengejar
   fitur Herd Pro satu per satu; ambil yang murah dan dipakai tiap hari.
2. Yang paling menaikkan nilai harian untuk Laravel/CodeIgniter di Windows bukan engine baru,
   melainkan **alur kerja di sekitar situs**: halaman Doctor, alat database (buat DB,
   impor `.sql`, snapshot), proses per situs (queue, scheduler, `npm run dev`), log viewer
   Laravel/CI, dan tray supaya server tetap hidup saat jendela ditutup.
3. Setelah itu baru **otomasi**: CLI, file proyek yang di-commit, shim yang sadar folder,
   lalu MCP server di atas CLI yang sama.
4. DNS wildcard di Windows mahal dan rapuh. Herd sendiri di Windows masih menulis file
   `hosts` lewat service `HerdHelper`. Jadikan opsional dan belakangan.

## 1. Tabel ide fitur

| # | Ide | Asal (tool + URL) | Masalah yang diselesaikan | Tempat di glint | Ukuran | Dependensi / risiko | Prioritas + alasan |
|---|---|---|---|---|---|---|---|
| 1 | **Halaman Doctor**: port bentrok + nama proses pemakainya, VC++ runtime ada/tidak, blok `hosts` utuh, urutan PATH (shim glint kalah dari `D:\laragon\bin` atau tidak), CA mkcert terpasang, proses yatim (php-cgi/httpd/mysqld sisa), folder glint dan `www` masuk pengecualian Defender | `herd status` (https://herd.laravel.com/docs/windows/advanced-usage/command-line.md), `valet diagnose` (https://laravel.com/docs/12.x/valet), `ddev utility test` (https://docs.ddev.com/en/stable/users/usage/commands/), alat cek VC++ WampServer (https://sourceforge.net/p/wampserver/bugs/31), anjuran pengecualian Defender di dokumen Herd (https://herd.laravel.com/docs/windows/getting-started/installation.md) | "Kenapa situs tidak jalan?" dijawab dalam satu layar, bukan dengan menebak. Kasus nyata di forum: `php artisan tinker` 20 detik karena Defender (https://laracasts.com/discuss/replies/972331) | Halaman baru atau tab di Environment; memakai `port_open`, `hosts.rs`, `shims.rs`, `procs.rs` | M | Baca saja tidak butuh admin. Menambah pengecualian Defender butuh UAC (`Add-MpPreference`), jadi cukup tampilkan perintah + tombol opsional. Cek VC++: lihat `vcruntime140.dll` di System32. Linux/macOS: daftar cek berbeda (izin port <1024, `libfcgi`, dll.) | **now** — semua tool yang matang punya ini; paling banyak menghemat waktu debug |
| 2 | **Deteksi framework → document root**: Laravel dan CI4 → `public/`; CI3 (`system/` + `application/` + `index.php`) → root; WordPress → root; Symfony → `public/` | Driver Valet/Herd (https://laravel.com/docs/12.x/valet, https://herd.laravel.com/docs/windows/extending-herd/supported-frameworks.md), `docroot` otomatis DDEV (https://docs.ddev.com/en/stable/users/configuration/config/) | Salah pilih folder (root, bukan `public`) adalah kesalahan paling umum saat tambah situs; file `.env` jadi bisa diakses dari browser | Form Add site di `sites.rs`; pakai `projects.rs` (sudah mengenali `composer.json`) | S | Tanpa dependency. Tetap bisa di-override manual (sesuai keputusan "situs manual") | **now** — kecil, mencegah kesalahan dan lubang keamanan |
| 3 | **Alat database di halaman Database/Environment**: buat DB + user, impor `.sql` / `.sql.gz` / `.zip`, ekspor, **snapshot bernama + restore**, "samakan dengan `.env`" (baca `DB_DATABASE`, tawarkan buat DB bila belum ada) | `ddev snapshot`, `ddev import-db` (https://docs.ddev.com/en/stable/users/usage/commands/), `herd db:create`/`db:drop` (https://herd.laravel.com/docs/windows/advanced-usage/command-line.md), klon DB per workspace (https://herd.laravel.com/docs/windows/sites/workspaces.md) | Sebelum migrasi berisiko atau ganti branch: snapshot, lalu restore dalam hitungan detik. Impor dump dari server dev tanpa membuka klien | `env/mysql.rs` + `env/import/db.rs` (alur dump/import sudah ada, tinggal dipakai ulang) | M | `.gz` dan `.zip` bisa dibuka `tar.exe` bawaan (bsdtar); alirkan ke `mysql` lewat pipa. Snapshot = `mysqldump` ke `snapshots\<db>\<nama>.sql.gz` (bukan salin datadir; aman antar versi). Password: glint tidak menyimpan root, jadi minta saat dipakai atau buat user `glint_admin` opsional | **now** — MySQL dipakai tiap hari; kode dasarnya sudah ada |
| 4 | **Proses per situs** (mirip Procfile): daftar perintah yang ikut hidup/mati bersama situs, mis. `php artisan queue:work`, `php artisan schedule:work`, `npm run dev`, `php artisan reverb:start`; restart otomatis bila mati; log per proses | `web_extra_daemons` DDEV (https://docs.ddev.com/en/stable/users/configuration/config/), Overmind/Procfile (https://github.com/DarthSim/overmind — **tidak mendukung Windows**), probe + `availability` process-compose (https://f1bonacc1.github.io/process-compose/health/), mprocs (https://github.com/pvolok/mprocs, UNVERIFIED) | Sekarang pengguna membuka 3 terminal per proyek Laravel. Queue yang lupa dinyalakan = bug "email tidak terkirim" palsu | `services.rs` (sudah bisa spawn + log + autostart) diberi pemilik "situs"; tampil di kartu situs | M | PATH proses harus memakai PHP/Node milik situs. Di Windows wajib kill pohon proses (`taskkill /T`, sudah ada) karena `npm` membuat anak `node`. Batasi restart (mis. 5 kali/menit) supaya tidak berputar terus | **now** — kebutuhan harian Laravel; tool Procfile populer tidak jalan di Windows |
| 5 | **Log viewer dengan parser Laravel/CI**: gabung log situs (`storage/logs/*.log`, CI4 `writable/logs/log-*.log`, CI3 `application/logs/log-*.php`) + error log vhost + log PHP; filter level, cari, kelompokkan entri sama, live tail, stack trace dilipat, "buka di editor" | Log Viewer Herd (https://herd.laravel.com/docs/windows/debugging/logs.md) | Mencari error terakhir tanpa membuka file 50 MB di editor; melihat error Apache dan Laravel dalam satu garis waktu | Tab log yang sudah ada di `env/detail.rs` + halaman Sites | M | Parser baris `[YYYY-MM-DD HH:MM:SS] env.LEVEL:` tanpa crate regex. Baca dari ekor file (jangan muat seluruh file). Path log CI adalah konvensi framework (UNVERIFIED untuk tiap versi; baca config proyek bila ada) | **now** — nilai tinggi, risiko rendah |
| 6 | **Tray + mode latar + jalan saat login**: tutup jendela = sembunyi ke tray, server tetap hidup; menu tray: start/stop stack, buka situs, keluar | Herd (menu tray, https://herd.laravel.com/docs/windows/debugging/logs.md menyebut "system tray menu"), Laragon, DBngin (https://dbngin.com/) | Sekarang menutup glint mematikan semua server. Untuk pengganti Laragon harian ini penghalang utama | `ui.rs` (siklus hidup jendela), `config.rs` (opsi) | M | **Crate baru** (`tray-icon`, UNVERIFIED kecocokan dengan eframe 0.36.2) atau Win32 `Shell_NotifyIconW` langsung. Linux butuh libappindicator/StatusNotifier dan tidak semua desktop punya tray; macOS memakai menu bar. Start saat login: `HKCU\...\Run` (tanpa admin), `~/.config/autostart/*.desktop`, LaunchAgent. Desain v1 mencatat "start saat login" sebagai bukan-tujuan: perlu persetujuan pengguna | **now** — tanpa ini glint belum bisa jadi alat harian |
| 7 | **CLI pendamping**: `glint site add|list|remove`, `glint use php 8.3`, `glint start|stop|status`, `glint db create|import|snapshot`, `glint open`, semua dengan `--json` | CLI Herd (https://herd.laravel.com/docs/windows/advanced-usage/command-line.md), DDEV (https://docs.ddev.com/en/stable/users/usage/commands/) | Skrip onboarding, dipanggil dari terminal atau agent AI; fondasi untuk file proyek dan MCP | `main.rs` (sudah punya `--apply-hosts`); logika dipindah dari UI ke fungsi yang dipakai bersama | M–L | Risiko utama: logika sekarang tinggal di `env/mod.rs` (86 KB) dan terikat UI. Perlu pemisahan "operasi" dari "tampilan". Dua proses (GUI + CLI) menulis config yang sama: perlu file lock atau CLI berbicara ke GUI yang jalan. Build `--no-default-features` harus tetap tanpa dependency | **next** — pembuka tiga fitur lain; kerjakan setelah alur harian stabil |
| 8 | **File proyek yang di-commit** (mis. `.glint.conf`): host, alias, document root, versi PHP, web server, HTTPS, layanan yang dibutuhkan, proses (#4). `glint up` di folder proyek menerapkannya; `glint init` membuatnya dari situs yang ada | `herd.yml` + `herd init` (https://herd.laravel.com/docs/windows/sites/herd-yaml.md), `.ddev/config.yaml` (https://docs.ddev.com/en/stable/users/configuration/config/), `.valetrc` (https://laravel.com/docs/12.x/valet) | Pindah laptop atau rekan baru: clone, `glint up`, selesai. 57 proyek di `www` tidak perlu diklik satu per satu | `sites.rs` + CLI (#7) | M | Format: pakai parser `key = value` milik `config.conf` atau JSON (`serde_json` sudah ada); **jangan** tambah crate YAML/TOML. Jangan simpan path absolut, password, atau port tetap (dokumen Herd memperingatkan port tetap bisa bentrok antar rekan). Versi yang belum terpasang: tawarkan pasang, jangan otomatis diam-diam | **next** — nilai besar, tetapi bergantung pada #7 |
| 9 | **Shim sadar folder**: `php`, `composer`, `node`, `npm` memilih versi dari file proyek (#8), `.php-version`, `.nvmrc`, atau situs yang document root-nya mencakup folder kerja; jatuh ke versi aktif global | Shim mise (https://mise.jdx.dev/dev-tools/shims.html), `herd isolate` + `herd php` (https://herd.laravel.com/docs/windows/advanced-usage/command-line.md), pvm (https://github.com/hjbdev/pvm) | `composer install` di proyek PHP 7.4 tidak lagi memakai PHP 8.3 tanpa sadar. Terminal VS Code ikut benar tanpa tombol "Open terminal" | `env/shims.rs` (shim `.cmd` → memanggil `glint.exe --shim php ...` yang memutuskan versi) | M | Biaya start per panggilan: mise mencatat shim membayar resolusi tiap dijalankan. Jalur `--shim` harus lewat kode stdlib-only tanpa memuat GUI. Shim `.cmd` tidak ditemukan oleh program yang memanggil `php.exe` langsung (IDE, beberapa skrip): pertimbangkan hardlink `glint.exe` sebagai `php.exe` seperti `mise-shim.exe`. Linux/macOS: skrip `sh` atau symlink | **next** — menyelesaikan bug versi yang sering tidak disadari |
| 10 | **Xdebug satu klik per versi PHP** + petunjuk IDE: toggle on/off (off secara default karena memperlambat), tulis blok `zend_extension` + `xdebug.mode`, tampilkan potongan `launch.json` VS Code dan setelan PhpStorm (port 9003) | Herd Xdebug (https://herd.laravel.com/docs/windows/debugging/xdebug.md), `ddev xdebug on|off|toggle` (https://docs.ddev.com/en/stable/users/usage/commands/), Xdebug install wizard (https://xdebug.org/wizard, UNVERIFIED) | Memasang Xdebug di Windows berarti mencocokkan DLL (versi PHP, NTS/TS, VS16/VS17, x64) dengan tangan; sering salah | `env/phpini.rs` + daftar ekstensi di `env/detail.rs`; unduhan lewat `env/fetch.rs` | M | Pemasangan DLL Xdebug sudah ada di gelombang 3; yang baru adalah toggle + petunjuk. Port default Xdebug 3 = 9003 (UNVERIFIED), jangan bentrok dengan basis FastCGI glint (9100+). Toggle = restart pool php-cgi versi itu. Ide lanjutan Herd Pro: nyalakan hanya saat request membawa header Xdebug (butuh dua pool; later) | **next** — dipakai sering, tetapi tidak tiap hari |
| 11 | **Integrasi Mailpit per situs**: tombol "Mail" membuka inbox, tampilkan potongan `.env` (`MAIL_HOST=127.0.0.1`, `MAIL_PORT=1025`), lencana jumlah pesan baru, tombol kosongkan | Mail Herd Pro (`herd mail:*`, https://herd.laravel.com/docs/windows/advanced-usage/command-line.md), `ddev mailpit` (https://docs.ddev.com/en/stable/users/usage/commands/), API Mailpit (https://mailpit.axllent.org/docs/api-v1/, UNVERIFIED) | Email dev tidak terkirim ke alamat nyata; cek email reset password tanpa keluar dari glint | Engine Mailpit (gelombang 2) + kartu situs | S | Jangan membuat UI email sendiri; Mailpit sudah punya. CI3/CI4 memakai config email di file PHP, jadi cukup tampilkan nilai, jangan menulis file proyek | **next** — murah setelah Mailpit terpasang |
| 12 | **Share situs lewat quick tunnel**: tombol "Share" per situs → `cloudflared tunnel --url` dengan Host header situs → URL `trycloudflare.com` disalin + QR; berhenti saat glint keluar | Cloudflare Quick Tunnels (https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/do-more-with-tunnels/trycloudflare/), `herd share` via Expose (https://herd.laravel.com/docs/windows/sites/sharing-sites.md), `ddev share` (ngrok/cloudflared), `valet share-tool` (https://laravel.com/docs/12.x/valet) | Demo ke klien, uji webhook payment gateway, uji di HP, tanpa akun | Engine cloudflared (gelombang 3) + kartu situs | S–M | Quick tunnel **tanpa akun**; batas 200 request bersamaan, tanpa SSE, URL berubah tiap kali, tanpa jaminan uptime. Expose dan ngrok butuh akun/token: jangan jadikan default. Risiko: situs dev terbuka ke internet (lihat #22); `APP_URL` Laravel tidak cocok dengan URL tunnel sehingga aset bisa salah alamat | **next** — nilai jelas, usaha kecil |
| 13 | **Buat proyek satu klik**: Laravel (`composer create-project laravel/laravel`), CodeIgniter 4 (`composer create-project codeigniter4/appstarter`), atau `git clone <url>`; lalu otomatis: situs + DB + `.env` + `composer install` | "New site" Herd (https://herd.laravel.com/docs/windows/sites/managing-sites.md), Local (https://localwp.com/), `herd init` | Proyek baru atau clone dari Git siap dibuka di browser tanpa 6 langkah manual | Halaman Sites (wizard) + #2 + #3 | M | Butuh `git` di PATH (jangan dibundel). Keluaran Composer harus tampil langsung; gagal di tengah harus bisa diulang. Nama paket starter bisa berubah: simpan sebagai data, bukan kode | **next** — enak, tetapi proyek baru jarang dibanding kerja harian |
| 14 | **MCP server** (`glint mcp`, stdio) di atas operasi CLI: daftar situs, versi PHP, start/stop layanan, info koneksi DB, ekor log, snapshot DB | MCP Herd dan daftar tool-nya (https://herd.laravel.com/docs/windows/advanced-usage/ai-integrations.md), MCP FlyEnv (https://github.com/xpf0000/FlyEnv) | Agent (Claude Code, Codex, dll.; halaman AI glint sudah mendaftar klien ini) bisa memeriksa dan mengatur lingkungan tanpa menebak path | `main.rs` + `ui/ai.rs` (tombol "pasang ke klien") | M | JSON-RPC di stdio cukup dengan `serde_json`; tanpa crate baru. Operasi merusak (hapus situs, drop DB, restore) **tidak diekspos** atau wajib konfirmasi di GUI. Jangan pernah mengembalikan password | **next/later** — setelah #7; murah bila CLI sudah rapi |
| 15 | **Cadangkan / pindahkan seluruh setup glint**: ekspor satu arsip (config, daftar situs, `php.ini` per versi, vhost kustom, daftar engine + versi, opsional dump DB); impor di mesin lain mengunduh ulang engine | Folder config Valet "sebaiknya dicadangkan" (https://laravel.com/docs/12.x/valet), Cloud Backups Local (https://localwp.com/), wizard impor glint sendiri | Ganti laptop atau instal ulang Windows tanpa menyusun ulang 57 situs | Wizard di `env/wizard.rs` (sumber impor baru: "arsip glint") | M | Jangan masukkan binary (besar) dan kunci privat CA mkcert (rahasia; buat CA baru di mesin tujuan). Path proyek berbeda antar mesin: beri langkah pemetaan folder. Arsip dibuat dengan `tar.exe` | **later** — penting tetapi jarang dipakai |
| 16 | **Update glint sendiri**: cek rilis, unduh, verifikasi SHA256, ganti exe, mulai ulang | Halaman Updates Herd (https://herd.laravel.com/docs/windows/getting-started/updates.md), `ddev self-upgrade` (hanya mencetak instruksi) | Pengguna tidak tertinggal perbaikan; satu exe mudah diganti | `env/fetch.rs` (unduh + hash sudah ada) | S–M | Windows tidak bisa menimpa exe yang jalan, tetapi bisa di-rename lalu diganti. Butuh tempat rilis dan sebaiknya tanda tangan kode (FlyEnv memakai SignPath gratis untuk open source; tanpa tanda tangan SmartScreen memberi peringatan, UNVERIFIED). Server harus dihentikan rapi dulu atau dibiarkan hidup lewat proses terpisah | **later** — baru berguna saat glint dibagikan ke orang lain |
| 17 | **Profil / grup start**: kumpulan engine + situs + proses bernama ("klien-a", "klien-X") yang dinyalakan bersama | Startup Groups FlyEnv (https://github.com/xpf0000/FlyEnv), `herd.yml` services, `omit_containers` DDEV | Laptop 16 GB: nyalakan hanya yang dibutuhkan proyek hari ini (PHP 7.4 + MySQL, tanpa Redis/PostgreSQL) | `config.rs` + tombol "Start stack" di Environment | S–M | Sebagian sudah tercakup "komponen aktif" + "PHP-CGI mengikuti situs". Bisa diturunkan otomatis dari #8 (situs menyebut layanannya) | **later** — tunggu sampai engine gelombang 2–3 benar-benar banyak |
| 18 | **Pemakaian sumber daya per layanan**: RAM dan CPU per proses di kartu layanan + total stack | Process manager dev (process-compose TUI, UNVERIFIED), keluhan RAM pada tool Electron/Docker | Membuktikan klaim "ringan"; menemukan `queue:work` yang bocor memori | `env/procs.rs` + kartu layanan | S–M | Tanpa crate: Windows `tasklist /FO CSV` (RAM saja), Linux `/proc/<pid>/stat`, macOS `ps`. CPU butuh dua sampel. Crate `sysinfo` lebih rapi tetapi menambah dependency | **later** — bagus dilihat, jarang mengubah keputusan |
| 19 | **DNS wildcard `*.test` (opsional)**: responder DNS kecil di `127.0.0.1:53` yang menjawab semua `*.test` → `127.0.0.1`, plus aturan NRPT `.test` (satu kali UAC); sertifikat wildcard mkcert | dnsmasq di Valet (https://laravel.com/docs/12.x/valet), NRPT `Add-DnsClientNrptRule -Namespace ".test" -NameServers "127.0.0.1"` (https://rewardenv.readthedocs.io/en/latest/configuration/automatic-dns-resolution.html, https://learn.microsoft.com/powershell/module/dnsclient/add-dnsclientnrptrule), Acrylic DNS Proxy (https://mayakron.altervista.org/support/acrylic/Hosts.htm), `use_dns_when_possible` DDEV | Tidak ada UAC tiap tambah situs; subdomain tenant (`a.app.test`) tanpa mendaftar satu per satu | Modul baru di samping `env/hosts.rs`; `hosts` tetap default | L | NRPT hanya **mengarahkan** kueri, jadi harus ada pendengar di port 53. Risiko: port 53 dipakai program lain, VPN/DNS kantor, browser dengan DNS-over-HTTPS melewati resolver sistem (UNVERIFIED per browser). macOS: `/etc/resolver/test` (sudo sekali). Linux: systemd-resolved/NetworkManager berbeda per distro. **Herd di Windows pun masih memakai file `hosts`** lewat service HerdHelper (https://herd.laravel.com/docs/windows/troubleshooting/herdhelper.md) | **later** — mahal dan rapuh; kerjakan hanya bila UAC berulang atau subdomain tenant benar-benar mengganggu |
| 20 | **UAC sekali saja untuk `hosts`**: helper terpasang sekali, sesudahnya perubahan situs tanpa prompt | Service `HerdHelper` (https://herd.laravel.com/docs/windows/troubleshooting/herdhelper.md) | Mengurangi prompt UAC tiap ubah situs (desain sekarang: satu prompt per perubahan) | `env/hosts.rs` + `main.rs --apply-hosts` | M | **Risiko keamanan**: helper ber-hak tinggi yang binary-nya ada di folder yang bisa ditulis user = jalur naik hak akses. Herd menaruh helper di `C:\Program Files`. Dokumen Herd juga mencatat helper sering gagal (antivirus mengunci `hosts`, service tidak jalan). Alternatif murah: kumpulkan perubahan lalu tulis sekali (impor massal sudah satu prompt) | **skip untuk sekarang** — tambah permukaan serangan demi kenyamanan kecil; tinjau lagi bersama #19 |
| 21 | **Situs reverse proxy**: `nama.test` (HTTPS mkcert) → `127.0.0.1:<port>` untuk Vite, Reverb, Node, Mailpit, Adminer | `valet proxy` (https://laravel.com/docs/12.x/valet), `herd proxy` (https://herd.laravel.com/docs/windows/advanced-usage/command-line.md), reverse proxy FlyEnv | Layanan lokal non-PHP mendapat nama dan HTTPS yang sama; menghindari masalah mixed content saat situs HTTPS memanggil Vite/Reverb HTTP | Jenis situs baru di `sites.rs` + template di `env/apache.rs` (`mod_proxy_http`, `mod_proxy_wstunnel`) | S | WebSocket (HMR Vite, Reverb) butuh aturan upgrade. Tidak butuh dependency | **next** — kecil dan langsung terpakai oleh proyek Laravel modern |
| 22 | **Default keamanan**: semua bind `127.0.0.1` (sudah), blok `.env` dan `.git` di vhost (`.git` sudah, tambah `.env`), opsi password root MySQL acak, peringatan saat Share (#12) bila `APP_DEBUG=true`, basic-auth opsional untuk share | Valet membatasi ke `127.0.0.1` (https://laravel.com/docs/12.x/valet), `herd share --basicAuth` (https://herd.laravel.com/docs/windows/sites/sharing-sites.md) | Halaman debug Laravel membocorkan `.env`; tunnel membuka situs dev ke internet | `env/apache.rs`, `env/mysql.rs`, alur Share | S | Password acak bertabrakan dengan kebiasaan `.env` proyek (root tanpa password): jadikan **opsi**, bukan default paksa. Basic-auth di Apache bisa mengganggu webhook | **now (bagian vhost) / next (bagian share)** — murah, mencegah insiden |
| 23 | **Pemberitahuan versi patch**: "PHP 8.3.x terbaru tersedia", perbarui dengan membawa `php.ini` dan ekstensi | `herd php:update` (https://herd.laravel.com/docs/windows/advanced-usage/command-line.md) | PHP patch keamanan tanpa menyusun ulang ini; situs pindah versi otomatis dalam seri yang sama | `env/catalog.rs` + alur upgrade yang sudah ada | S | Situs sebaiknya menyimpan seri (`8.3`), bukan patch (`8.3.32`), supaya upgrade tidak mengubah tiap situs | **next** — kecil; mencegah PHP usang |
| 24 | **Bersihkan jejak / uninstall**: hapus blok `hosts`, entri PATH, shim, CA mkcert, dan (dengan konfirmasi) data | Halaman uninstall Herd (https://herd.laravel.com/docs/windows/troubleshooting/uninstalling.md), `valet uninstall --force` | Kepercayaan: pengguna berani mencoba karena tahu bisa dibersihkan; glint tidak meninggalkan sampah seperti keluhan pada tool lain | Tombol di Doctor (#1) atau Settings | S | Hapus datadir MySQL hanya dengan konfirmasi terpisah. Butuh satu UAC untuk `hosts` | **next** — murah, melengkapi Doctor |
| 25 | **Editor `.user.ini` / variabel env per situs** | `.valet-env.php` (https://laravel.com/docs/12.x/valet), `web_environment` DDEV | Satu situs butuh `memory_limit` atau `upload_max_filesize` lain tanpa mengubah `php.ini` versi itu | Kartu situs; php-cgi sudah membaca `.user.ini`, dan vhost glint sudah memblokirnya dari HTTP | S | `.user.ini` punya cache (`user_ini.cache_ttl`, default 300 detik, UNVERIFIED): tampilkan catatan itu. Variabel env bisa lewat `SetEnv` di vhost | **later** — berguna untuk proyek lama, bukan penghalang |
| 26 | **Workspace per branch**: git worktree → subdomain sendiri (`fitur-x.app.test`) + DB hasil klon | Workspaces Herd (https://herd.laravel.com/docs/windows/sites/workspaces.md) | Mengerjakan dua branch dengan migrasi berbeda secara bersamaan (juga untuk agent AI paralel) | Sites + #3 + #19/hosts | L | Bergantung pada klon DB (#3) dan lebih enak dengan DNS wildcard (#19). Butuh `vendor/` dan `.env` per worktree | **later** — menarik, tetapi baru masuk akal setelah #3 dan #8 |
| 27 | **Dump/insight viewer** (query, job, N+1, `dump()` di jendela terpisah) | Insights/Dumps Herd Pro (`herd insights:*`, https://herd.laravel.com/docs/windows/advanced-usage/command-line.md), Ray (https://myray.app/, UNVERIFIED), Laravel Telescope/Debugbar | Debug tanpa `dd()` di browser | — | L | Butuh menyuntik kode ke proses PHP (auto_prepend / ekstensi) dan memelihara kompatibilitas tiap versi Laravel; tidak berlaku untuk CI | **skip** — Telescope dan Debugbar sudah gratis di dalam proyek; cukup tautan/dokumentasi |

Catatan lintas ide:

- **Urutan teknis**: #7 (CLI) → #8 (file proyek) → #9 (shim sadar folder) → #14 (MCP). Keempatnya
  memakai lapisan operasi yang sama; memisahkan lapisan itu dari UI adalah pekerjaan terbesar.
- **Tanpa dependency baru** kecuali tray (#6). Semua yang lain bisa dengan stdlib, `serde_json`,
  dan alat bawaan OS (`curl`, `tar`, `tasklist`, `reg`), sesuai batasan "ringan" di desain.
- **Tiga OS**: #1, #6, #19, #20 paling berbeda antar OS. Sisanya hampir sama bila path dan
  perintah tetap lewat `env/platform.rs`.

## 2. Keluhan pengguna pada tool sejenis, dan posisi glint

| Tool | Yang dipuji | Yang dikeluhkan (sumber) | Posisi glint |
|---|---|---|---|
| **Laravel Herd (gratis)** | Pasang sekali langsung jalan, PHP/nginx/Node terbundel, CLI lengkap | Di Windows: service gagal start, port API internal harus diganti, kadang butuh admin (https://laracasts.com/discuss/replies/972331); lambat sampai folder dikecualikan dari Defender (dokumen Herd sendiri menyarankannya: https://herd.laravel.com/docs/windows/getting-started/installation.md); `HerdHelper` gagal menulis `hosts` (https://herd.laravel.com/docs/windows/troubleshooting/herdhelper.md); proses sisa membuat Herd tidak mau start (https://herd.laravel.com/docs/windows/troubleshooting/common-issues.md). Memakai nginx, jadi `.htaccess` tidak dibaca (kesimpulan dari dokumen "Nginx Configuration", bukan kutipan keluhan) | Apache + `.htaccess` sama seperti produksi; tanpa service Windows; Doctor (#1) menjawab masalah yang di Herd harus dicari di forum |
| **Herd Pro** | Mail, Insights, Tinker, layanan DB, deteksi Xdebug | MySQL/PostgreSQL/Redis/Mail hanya di Pro, **$99/tahun**, tim $299/tahun untuk 10 lisensi (https://herd.laravel.com/). Keluhan harga dari pengguna: tidak saya temukan sumber yang layak dikutip (UNVERIFIED) | Database, Redis, Mailpit gratis dan versinya bebas. Jangan tiru Insights (#27) |
| **Laragon 7** | Ringan, cepat, akrab bagi pengguna Windows | Sejak v7 tidak gratis: lisensi komersial $49/tahun atau $149 permanen (https://laragon.org/docs/faq.html, https://laragon.org/pricing); popup lisensi yang mengganggu (https://github.com/leokhoa/laragon/discussions/985); utas "no longer free" (https://xenforo.com/community/threads/new-laragon-7-0-4-is-no-longer-free.228899) | Gratis tanpa popup; PHP per situs (Laragon satu versi global); impor Laragon sudah ada |
| **FlyEnv** | Daftar engine sangat lengkap, tiga OS, MCP, Startup Groups | Electron; pemasangan/pembaruan plugin dari market butuh lisensi aktif (https://github.com/xpf0000/FlyEnv); rilis terbaru masih memperbaiki pemakaian memori dan keandalan setup Windows (https://newreleases.io/project/github/xpf0000/FlyEnv/release/v4.17.0). Keluhan spesifik pengguna: tidak ditemukan (UNVERIFIED) | Satu exe ±7 MB tanpa Chromium; tanpa market berlisensi. Tampilkan angka RAM nyata (#18) sebagai bukti |
| **XAMPP** | Dikenal semua orang, satu installer | Satu versi PHP per instalasi (UNVERIFIED, tidak ditemukan sumber pada sesi ini); "MySQL shutdown unexpectedly" dan port 80/3306 bentrok adalah keluhan abadi (https://kinsta.com/blog/xampp-mysql-shutdown-unexpectedly/, https://learn.microsoft.com/en-us/answers/questions/4313992/mysql-server-is-not-starting-in-xampp) | Multi-versi, stop MySQL yang rapi (sudah di desain), cek port dengan nama proses pemakainya |
| **WampServer** | Multi-versi PHP, menu tray | Gagal start karena paket VC++ kurang; harus memasang semua paket 32 dan 64 bit (https://sourceforge.net/p/wampserver/bugs/31, https://bugs.launchpad.net/bugs/1516504) | Doctor memeriksa `vcruntime140.dll` dan memberi tautan unduh resmi |
| **MAMP PRO** | UI matang di macOS | Berbayar: perpanjangan pembaruan €69/tahun (otomatis) atau €99/tahun (https://www.mamp.info/en/mamp-pro/support/purchase-faq/); MAMP PRO 7 hanya macOS, Windows tertinggal di versi 5 (https://www.mamp.info/en/store/); ulasan menyebut harga sebagai hal yang paling tidak disukai (https://www.capterra.com/p/195886/MAMP-PRO/reviews/) | Windows adalah platform utama, bukan anak tiri; gratis |
| **ServBay** | Banyak engine, DNS dan CA sendiri, ada versi Windows | Paket gratis dibatasi 5 situs dan 5 domain; Pro $9.90/bulan atau $59/tahun; Team $399/tahun (https://www.servbay.com/pricing). Ulasan pengguna hampir tidak ada (https://www.g2.com/products/servbay/discuss) | Tanpa batas jumlah situs, tanpa akun |
| **Local (WP Engine)** | Sangat mudah untuk WordPress, Live Links, cadangan cloud | Situs macet di "Starting", konflik port palsu, router gagal start di Windows (https://community.localwp.com/t/i-am-stuck-in-a-port-conflict-loop-and-have-no-idea-what-to-do/51517, https://community.localwp.com/t/regularly-have-sites-that-wont-start/43805); lambat di Windows 10 (https://community.localwp.com/t/local-is-too-slow-with-wordpress-and-windows-10/26348); hanya WordPress | Pesan error port yang menyebut proses dan PID; umum untuk PHP, bukan satu CMS |
| **DDEV** | Config per proyek di repo, snapshot DB, `xdebug on/off`, sama di semua OS | Butuh Docker; di Windows praktis wajib WSL2 dan proyek di filesystem Linux; Mutagen sering salah setel (https://docs.ddev.com/en/stable/users/install/performance/, https://github.com/ddev/ddev/pull/4904, https://docs.docker.com/desktop/features/wsl/best-practices/) | Ambil **idenya** (#3, #8, #10), bukan container-nya. Proyek tetap di `D:\laragon\www` |
| **Lando** | Resep per framework di `.lando.yml` | Masalah kinerja mount Docker Desktop diakui dokumen resminya (https://docs.lando.dev/config/performance.html); laporan WP-Admin 45 detik di Windows 11 (https://github.com/lando/wordpress/issues/31) | Sama dengan DDEV: native, tanpa lapisan file-sharing |
| **Devilbox / Laradock / Sail** | Lingkungan identik antar anggota tim, mirip produksi | Sama-sama bergantung Docker; di Windows berarti WSL2 + beban RAM VM (rincian per tool UNVERIFIED; dasar umum: https://docs.docker.com/desktop/features/wsl/best-practices/) | Untuk laptop 16 GB, glint = proses native yang hanya hidup saat dibutuhkan |
| **Valet / Valet Linux / Valet+** | Sangat ringan (dokumennya menyebut ±7 MB RAM), `park`, `isolate`, `proxy`, `share` | Hanya macOS (Valet resmi), butuh Homebrew; MySQL diserahkan ke DBngin; versi PHP dari Homebrew (https://laravel.com/docs/12.x/valet). Valet Linux dan Valet+ tidak saya buka (UNVERIFIED) | Kesederhanaan Valet + GUI + Windows + database |
| **Takeout** | Layanan (MySQL, Redis, dll.) hidup/mati per perintah, multi-versi di port berbeda | Wajib Docker (https://github.com/tighten/takeout) | Hal yang sama tanpa Docker: engine sebagai data, port per versi |
| **DBngin** | Gratis, native, multi-versi DB, tanpa Docker | Hanya database, tanpa web server atau situs (https://dbngin.com/) | Sudah tercakup; contoh UI "satu baris per server DB" yang baik untuk ditiru |
| **mise / asdf / proto / Volta / fnm / phpenv / phpbrew / pvm** | Versi per folder otomatis | Hanya mengurus versi runtime, bukan server atau situs; shim menambah biaya tiap panggilan (https://mise.jdx.dev/dev-tools/shims.html); pvm hanya Windows x64 dan satu versi aktif global (https://github.com/hjbdev/pvm). asdf, proto, Volta, fnm, phpenv, phpbrew tidak saya buka (UNVERIFIED) | #9 mengambil perilaku "versi mengikuti folder" untuk PHP/Node saja; baca `.nvmrc` dan `.php-version` supaya rukun dengan tool itu |
| **Overmind / Foreman / process-compose / mprocs** | Satu file mendefinisikan semua proses dev | Overmind tidak mendukung Windows (https://github.com/DarthSim/overmind); process-compose dan mprocs: dukungan Windows UNVERIFIED | #4 memberi hal yang sama di GUI, terikat pada situs |
| **Indigo Stack** | (tidak diperiksa) | UNVERIFIED seluruhnya: halaman tidak sempat dibuka; setahu saya hanya macOS | Tidak dijadikan acuan |

## 3. Usulan roadmap

Roadmap ini berjalan **di samping** gelombang engine 1–4 yang sudah ada di desain, bukan
menggantinya. Urutan berdasarkan nilai harian untuk Laravel/CodeIgniter + MySQL di Windows.
Setiap butir harus lulus kriteria uji di Windows dulu; Linux/macOS mengikuti rencana tiga OS.

### Gelombang A — "bisa dipakai tiap hari tanpa Laragon"

1. **Doctor (#1) + blok `.env` di vhost (#22)**
   - Menyalakan Laragon di port 80 lalu membuka Doctor: baris "port 80 dipakai `httpd.exe`
     PID n" muncul, dan hilang setelah Laragon dimatikan + tombol "Periksa lagi".
   - Menghapus blok `# glint-begin…end` dari `hosts` dengan tangan: Doctor menandai merah dan
     menawarkan perbaikan (satu UAC).
   - Menaruh `D:\laragon\bin\php\...` di depan PATH: Doctor melaporkan `php` yang menang bukan
     shim glint, dan menyebut path-nya.
   - `curl -k https://<situs>.test/.env` mengembalikan 403 pada situs yang document root-nya
     salah diarahkan ke root proyek.
2. **Deteksi framework saat tambah situs (#2)**
   - Memilih folder proyek Laravel atau CI4: document root terisi `…\public`; proyek CI3:
     root proyek; folder tanpa penanda: tidak diubah. Unit test untuk tiap bentuk.
   - Pengguna tetap bisa mengganti nilainya sebelum menyimpan.
3. **Alat database (#3)**
   - Buat database `uji_a` + user dari UI; `mysql -u <user> -p uji_a -e "select 1"` berhasil.
   - Impor berkas `.sql`, `.sql.gz`, dan `.zip` berisi satu `.sql` menghasilkan jumlah tabel
     yang sama; berkas rusak menghasilkan pesan gagal dan database tidak setengah terisi tanpa
     pemberitahuan.
   - Snapshot `uji_a` → ubah data → restore: data kembali; snapshot tampil dengan nama, waktu,
     dan ukuran; restore meminta konfirmasi.
   - Tidak ada password yang tertulis di log atau di argumen proses yang terlihat di Task
     Manager.
4. **Proses per situs (#4)**
   - Situs dengan `php artisan queue:work` dan `npm run dev`: Start situs menyalakan keduanya
     dengan PHP/Node milik situs (dibuktikan dari keluaran `php -v` di log proses).
   - Membunuh `queue:work` dari Task Manager: hidup lagi dalam ≤5 detik; setelah 5 kali gagal
     beruntun berhenti dengan status "gagal".
   - Stop situs: tidak ada `node.exe` atau `php.exe` yatim (dicek lewat Doctor).
5. **Log viewer Laravel/CI (#5)**
   - Membuka log 100 MB: tampil dalam <1 detik, RAM glint naik <50 MB.
   - `Log::error('x')` di tinker muncul dalam ≤2 detik tanpa klik; filter "error" menyembunyikan
     level lain; pencarian menemukan teks di semua file log situs itu.
   - Stack trace terlipat secara default dan bisa dibuka.
6. **Tray + mode latar + start saat login (#6)** (butuh persetujuan: mengubah bukan-tujuan v1)
   - Menutup jendela: situs tetap terbuka di browser; ikon tray ada; klik ikon mengembalikan
     jendela.
   - "Keluar" dari tray menghentikan MySQL dengan rapi (log MySQL tidak memuat crash recovery
     pada start berikutnya).
   - Opsi "jalan saat login" aktif: setelah login ulang, stack hidup tanpa jendela. Opsi mati:
     entri `Run` terhapus.
   - Ukuran exe dan RAM idle dicatat sebelum/sesudah; kenaikan RAM idle ≤10 MB.

### Gelombang B — "bisa diulang dan diotomasi"

1. **CLI pendamping (#7)**
   - `glint site add D:\laragon\www\demo --php 8.3 --https` lalu `glint site list --json`
     memuat situs itu, dan GUI yang sedang terbuka menampilkannya dalam ≤2 detik.
   - Menjalankan CLI dan GUI bersamaan 20 kali tidak merusak `config.conf`.
   - `cargo build --no-default-features` tetap tanpa dependency; `glint -lah` tidak berubah.
   - Kode keluar bukan nol + pesan jelas saat gagal.
2. **File proyek + `glint up` / `glint init` (#8)**
   - `glint init` di proyek yang sudah jadi situs menghasilkan file tanpa path absolut dan
     tanpa rahasia.
   - Di mesin (atau root glint) bersih: `glint up` membuat situs, sertifikat, entri `hosts`,
     dan proses; bila versi PHP belum ada, menawarkan pasang.
   - `glint up` kedua kali tidak mengubah apa pun (idempoten).
3. **Shim sadar folder (#9)**
   - Di proyek PHP 7.4: `php -v` → 7.4; di proyek 8.3: 8.3; di luar proyek: versi aktif.
     Sama untuk `composer` dan, setelah Node terpasang, `node` dengan `.nvmrc`.
   - Tambahan waktu `php -v` lewat shim dibanding langsung ≤30 ms (rata-rata 20 kali).
   - Terminal VS Code yang dibuka dari folder proyek mendapat versi yang benar tanpa tombol
     khusus.
4. **Xdebug satu klik + petunjuk IDE (#10)**
   - Toggle on pada PHP 8.3: `php -v` menampilkan "with Xdebug"; breakpoint VS Code di route
     Laravel berhenti memakai potongan `launch.json` yang ditampilkan glint.
   - Toggle off: baris Xdebug hilang dari `php -v`; waktu respons halaman kembali seperti
     sebelum on.
   - PHP 7.4 dan 8.3 bisa berbeda statusnya.
5. **Reverse proxy (#21) + Mailpit per situs (#11)**
   - `vite.demo.test` (HTTPS) meneruskan ke `127.0.0.1:5173`, HMR lewat WebSocket bekerja.
   - Email dari `Mail::raw(...)` muncul di Mailpit; lencana di kartu situs bertambah; tombol
     "Mail" membuka inbox.
6. **Share lewat quick tunnel (#12) + pengaman (#22)**
   - Klik Share: URL `https://….trycloudflare.com` muncul ≤15 detik, dan membukanya dari HP
     (jaringan seluler) menampilkan situs yang benar, bukan situs default Apache.
   - Bila `.env` memuat `APP_DEBUG=true`, muncul peringatan sebelum tunnel dibuka.
   - Stop Share atau keluar glint: proses `cloudflared` hilang.

### Gelombang C — "dibagikan dan dirawat"

1. **MCP server (#14)**
   - Klien MCP melihat tool: daftar situs, versi PHP, status layanan, info koneksi DB (tanpa
     password), ekor log; `tools/list` dan satu `tools/call` lulus uji otomatis lewat stdio.
   - Tidak ada tool yang menghapus situs, men-drop database, atau me-restore snapshot.
2. **Cadangkan / pindahkan setup (#15)**
   - Ekspor → root glint kosong → impor: semua situs, `php.ini`, dan versi engine kembali
     (engine diunduh ulang); arsip tidak memuat kunci CA mkcert maupun password.
   - Langkah pemetaan folder bekerja saat `D:\laragon\www` menjadi `E:\www`.
3. **Pemberitahuan versi patch (#23) + bersihkan jejak (#24)**
   - Katalog memuat patch lebih baru: muncul tanda; upgrade membawa `php.ini`, ekstensi, dan
     situs tetap jalan tanpa disunting.
   - "Bersihkan jejak": blok `hosts`, entri PATH, dan shim hilang; data MySQL baru dihapus
     setelah konfirmasi kedua.
4. **Update glint sendiri (#16)**
   - Dengan server rilis tiruan: versi baru terdeteksi, hash salah ditolak, hash benar
     mengganti exe, dan glint hidup lagi dengan stack yang sama.
5. **Profil / grup start (#17) + pemakaian sumber daya (#18)**
   - Profil "klien-a" menyalakan hanya PHP 7.4/8.3 + Apache + MySQL; Redis dan PostgreSQL tetap
     mati.
   - Kartu layanan menampilkan RAM tiap proses; angkanya berselisih ≤10% dari Task Manager.
6. **DNS wildcard opsional (#19)** — hanya bila masih diinginkan setelah butir lain
   - Dengan opsi aktif: `nslookup apa-saja.test` → `127.0.0.1` tanpa entri `hosts`; menambah
     situs tidak memunculkan UAC.
   - Opsi mati: aturan NRPT terhapus dan resolusi kembali lewat `hosts`.
   - Diuji dengan VPN menyala dan dengan Chrome + Firefox; hasilnya dicatat.

## 4. Jangan dibuat

| Yang tidak dibuat | Alasan |
|---|---|
| Mode Docker/container, atau integrasi Sail/DDEV | Seluruh nilai glint adalah native dan ringan; keluhan terbesar DDEV/Lando di Windows justru lapisan Docker (bagian 2) |
| Engine sebagai Windows service | Butuh admin, meninggalkan sisa saat uninstall, dan menjadi sumber kegagalan utama Herd (`HerdHelper`). Tray + start saat login (#6) sudah cukup |
| Helper ber-hak tinggi permanen untuk `hosts` (#20) | Jalur naik hak akses bila binary ada di folder user; manfaatnya hanya menghemat prompt UAC |
| DNS wildcard sebagai default | Rapuh terhadap VPN, DoH, dan port 53; `hosts` terbukti cukup (Herd Windows juga memakainya) |
| Server relay tunnel sendiri, atau Expose/ngrok sebagai default | Butuh akun/token dan infrastruktur; quick tunnel Cloudflare gratis tanpa akun |
| Insights/Dumps/Ray tiruan (#27), profiler sendiri | Harus menyuntik kode ke PHP dan mengikuti tiap versi framework; Telescope, Debugbar, dan Xdebug sudah ada dan gratis |
| UI email sendiri, klien database sendiri | Mailpit dan DBX sudah melakukannya; glint cukup meluncurkan dan menautkan |
| "Studio" AI / editor kode di dalam glint | Herd dan FlyEnv menuju ke sana; itu produk lain. Halaman AI glint cukup meluncurkan klien, dan MCP (#14) memberi konteks |
| Market plugin, lisensi, akun, telemetri, sinkron cloud | Sumber keluhan pada Laragon 7, ServBay, FlyEnv; bertentangan dengan posisi "gratis, lokal" |
| Situs otomatis dari folder (`park`) | Pengguna sudah memutuskan situs dibuat manual. Yang boleh nanti: "pindai folder → daftar centang", bukan otomatis |
| Menulis `.env` atau config proyek secara otomatis | Herd melakukannya (dengan cadangan `.env.herd-services.bak`), tetapi untuk CI config ada di file PHP dan risiko merusak proyek nyata. Tampilkan nilai + tombol salin |
| Akses LAN secara default | Bertentangan dengan keputusan bind `127.0.0.1`; uji di HP cukup lewat Share (#12) |
| Penjadwal dump berkala | Butuh glint selalu hidup dan menumpuk berkas diam-diam. Gantinya: snapshot otomatis **sebelum** operasi berisiko (impor, restore, upgrade MySQL) |
| Konversi `.htaccess` → Nginx/Caddy | Tidak akan pernah setara; desain sudah memutuskan `.htaccess` hanya di Apache |
| Crate YAML/TOML hanya demi file proyek | Melanggar batasan ringan; parser `key = value` atau `serde_json` cukup |
| Fitur khusus WordPress ala Local (blueprint, push/pull hosting) | Di luar pekerjaan pengguna (Laravel/CodeIgniter) |

## Lampiran: yang belum terverifikasi

Butir berikut ditulis dari ingatan atau kesimpulan; halamannya tidak dibuka pada sesi ini.

- Indigo Stack (seluruhnya); Valet Linux dan Valet+; Devilbox, Laradock, Sail (rincian);
  asdf, proto, Volta, fnm, phpenv, phpbrew.
- Dukungan Windows process-compose dan mprocs; isi API Mailpit; Ray (harga, fitur); SPX
  (ketersediaan DLL Windows) — karena itu SPX tidak dimasukkan ke tabel.
- Xdebug: penamaan DLL, port default 9003, alamat wizard.
- XAMPP hanya satu versi PHP per instalasi; perilaku SmartScreen untuk exe tanpa tanda tangan.
- Kecocokan crate `tray-icon` dengan eframe 0.36.2; perilaku DoH tiap browser terhadap
  aturan NRPT; nilai default `user_ini.cache_ttl`.
- Keluhan pengguna tentang harga Herd Pro dan keluhan spesifik tentang FlyEnv: pencarian
  tidak mengembalikan sumber yang layak dikutip; yang tercantum hanya harga dan syarat resmi.
- Path log CodeIgniter per versi (konvensi framework, belum dicek ke dokumen resminya).
- Halaman Herd untuk "Managing Sites", "Updates", "Uninstalling", dan "Supported Frameworks"
  dikutip dari daftar isi dokumen (https://herd.laravel.com/docs/llms.txt); isinya tidak dibaca.
