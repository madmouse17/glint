# Panduan uji manual glint di Linux dan macOS

Tanggal: 2026-12-02. Untuk build setelah v0.2.0 yang memuat lapisan `platform` lintas OS.

Semua yang ada di sini **belum pernah dijalankan** di Linux atau macOS sungguhan. Dari Windows hanya
`cargo check` untuk `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin` dan
test unit murni yang bisa dibuktikan. Panduan ini adalah uji pertama di mesin nyata. Catat hasil
setiap langkah (lolos/gagal + potongan keluaran) di bagian "Lembar hasil" paling bawah.

Aturan selama uji:

- Jalankan glint sebagai user biasa, **bukan** root/sudo.
- glint sendiri tidak pernah menjalankan `sudo`. Setiap perintah `sudo` di panduan ini Anda yang
  mengetik, dan hanya bila langkahnya memintanya.
- Pakai data root bawaan, atau data root uji terpisah (Settings > data folder) agar mudah dihapus:
  Linux `~/.local/share/glint`, macOS `~/Library/Application Support/glint`.
- Port bawaan: Apache 8080/8443, MySQL 3306, PHP FastCGI basis 9100 (PHP 8.4 = 9100 + 84×10 = 9940).
  Bila MySQL sistem sudah memakai 3306, ganti port MySQL glint di halaman Ports dulu.

---

## 0. Persiapan

### 0.1 Linux (Debian/Ubuntu; padanan distro lain di tabel)

```sh
uname -m                      # harus x86_64 atau aarch64
cat /etc/os-release | head -3
sudo apt install -y build-essential curl xz-utils unzip zenity libnss3-tools
# Rust (bila belum ada)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

| Kebutuhan | Debian/Ubuntu | Fedora | Arch | openSUSE |
|---|---|---|---|---|
| unduh/ekstrak | `curl xz-utils unzip` | `curl xz unzip` | `curl xz unzip` | `curl xz unzip` |
| dialog file | `zenity` (atau `kdialog`) | `zenity` | `zenity` | `zenity` |
| trust CA browser | `libnss3-tools` | `nss-tools` | `nss` | `mozilla-nss-tools` |
| Apache | `apache2` | `httpd mod_ssl` | `apache` | `apache2` |
| MySQL tarball | `libaio1t64 libnuma1` (lama: `libaio1`) | `libaio numactl-libs` | `libaio numactl` | `libaio1 libnuma1` |

### 0.2 macOS

```sh
uname -m                      # arm64 atau x86_64
sw_vers
xcode-select --install        # bila belum ada compiler
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

### 0.3 Build dan jalankan

```sh
git clone <repo glint> && cd glint      # atau salin worktree ini
cargo test                              # harus hijau; catat jumlah passed/ignored
cargo build --release
./target/release/glint --ui
```

Harapan: test baru untuk Linux/macOS (`platform::tests::*`, `shims::tests::profile_*`,
`apache::tests::unix_httpd_conf`, `apache::tests::fpm_vhost`, `phpini::tests::fpm_and_static_ini`,
`mysql::tests::unix_ini_has_own_socket`, `engines::tests::unix_rows`,
`import::db::tests::snapshot_copies_without_pid_and_cleans_up`, `procs::tests::*`) lolos.
Beberapa test lama memakai path gaya Windows (`D:\...`) dan belum pernah dijalankan di Unix; bila
ada yang gagal, salin nama test dan pesan panic-nya ke lembar hasil, lalu lanjutkan (test murni
tidak memblokir uji GUI). Jendela glint terbuka.

Siapkan terminal kedua untuk pengecekan. Variabel yang dipakai di bawah:

```sh
G=~/.local/share/glint                          # Linux
G="$HOME/Library/Application Support/glint"     # macOS
```

---

## 1. PHP (static-php-cli, php-fpm + CLI)

1. Environment > PHP > **Install…**, pilih 8.4 (atau versi terbaru yang ditawarkan).
2. Tunggu progres: `downloading … %`, `extracting`, lalu `downloading php-8.4.x-cli-…tar.gz`.

Cek:

```sh
ls -l "$G"/apps/php-8.4.*/
# harus ada: php (rwxr-xr-x), php-fpm (rwxr-xr-x), php.ini
"$G"/apps/php-8.4.*/php -v            # PHP 8.4.x (cli) ... 
"$G"/apps/php-8.4.*/php-fpm -v        # PHP 8.4.x (fpm-fcgi) ...
"$G"/apps/php-8.4.*/php -m | grep -E 'pdo_mysql|mbstring|intl|openssl'
head -3 "$G"/apps/php-8.4.*/php.ini   # "; glint php.ini for a static PHP build ..."
```

3. Buka detail PHP > **Extensions**.
   Harapan: daftar abu-abu "xxx (built-in)", tidak bisa dicentang, dengan keterangan
   "Built into this PHP build; they cannot be switched on or off here."

Yang **tidak** tersedia (sesuai rancangan): PHP 7.4, on/off ekstensi, xdebug, pdo_sqlite.

---

## 2. Apache (httpd sistem)

### 2.1 Tanpa Apache terpasang (uji pesan)

1. Pastikan belum ada Apache: `ls /usr/sbin/apache2 /usr/sbin/httpd 2>&1`.
2. Environment > Apache > **Install…**.
   Harapan: error yang memuat perintah pasang yang **tepat untuk distro Anda**, misalnya
   `run sudo apt install apache2 && sudo systemctl disable --now apache2` (Fedora:
   `sudo dnf install httpd mod_ssl`, Arch: `sudo pacman -S apache`, openSUSE:
   `sudo zypper install apache2`, macOS tanpa Homebrew httpd: memakai `/usr/sbin/httpd` bila ada,
   kalau tidak `brew install httpd`). glint tidak menjalankan perintah itu sendiri.

### 2.2 Dengan Apache terpasang

```sh
sudo apt install apache2 && sudo systemctl disable --now apache2     # Debian/Ubuntu
```

1. Klik **Install…** lagi. Progres: `linking the system install`.

Cek:

```sh
ls -l "$G"/apps/apache-*/bin/httpd "$G"/apps/apache-*/modules
# httpd -> /usr/sbin/apache2 (atau /usr/sbin/httpd, /opt/homebrew/bin/httpd)
# modules -> /usr/lib/apache2/modules (Fedora /usr/lib64/httpd/modules, macOS /usr/libexec/apache2)
cat "$G"/apps/apache-*/glint-system.txt
```

Harapan: nama folder `apache-<versi asli>`, mis. `apache-2.4.58` (dibaca dari `httpd -v`).

macOS: urutan yang dicoba `/opt/homebrew/bin/httpd`, `/usr/local/bin/httpd`, `/usr/sbin/httpd`.
Catat mana yang terpilih dan apakah `/usr/libexec/apache2/mod_proxy_fcgi.so` ada.

---

## 3. MySQL 8.4

1. Environment > MySQL > **Install…** (Linux x86_64: tarball minimal ±80 MB; aarch64: ±824 MB;
   Intel Mac: 8.4.11).
2. Linux sebelum setup: `ldconfig -p | grep -E 'libaio|libnuma'`.
3. Klik **Set up**, isi password root.

Harapan:

- Bila `libaio.so.1` tidak ada tapi `libaio.so.1t64` ada (Ubuntu 24.04+/Debian 13), glint membuat
  symlink sendiri, tanpa root:
  ```sh
  ls -l "$G"/apps/mysql-*/lib/private/libaio.so.1    # -> /usr/lib/x86_64-linux-gnu/libaio.so.1t64
  ```
- Bila libaio/libnuma sama sekali tidak ada: error "…/bin/mysqld needs libaio.so.1, libnuma.so.1
  from the system: run `sudo apt install libaio1t64 libnuma1 || …`". Pasang, lalu Set up lagi.
- Setelah setup: status MySQL `running`.

```sh
grep -E 'socket|port|bind' "$G"/data/my-*.ini
# socket="…/data/mysql-8.4.x.sock"  port=3306  bind-address=127.0.0.1
ss -ltnp | grep 3306            # macOS: lsof -iTCP:3306 -sTCP:LISTEN
"$G"/apps/mysql-*/bin/mysql -uroot -p -h127.0.0.1 -e 'SELECT VERSION();'
```

4. Klik **Stop**. Harapan: berhenti dalam beberapa detik (shutdown bersih), `ss -ltnp | grep 3306`
   kosong, log `"$G"/logs/mysql-*.log` berakhir dengan "Shutdown complete".

---

## 4. Site, start/stop stack, dan hosts

### 4.1 Tambah site

```sh
mkdir -p ~/glint-demo/public
printf '<?php echo "ok ", PHP_VERSION, " ", php_sapi_name();\n' > ~/glint-demo/public/index.php
printf 'RewriteEngine On\nRewriteRule ^halo$ index.php [L]\n' > ~/glint-demo/public/.htaccess
```

1. Sites > **Add site**. Klik **Browse** untuk folder.
   Harapan Linux: dialog zenity/kdialog terbuka; batal = tidak ada error. Tanpa zenity/kdialog:
   pesan "No file dialog available: type the path, or run `sudo apt install zenity`" dan kolom
   teks tetap bisa diisi manual. macOS: dialog "choose folder" bawaan.
2. Host `demo.test`, PHP 8.4, web server Apache, simpan.

### 4.2 Hosts (elevasi)

Saat menyimpan site, glint menulis blok `# glint-begin … # glint-end` di `/etc/hosts`.

Harapan Linux: muncul dialog password polkit (pkexec). Setelah diisi:

```sh
grep -A3 'glint-begin' /etc/hosts      # 127.0.0.1 demo.test
ls -l /etc/hosts                       # mode dan pemilik TIDAK berubah (biasanya -rw-r--r-- root)
ls -Z /etc/hosts 2>/dev/null           # (Fedora/SELinux) label tetap etc_t
ls -l /etc/hosts.glint.bak             # cadangan sebelum perubahan
```

Uji variasi:

- Batalkan dialog polkit. Harapan: error "cancelled", `/etc/hosts` tidak berubah.
- Tanpa pkexec (mis. `sudo apt remove policykit-1` di VM, atau jalankan glint lewat SSH tanpa
  agen polkit): harapan error berisi perintah persis
  `sudo '<path glint>' '--apply-hosts' '<file>'`. Jalankan perintah itu di terminal, lalu
  `grep glint-begin /etc/hosts`.

macOS: dialog administrator macOS ("glint wants to make changes"). Cek `grep -A3 glint-begin /etc/hosts`.

### 4.3 Start/stop

1. Klik **Start** stack.

```sh
ps -o pid,pgid,comm -u "$USER" | grep -E 'php-fpm|apache2|httpd|mysqld'
# php-fpm: 1 master + 1–4 worker, PGID sama; httpd/apache2: parent + anak, PGID sama
ss -ltnp | grep -E '8080|9940'          # macOS: lsof -iTCP -sTCP:LISTEN | grep -E '8080|9940'
cat "$G"/conf/php/8.4.*/php-fpm.conf    # listen = 127.0.0.1:9940, pm = dynamic, pm.max_children = 4
grep -E 'PidFile|LoadModule mpm|TypesConfig|ServerRoot' "$G"/conf/apache/httpd.conf
curl -s -H 'Host: demo.test' http://127.0.0.1:8080/        # ok 8.4.x fpm-fcgi
curl -s http://demo.test:8080/halo                         # ok 8.4.x fpm-fcgi (lewat .htaccess)
```

2. Klik **Stop** stack.

```sh
pgrep -fa 'php-fpm|apache2|httpd' | grep -v grep     # harus kosong (proses glint)
ls "$G"/logs/*.pid 2>/dev/null                        # tidak ada php-*/apache pid tertinggal
```

3. Uji adopsi: Start stack, tutup glint (jendela), buka lagi.
   Harapan: glint menutup layanan saat keluar (Drop). Bila glint di-kill paksa (`kill -9 <pid glint>`)
   lalu dibuka lagi, status stack tetap `Running` (pid diadopsi) dan **Stop** menghentikannya.

4. Uji error: matikan stack, jalankan `python3 -m http.server 8080` di terminal lain, Start stack.
   Harapan: pesan "127.0.0.1:8080 is not available …", tidak ada proses PHP yang tertinggal.

### 4.4 HTTPS (mkcert)

1. Environment > mkcert > Install. `ls -l "$G"/apps/mkcert/mkcert` harus executable.
2. Edit site demo.test, centang SSL, simpan, Start.
3. Banner "glint's local CA is not trusted yet" > **Install CA**.

Harapan Linux:

- Tanpa certutil: error "Trusting the CA in Chrome and Firefox needs certutil: run `sudo apt install libnss3-tools`".
- Dengan certutil: tidak ada prompt sudo; banner hilang.
  ```sh
  certutil -d sql:$HOME/.pki/nssdb -L | grep mkcert     # mkcert development CA …
  ```
- Arahkan kursor ke teks banner (sebelum Install): tooltip berisi perintah satu kali untuk store
  sistem (curl/PHP), mis. `sudo cp '…/certs/ca/rootCA.pem' /usr/local/share/ca-certificates/glint-rootCA.crt && sudo update-ca-certificates`.
- Buka `https://demo.test:8443/` di Chrome/Firefox (tutup dan buka lagi browsernya): tanpa peringatan.

Harapan macOS: macOS meminta password untuk mengubah trust; setelahnya
`security verify-cert -c "$G/certs/ca/rootCA.pem"` mencetak "...certificate verification successful."
dan Safari/Chrome membuka `https://demo.test:8443/` tanpa peringatan.

---

## 5. Terminal dengan PATH glint

1. Sites > demo.test > **Terminal** (atau tombol Terminal di halaman Environment).

Harapan Linux: jendela terminal terbuka di `~/glint-demo` (atau folder site). Urutan yang dicoba:
`$GLINT_TERMINAL`, `$TERMINAL`, `x-terminal-emulator`, `kgx`, `ptyxis`, `gnome-terminal`, `konsole`,
`xfce4-terminal`, `kitty`, `alacritty`, `wezterm`, `foot`, `tilix`, `xterm`.

Di terminal itu:

```sh
pwd                 # folder site
which php           # …/glint/apps/php-8.4.x/php
php -v
echo "$PHPRC"       # …/apps/php-8.4.x  (php CLI membaca php.ini glint)
php --ini           # Loaded Configuration File: …/apps/php-8.4.x/php.ini
which composer mysql
ls /tmp/glint-shell-* 2>/dev/null   # kosong: skrip menghapus dirinya sendiri
```

Uji minimal di GNOME Terminal dan Konsole (kalau ada keduanya). Untuk memaksa terminal tertentu:
`GLINT_TERMINAL=konsole ./target/release/glint --ui`.

macOS: Terminal.app terbuka (lewat file `.command`, tanpa izin Automation). Perintah yang sama.
iTerm: `GLINT_TERMINAL=iTerm ./target/release/glint --ui`.

---

## 6. Shim dan PATH pengguna

1. Environment > tombol shim/PATH (opt-in, "Add to PATH").

```sh
ls -l "$G"/bin/        # php, php-fpm, composer, mysql, mysqldump, mysqladmin, mkcert, hurl … (rwxr-xr-x)
head -3 "$G"/bin/php   # #!/bin/sh / export PHPRC="…" / exec "…/php" "$@"
grep -n 'glint' ~/.profile ~/.bash_profile ~/.bashrc ~/.zprofile ~/.zshrc ~/.config/fish/conf.d/glint.fish 2>/dev/null
```

Harapan:

- `~/.profile`: `export PATH="…/glint/bin":"$PATH" # glint`
- `~/.bash_profile` hanya bila file itu sudah ada; `~/.bashrc` hanya bila ada dan tidak memuat `.profile`;
  `~/.zprofile` (selalu di macOS, di Linux bila sudah ada); `~/.zshrc` bila ada;
  fish: `~/.config/fish/conf.d/glint.fish` berisi `set -gx PATH '…/glint/bin' $PATH # glint`
  (hanya bila `~/.config/fish` ada).
- Buka terminal **baru** (Linux: logout/login untuk sesi desktop): `which php` = `…/glint/bin/php`;
  `php -v`, `composer -V`, `mysql --version` jalan.
- Klik lagi untuk mematikan: baris `# glint` hilang dari semua file, isi lain tidak berubah
  (bandingkan dengan `cp ~/.profile /tmp/profile.before` sebelum uji).

---

## 7. Impor database (datadir disalin dulu)

Tujuan: memastikan sumber **tidak pernah berubah**.

```sh
# Siapkan sumber: datadir MySQL lain yang SEDANG MATI, mis. salinan dari mesin Windows/Laragon
# atau buat sendiri:
S=~/import-src; mkdir -p $S
"$G"/apps/mysql-*/bin/mysqld --no-defaults --initialize-insecure --datadir=$S/data --console
"$G"/apps/mysql-*/bin/mysqld --no-defaults --datadir=$S/data --port=3399 --bind-address=127.0.0.1 --socket=$S/s.sock --console &
sleep 8
"$G"/apps/mysql-*/bin/mysql -uroot -h127.0.0.1 -P3399 -e "CREATE DATABASE proyek_a; CREATE TABLE proyek_a.t(id INT PRIMARY KEY); INSERT INTO proyek_a.t VALUES (1),(2),(3);"
"$G"/apps/mysql-*/bin/mysqladmin -uroot -h127.0.0.1 -P3399 shutdown
find $S/data -type f -exec sha256sum {} + | sort -k2 > /tmp/before.txt   # macOS: shasum -a 256
```

1. Selama server sumber masih jalan, coba impor: harapan "This data dir is in use; stop the source MySQL first."
2. Setelah mati: Import wizard > pilih datadir `~/import-src/data` > teks wizard menyebut
   "The data dir is copied first … the original is never modified." > List databases > `proyek_a` > Import.

Harapan progres: `copying datadir (N MB) to …/glint/tmp/import-<pid>-<n>; the original is not modified`,
`starting a temporary mysqld on the copy`, `importing proyek_a`, `imported proyek_a`,
`stopping the temporary mysqld and deleting the copy`.

```sh
find $S/data -type f -exec sha256sum {} + | sort -k2 > /tmp/after.txt
diff /tmp/before.txt /tmp/after.txt && echo SAMA          # harus SAMA
ls "$G"/tmp/                                             # kosong (salinan dihapus)
ls ${XDG_RUNTIME_DIR:-/tmp}/glint-import-*.sock 2>/dev/null   # kosong
"$G"/apps/mysql-*/bin/mysql -uroot -p -h127.0.0.1 -e 'SELECT COUNT(*) FROM proyek_a.t'   # 3
```

3. Uji ruang disk (opsional): impor dari datadir yang lebih besar dari sisa disk. Harapan:
   "Not enough free space to copy the data dir to …: need X MB (data dir Y MB + 10%), Z MB free".
4. Uji batal: tutup wizard saat `copying datadir`. Harapan: `ls "$G"/tmp/` kosong setelah beberapa
   detik; bila glint di-kill di tengah impor, folder `import-*` dihapus saat glint dibuka lagi.
5. Mode "Running server" (koneksi ke server yang sedang jalan): impor `proyek_a` lewat
   127.0.0.1:3399. Harapan tidak ada error PROCESS privilege / GTID (dump memakai
   `--no-tablespaces --loose-set-gtid-purged=OFF --single-transaction`).

---

## 8. Hurl, DBX, Composer

```sh
# Hurl (Linux butuh libxml2.so.2 dan libcurl.so.4 sistem)
ls -l "$G"/apps/hurl-*/hurl          # symlink -> bin/hurl
"$G"/apps/hurl-*/hurl --version
# DBX
ls "$G"/apps/dbx-*/                  # Linux: DBX + squashfs-root/ (AppImage sudah dihapus)
                                     # macOS: DBX + DBX.app/
cat "$G"/apps/dbx-*/DBX              # #!/bin/sh exec "$(dirname "$0")/squashfs-root/AppRun" "$@"
# Composer
"$G"/bin/composer -V
```

Database page > Open DBX: jendela DBX terbuka (jendela terpisah; embed tidak ada di Linux/macOS).
Catat apakah `"$G"/data/dbx/` terisi (DBX_DATA_DIR dihormati atau tidak).

---

## 9. Cek update

Settings/About > **Check for updates**. Harapan: membaca rilis GitHub, memilih aset
`glint-…-linux-x86_64` / `…-macos-aarch64` (bila rilis menyediakannya), atau pesan jelas bila aset
untuk OS ini belum ada. Jangan memasang update dari build uji kecuali memang ingin.

---

## 10. Kill grup proses (uji kasar)

```sh
# Start stack, lalu:
P=$(cat "$G"/logs/php-8.4.*-0.pid); ps -o pid,pgid,comm -g $P
# Stop dari glint, lalu:
ps -o pid,comm -g $P            # kosong: master + semua worker ikut berhenti
```

---

## 11. Bila ada yang gagal

Kumpulkan:

```sh
tail -50 "$G"/logs/apache-error.log "$G"/logs/php-*-0.log "$G"/logs/mysql-*.log
"$G"/apps/apache-*/bin/httpd -d "$G"/conf/apache -f "$G"/conf/apache/httpd.conf -t -DFOREGROUND
ldd "$G"/apps/mysql-*/bin/mysqld | grep 'not found'
```

Kasus yang sudah diperkirakan:

| Gejala | Kemungkinan | Tindakan |
|---|---|---|
| httpd: "Cannot load …/mod_xxx.so" | modul ada di paket terpisah (Fedora `mod_ssl`) | pasang paket modul |
| httpd: "AH00534: No MPM loaded" | MPM tidak ditemukan di folder modul | catat isi `ls modules/ \| grep mpm` |
| SELinux menolak httpd membaca `~` (Fedora) | konteks home | catat `ausearch -m avc -ts recent`; belum ditangani glint |
| `php-fpm` keluar langsung | port FastCGI terpakai | ganti basis FastCGI di halaman Ports |
| `mysqld: error while loading shared libraries: libaio.so.1` | libaio tidak ada | perintah di langkah 3 |
| Terminal tidak muncul | terminal di luar daftar | `GLINT_TERMINAL=<nama>` |

---

## Lembar hasil

| # | Uji | Linux (distro/versi) | macOS (versi/arsitektur) | Catatan |
|---|---|---|---|---|
| 0 | `cargo test` | | | |
| 1 | PHP install + php -v + php-fpm -v + Extensions built-in | | | |
| 2.1 | Apache tidak ada: perintah pasang benar | | | |
| 2.2 | Apache sistem ter-link | | | |
| 3 | MySQL install, libaio, setup, stop bersih | | | |
| 4.1 | Add site + dialog folder | | | |
| 4.2 | hosts: pkexec/osascript, mode/label tetap, batal, tanpa pkexec | | | |
| 4.3 | Start/stop, curl index.php + .htaccess, adopsi, port terpakai | | | |
| 4.4 | HTTPS + Install CA (NSS / keychain) | | | |
| 5 | Terminal + PATH + PHPRC | | | |
| 6 | Shim + PATH pengguna (bash/zsh/fish), matikan lagi | | | |
| 7 | Impor datadir: hash sumber SAMA, tmp kosong, batal, Running mode | | | |
| 8 | Hurl, DBX, Composer | | | |
| 9 | Cek update | | | |
| 10 | Kill grup proses | | | |
