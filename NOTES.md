# glint — catatan lanjutan (2026-11-29)

Workspace GUI Rust/eframe + CLI `ls` setara GNU coreutils. Proyek ini di-push publik dari `/home/madmouse/Downloads/glint`.

## Status terverifikasi

- CLI: flag `-a -A -l -h -r -t -S -R -d -1 --help`; 20 kombinasi paritas byte-identik dengan `/usr/bin/ls` (fixture `/tmp/glint-fixture`). `-lR /usr/share/doc` byte-exact.
- GUI eframe 0.36.2 (`default_fonts,glow,x11,accesskit`, tanpa wgpu/Wayland/GTK). Halaman: Dashboard, Files, Database, Terminal, Services, AI & MCP, API Client, Settings.
- Navigasi klik terverifikasi semua 8 halaman (band aktif bergeser sesuai halaman).
- API Client: request nyata via `curl`, error `http://127.0.0.1:1/` render card merah "Request failed".
- Database: auto-launch `/usr/bin/dbx` sekali per proses; PID DBX teramati. Override: config `dbx_path` atau env `GLINT_DBX`.
- Services: CRUD UI nyata teruji — tambah `probe`/`sleep 30`, start (PID `sleep 30` + log `~/.config/glint/logs/probe.log`), stop, edit nama `probe2`, restart glint memuat ulang, delete. File `~/.config/glint/services.tsv` sudah dibersihkan.
- Projects card Dashboard terisi, klik row pindah ke Files.
- `Ctrl+S` menulis config; `Ctrl+Q` keluar bersih; `/tmp/glint-debug.log` kosong tanpa trace.
- Desktop entry GUI terpasang di `~/.local/share/applications/glint.desktop` dan `~/Desktop/glint.desktop` (`Exec=... --ui`, `Terminal=false`, `StartupWMClass=glint`), `update-desktop-database` + `gio set metadata::trusted true` sudah dijalankan.
- Symlink `~/.local/bin/glint -> target/release/glint`.

## Perbaikan terakhir (belum diverifikasi ulang penuh)

`src/main.rs` `sort_entries`: tie-break `-t` dibuang (sebelumnya `o.reverse()` membuat `-At` beda dari GNU saat mtime sama). Perubahan sudah ditulis; **rebuild release dan jalankan ulang matriks paritas** di sistem baru:

```sh
cd glint
cargo build --release --message-format short
B=./target/release/glint; F=/tmp/glint-fixture
# bandingkan tiap flag dengan TZ=UTC /usr/bin/ls, termasuk -At -lt -lS
```

Fixture bisa dibuat ulang:

```sh
mkdir -p /tmp/glint-fixture/sub
printf 'b\n' > /tmp/glint-fixture/b.txt; printf 'a\n' > /tmp/glint-fixture/a.txt
printf 'c\n' > /tmp/glint-fixture/.hidden; printf 'd\n' > /tmp/glint-fixture/sub/d.txt
ln -sf a.txt /tmp/glint-fixture/link
```

## Sisa pekerjaan

1. Rebuild release, ulangi paritas 20 kombinasi + `-lR /usr/share/doc`; target 0 diff.
2. `cargo test` (3 test), `cargo check --no-default-features`, `cargo check --target x86_64-pc-windows-gnu`, `cargo check --target x86_64-apple-darwin`.
3. Jalankan binary terpasang `glint --ui` sekali untuk smoke test.
4. Opsional: icon aplikasi khusus (sekarang `utilities-terminal`).

## Build & jalankan

```sh
cargo build --release
./target/release/glint          # CLI, output identik ls
./target/release/glint --ui     # GUI, butuh X11 (DISPLAY=:0.0)
```

GUI feature-gated: `cargo build --no-default-features` hanya membangun CLI stdlib-only tanpa dependency.
