# HANDOFF.md — PressPlay (eski ad: Linux TinyTask)

> **Bu dosyanın kuralı:** Her işlem (kod değişikliği, hata düzeltme, araştırma, doc güncellemesi) bittiğinde bu dosya güncellenmek ZORUNDADIR.
> Güncelleme formatı: `Son Güncelleme` tarihini değiştir + `Geçmiş` tablosuna satır ekle + etkilenen bölümleri (`Durum`, `Sonraki Adımlar`, `Teknik Borç`) düzelt.
> Dosya Türkçe tutulur.

- **Son Güncelleme:** 2026-12-21
- **Proje:** pressplay v0.2.1 (`/mnt/harddisk/my_apps/linux-tinytask` klasöründe; klasör adı değişmedi)
- **Dil/Stack:** Rust 2021, evdev 0.12, nix 0.28, eframe/egui 0.27, crossbeam-channel 0.5, serde_json, bincode 1.3, rfd 0.14
- **Durum:** Kayıt (hotkey-filtreli, klavye/fare seçmeli; fare tuşları `EV_KEY` olsa da fare sınıfında) + kesilebilir oynatma (hız çarpanlı, canlı hız/döngü değişimi, takılı-tuş bırakmalı) + döngü (mesajlar non-blocking) + hotkey (tek tuş atanabilir) + dosya Save/Load (kayıt sırasında kapalı + recorder guard) + son-dosyalar + 9 dil + temiz kapanış çalışıyor. `cargo test` 25/25, warning yok, release 2026-12-21'de derlendi ve `~/.local/bin/pressplay`'e kuruldu (v0.2.1, SHA-256 `7623b3fe…`). Sync thread kaldırıldı (Stop/Load anında player kopyasına yazılıyor). Gerçek donanım testleri (canlı hız/döngü, filtre, kapanış) manuel bekliyor — **her düzeltmeden sonra release da derlenmeli, kullanıcı release çalıştırıyor. Çalıştırma: `./run.sh` veya menüden PressPlay.**

## 1. Sistem Özeti (kısa)

Kernel-seviyesi makro kaydedici/oynatıcı. 5 thread: UI (egui) → Dispatcher (kanal yönlendirici) → Recorder (`/dev/input` poll 1ms) / Player (`/dev/uinput` + `precise_sleep`) + Hotkey (`/dev/input` KEY dinler, 200ms debounce).
Paylaşılan durum: `Arc<Mutex<AppState>>`, `Arc<Mutex<MacroRecording>>`, `Arc<Mutex<HotkeyConfig>>`, `Arc<Mutex<Vec<MacroEvent>>>` (player kopyası), `Arc<Mutex<u32>>` loop sayacı.
Config: `~/.config/pressplay/tinytask_config.json` (0.2.0 ilk çalışmada `~/.config/linux-tinytask/` otomatik taşınır). Varsayılan hotkey'ler `Ctrl+Alt+Shift+R/P/S` (evdev kodları 19/25/31).

Dosya haritası:
- `src/main.rs` — config load/save, dispatcher, hotkey thread, spawn (kanal bufferları 50; sync thread yok)
- `src/models.rs` — MacroEvent/MacroRecording/AppState/KeyCombo/HotkeyConfig/Command + `MacroFile {version,name,created_at,duration_us,event_count,events}` + `save_to_file/load_from_file` (uzantıya göre JSON/bincode, `..` korumalı) + `duration_string/format_duration` + `record_filter_allows(filter, event_type, code)` / `is_pointer_button_code` (`BTN_*` fare sınıfı) + unit testler
- `src/recorder.rs` — cihaz enumeration (power/video/lid hariç), SYN atlanır, local buffer → ana recording + player kopyası (Stop'ta anında); `SaveMacro/LoadMacro` IO burada (kayıt sürerken reddedilir); `StartRecording` pressed/suppressed'ı temizlemez; hotkey chord modifier'ları `strip_chord_modifier_presses` ile ayıklanır (fare hareketi araya girse de; 1s'den eski veya chord dışı tuşla kullanılmış modifier korunur) + 6 test
- `src/player.rs` — VirtualDevice (tuş 0..768 + REL_X/Y/WHEEL/HWHEEL), loop (0=sonsuz), döngü arası 50ms (hıza göre µs hassasiyetli); `loop_count`/`speed` her döngüde/event'te mutex'ten okunur (oynatma sırasında Apply anında etkili); loop ilerleme mesajları `try_send` (bloklamaz); kesilebilir sleep + oynatma-içi kanal yoklama + `AtomicBool` acil stop; **stop/finish'te `track_held`/`release_held` ile basılı tuşları otomatik bırakır (stuck-modifier düzeltmesi)**
- `src/ui.rs` — Kontrol/Makrolar/Ayarlar/Hakkında (420x480); Kontrol'de süre satırı + hızlı Kaydet/Yükle; Kayıt sırasında Save/Load + recent yükleme disabled; `update_status` kuyruğu boşaltıp son mesajı gösterir; Ayarlar'da **gerçek tuş yakalama** (`CAPTURE_KEYS` + `egui_key_to_evdev`): tek tuş (F8 vb.) veya Ctrl/Alt/Shift'li kombo, paylaşılan config Arc'ine + `crate::save_config` ile diske yazılır (hotkey thread anında görür); Playing'de iki buton da `request_stop()`; **tüm metinler `i18n::t()` anahtarlı + dil seçici**
- `Cargo.toml` — `rfd 0.14`; `install.sh`, `run.sh`, `build_appimage.sh`, `pressplay.desktop` (`Icon=pressplay`, install ikonu hicolor'a kopyalar)

## 2. Yapılanlar (kümülatif özet)
- 2026-09-09 — README baştan yazıldı (önceki 46. satırda kesiliyordu): gerçek mimari, veri modeli, kurulum+izin adımları, config örneği, dürüst "Bilinen Eksikler" (7 madde), yol haritası, sorun giderme tablosu eklendi. Kod değiştirilmedi.
- 2026-09-09 — Bu HANDOFF.md oluşturuldu.
- 2026-09-09 — Hata/özellik paketi (talepteki 5 madde):
  - Sorun 1 (durdurma): Player iç döngüde kanal yoklamıyordu → her event öncesi `poll_commands` + `AtomicBool` + kesilebilir sleep + emit-öncesi stop kontrolü eklendi (`player.rs`). Kanal bufferları 10→50 (`main.rs`).
  - Sorun 2 (zamanlama): `precise_sleep` %90 sleep + TAM sürenin busy-wait'i = ~1.9x yavaşlıyordu → deadline tabanlı `precise_sleep_interruptible` ile düzeltildi (`player.rs`).
  - Sorun 3 (süre): `duration_us` zaten hesaplanıyordu ama UI'da yoktu → `duration_string/format_duration` + Kontrol satırı + Stop/Load mesajlarına süre eklendi (`models.rs`, `recorder.rs`, `ui.rs`).
  - Özellik 1 (dosya): `MacroFile` (v1) + `save_to_file/load_from_file` (`.json`/`.tts`, `..` korumalı, eski saf-Vec bincode geriye uyumlu) + `rfd` dialog + IO recorder thread'de (`models.rs`, `recorder.rs`, `ui.rs`, `Cargo.toml`).
  - Özellik 2 (panel): `Makrolar` sekmesi + Kontrol'e hızlı Kaydet/Yükle (`ui.rs`).
  - Doğrulama: `cargo check` temiz (tek pre-existing `save_config` warning), `cargo build` OK, `cargo test` 3/3 geçti, headless çalıştırma threadsiz-crash yok. Gerçek donanım testleri (10sn durdurma, 5sn ±50ms, sonsuz loop stop, 10k event) manuel bekliyor.

## 3. Teknik Borç / Bilinen Hatalar (öncelikli, güncel)

1. Player ABS desteklemez (`player.rs` sanal cihaz); recorder ABS kaydeder → tablet/touchpad mutlak konum oynatılamaz (bu makinedeki touchpad `event6` ABS üretiyor).
2. Hot-plug yok: Recorder ve Hotkey thread cihazları açılışta bir kez tarar; sonradan takılan klavye/fare için uygulama yeniden başlatılmalı (`recorder.rs`, `main.rs`).
3. Arka plan thread hataları sadece logda: `/dev/input` veya `/dev/uinput` erişimi yoksa Recorder/Player sessizce çıkar, UI butonları tepkisiz kalır (`player.rs:204`, `recorder.rs:103`, dispatcher "channel full" logu).
4. Hotkey atama sırasında hotkey thread'i duraklatılmıyor: Ayarlar'da yeni kombo eski bir kısayolla çakışırsa (ör. Play'i Ctrl+Alt+Shift+R yapmaya çalışırken) atama sırasında eski aksiyon tetiklenebilir (`ui.rs` CAPTURE_KEYS, `main.rs` run_hotkey_thread).
5. Zamanlama notu: `device.emit` event başına yazma + SYN syscall'ı; ultra-yoğun makrolarda batch/SYN optimizasyonu gerekebilir. İlk-event-öncesi bekleme kayda dahil (tasarım).
6. egui Super tuşunu bildirmez → Super'li kombo yakalanamaz (mevcut Super'li config çalışmaya devam eder).
7. Kapanış duman testi headless yapılamadı (ortamda display var, UI pencere açıp bekliyor) — gerçek kapatma testi kullanıcıda: pencereyi kapatınca ~1sn içinde `All threads stopped` ile çıkmalı.

Çözülenler (2026-12-21): Sync thread yarışı (thread kaldırıldı, Stop/Load anında kopyalıyor); hotkey-filtre kenar durumu (pressed/suppressed korunuyor + pencereli chord-modifier ayıklama); fare tuşu filtre sınıflandırması; canlı hız/döngü Apply; loop mesaj throttle; kayıt sırasında Save/Load.

## 4. Sonraki Adımlar (önerilen sıra)

- [x] Save/Load implementasyonu ~~→ borç #1 kapatır~~ (2026-09-09 yapıldı)
- [x] Acil stop + zamanlama + süre gösterimi + Makrolar sekmesi (2026-09-09 yapıldı)
- [x] Ölü stop butonu düzeltmesi + paylaşılan stop bayrağı + release derleme (2026-09-09)
- [x] Takılı-tuş bırakma (stop/finish) + tek-tuş dahil hotkey yakalama (2026-09-09)
- [x] 5'li paket (2026-09-11): hız çarpanı + hotkey filtreleme + temiz kapanış + son dosyalar + kayıt filtresi
- [x] 2026-12-21 hata paketi: fare tuşu filtre sınıflandırması, canlı hız/döngü Apply, non-blocking loop mesajları + UI drain-all, kayıt sırasında Save/Load kilidi + recorder guard, hotkey chord filtreleme, sync thread kaldırma (25 test)
- [ ] Player'a ABS eksen ekleme
- [ ] Cihaz hot-plug / yeniden tarama
- [ ] Arka plan thread hatalarını UI durum satırına taşıma
- [ ] Hotkey atama sırasında hotkey thread'ini duraklatma
- [ ] Manuel donanım testleri: canlı hız/döngü, filtre (fare tıklamaları), hotkey filtresi (fare hareketi araya girince), kapanış (`All threads stopped`), 10k event Save/Load/Play

## 5. Faydalı Komutlar

```bash
cargo check
cargo build --release   # kullanıcı bunu çalıştırıyor; düzeltmeden sonra ŞART
./run.sh                # display env'lerini koruyarak sudo+GUI (önerilen çalıştırma)
# manuel eşdeğeri: sudo env "DISPLAY=$DISPLAY" "WAYLAND_DISPLAY=$WAYLAND_DISPLAY" "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" ./target/release/pressplay
cargo test   # 25 test: roundtrip, filtre/fare tuşu, hotkey/chord, chord-modifier strip, recent, sleep, stop, tuş takibi, canlı loop, non-blocking status, i18n (4)
./target/release/pressplay
RUST_LOG=debug ./target/release/pressplay
./build_appimage.sh
ls -l /dev/uinput; groups $USER; cat ~/.config/pressplay/tinytask_config.json
```

## 6. Geçmiş (her işlemde satır ekle)

| Tarih | İşlem | Sonuç / Not |
|---|---|---|
| 2026-09-09 | README sisteme göre düzenlendi | 46 satırlık yarım dosya → tam doc; kod değişikliği yok |
| 2026-09-09 | HANDOFF.md oluşturuldu | Sürekli güncellenecek devir dosyası; kural başlıkta tanımlı |
| 2026-09-09 | Hata/özellik paketi (5 madde) | Stop acil-durdurma, ~1.9x sleep bug düzeltmesi, süre UI, .tts/.json Save/Load, Makrolar sekmesi; `cargo test` 3/3; README+HANDOFF güncellendi |
| 2026-09-09 | "Durdurma butonu çalışmıyor" şikayeti | 2 kök neden: (a) Playing'de sol buton "■ Durdur" yazıp disabled idi — artık iki buton da `request_stop()`; (b) düzeltmeler sadece debug'a derlenmişti — release yeniden derlendi. Ek sağlamlık: paylaşılan `stop_flag` (UI+hotkey→Player, kanal bağımsız), dispatcher `try_send`. Yeni testler: sleep_timing + sleep_interrupted (5/5 geçti) |
| 2026-09-09 | sudo+GUI çalıştırma düzeltmesi | Çıplak `sudo` display'e bağlanamaz (env sıfırlanır). Kullanıcının komutu doğrulandı: `sudo env DISPLAY/WAYLAND_DISPLAY/XDG_RUNTIME_DIR ...`. `run.sh` wrapper eklendi, README (4b + AppImage notu) güncellendi. Not: root ile config `/root/.config/` altına yazılır |
| 2026-09-09 | Takılı-tuş + tek-tuş paketi | (a) Stop sonrası bozuk klavye/fare: key-down'da kesilen oynatma tuşu basılı bırakıyordu → `track_held`/`release_held` ile stop+finish'te otomatik key-up (durum mesajında "N tuş bırakıldı"). (b) Tek-tuş hotkey: Ayarlar'da gerçek tuş yakalama (`CAPTURE_KEYS`, F8 vb. tek tuş veya modifier'lı), diske kayıt, F-isim gösterimi. `cargo test` 7/7, release 23:46 derlendi |
| 2026-09-11 | v0.1.0 sürüm kopyası | Çalışan kod donduruldu: `/mnt/harddisk/my_apps/linux-tinytask-v0.1.0/` (src + kök dosyalar + release binary, `target/` hariç; diff ile doğrulandı). Bozulan bir değişiklikte bu dizinden geri dönülecek |
| 2026-09-11 | GitHub hazırlığı | `.desktop` Icon→`linux-tinytask`, `.gitignore`, sır taraması temiz, MIT `LICENSE`, README lisans bölümü. `git init -b main` + ilk commit `36a07c8` (16 dosya, target hariç). Hedef: `github.com/TheBottle2/pressplay` (private) |
| 2026-09-11 | İlk push | `git push -u origin main` başarılı (SSH). Repo: `github.com/TheBottle2/pressplay` (private). Bundan sonra her işlem sonrası commit+push rutini |
| 2026-09-11 | README İngilizce + install.sh | README tamamen İngilizce'ye çevrildi (yinelenen hotkey maddesi birleştirildi, Quick Start eklendi). Yeni `install.sh`: release derler, `~/.local` altına binary+menü+icon kurar, `input` grubu + udev kuralı (`99-tinytask-uinput`) ile sudo'suz başlatma sağlar. `bash -n` temiz |
| 2026-09-11 | README: lisans bölümü silindi + Wayland netliği | Lisans bölümü kaldırıldı (LICENSE dosyası duruyor). Kullanıcı Wayland'da (`XDG_SESSION_TYPE=wayland` doğrulandı): tablo satırı "çalışmıyor" izlenimi veriyordu → "Wayland'da çalışır, sorun izinlerdir" şeklinde düzeltildi. Not: kullanıcı `input` grubunda değil (sudo şart) — `./install.sh` önerildi |
| 2026-09-11 | README denetimi (7 hata) | En büyüğü: UI Türkçe ama README olmayan İngilizce etiketler gösteriyordu → gerçek etiketler + İngilizce karşılık formatına çevrildi. Diğerleri: yinelenen hotkey maddesi birleştirildi, manuel kurulumda eksik udev kuralı eklendi, doğrulanmamış MSRV (1.70+) → test edilen 1.98, 10k test dürüstlüğü, Türkçe log notu + menü sorun giderme satırı, dosya ağacına LICENSE + güncel fn adı. Commit `b2a9ec8`, push edildi |
| 2026-09-11 | Çok dilli arayüz (9 dil) | Yeni `src/i18n.rs`: en/tr/de/fr/es/pt/it/nl/pl (~54 anahtar), `Lang` enum + `t()` + geri dönüş (önce İngilizce, sonra anahtarın kendisi). Neden sadece Latin: gömülü Ubuntu-Light'ta Kiril yok (font cmap'tan kodla doğrulandı) → ru/zh/ar yol haritasında. `HotkeyConfig.lang` (serde default "tr", eski configler açılır), Ayarlar'da dil seçici (ComboBox, diske kaydedilir), "varsayılana dön" dili korur. `cargo test` 11/11 (4 yeni i18n testi: bütünlük, placeholder, from_code, fallback), warning sıfırlandı, release 13:31 derlendi |
| 2026-09-11 | Varsayılan İngilizce + kalan Türkçe temizliği | `Lang::default` ve config varsayılanı `"en"` oldu. UI dışı ama kullanıcıya görünen tüm metinler İngilizce'ye çevrildi: models dosya-hata mesajları (durum satırında görünüyordu), "keys released" durum mesajı, tüm info/warn/error logları (main/player/recorder/ui) + test mesajları. Kod içi yorumlar Türkçe bırakıldı (geliştiriciye yönelik). `cargo test` 11/11, release 13:40. NOT: kayıtlı config'de `lang:"tr"` varsa dil Türkçe kalır — Ayarlar'dan bir kez değiştirilmeli veya config silinmeli |
| 2026-09-11 | Yazar adı Luna → TheBottle2 | `Cargo.toml` authors + 9 dilde Hakkında/About imzası değiştirildi. `cargo test` 11/11, release yenilendi, push edildi |
| 2026-09-11 | 5'li özellik paketi | (1) Hız çarpanı 0.25x–4x (`SetSpeedMultiplier`, delay + loop-gap ölçeklenir, kelepçeli, testli). (2) Hotkey filtreleme: tetik tuşu + chord modifier'ları kayda alınmaz (basılı-takip + baskılama seti + geriye dönük buffer temizliği, testli). (3) Temiz kapanış: `process::exit` kalktı, Quit yayılımı + join sırası (hotkey→sync→dispatcher→recorder→player), hotkey/sync shutdown bayraklı; headless duman testi UI pencere açtığı için yapılamadı, manuel bekliyor. (4) Son dosyalar: config'de max 8, Makrolar sekmesinde tek-tık yükleme (eksik dosya gri). (5) Kayıt filtresi: klavye/fare onay kutuları (çift taraflı kelepçe). i18n'e 7 anahtar × 9 dil. `cargo test` 16/16, warning yok, release derlendi |
| 2026-09-11 | Rebrand: linux-tinytask → pressplay (v0.2.0) | Gerekçe: TinyTask marka benzerliği riski; repo zaten pressplay idi. Değişiklikler: Cargo paketi+binary, `.desktop` (git mv ile `pressplay.desktop`, Name/Exec/Icon), scriptler (install legacy `linux-tinytask` artıklarını temizler + eski udev kuralını siler), UI başlık/pencere/About (`CARGO_PKG_VERSION`), uinput cihaz adı, dialog filtresi, config `~/.config/pressplay/` + ilk çalışmada otomatik taşıma, README (başlık + "not affiliated" disclaimer). `cargo test` 16/16, release `target/release/pressplay` derlendi |
| 2026-09-11 | GitHub uçtan uca doğrulama (34/34) | `/tmp/verify_pressplay.sh` yazıldı: taze klon → 18 dosya kontrolü → rebrand tutarlılığı (paket/sürüm/desktop, eski-ad kalıntısı, script sözdizimi) → `cargo check` + `cargo test` (16/16) → klon içinde `cargo build --release` + binary kontrolü. Sonuç: 34 geçti, 0 kaldı. Script repo DIŞINDA (/tmp), istenirse eklenir |
| 2026-12-21 | Hata paketi: filtre, canlı ayar, loop throttle, Save/Load, hotkey filtre, sync | (1) `record_filter_allows` artık `code` alır; `BTN_*` (fare/dokunmatik/gamepad) fare sınıfı → mouse-only tıklamalar kaydedilir, keyboard-only tıklamaları kaydetmez (`models.rs`, `recorder.rs`). (2) Player `loop_count`/`speed`'i her döngüde/event'te mutex'ten okur; oynatma sırasında Apply anında etkili; döngü arası bekleme µs hassasiyetli (`player.rs`). (3) Loop ilerleme mesajları `try_send` (kanal doluysa düşer, oynatma bloklanmaz); UI `update_status` tüm kuyruğu boşaltıp son mesajı gösterir (`player.rs`, `ui.rs`). (4) Kayıt sırasında Save/Load butonları disabled + recorder guard ("stop recording first"); Load tek kilit altında recording+player kopyasını günceller (`ui.rs`, `recorder.rs`). (5) Hotkey filtresi: `StartRecording` pressed/suppressed'ı temizlemez (release sızıntısı bitti); `strip_chord_modifier_presses` chord modifier'larını fare hareketi araya girse de siler, 1s'den eski veya arkasında chord dışı tuş olan modifier'ı korur, sadece silinen/kayıtta olmayanların release'ini baskılar, repeat'leri de temizler (`recorder.rs`). (6) Sync thread kaldırıldı; Recorder Stop/Load'da player kopyasını anında günceller (`main.rs`, `recorder.rs`). Testler 16→25 (yeni: filtre fare tuşu, 6 recorder chord strip, 2 player loop/status); `cargo test` 25/25, `cargo build --release` temiz, `./install.sh` ile `~/.local/bin/pressplay` güncellendi (SHA-256 `6deae7d0…`). README + HANDOFF güncellendi. Kalan bilinenler: ABS oynatma yok, hot-plug yok, izin hataları log-only, hotkey atama sırasında eski hotkey tetiklenebilir |
| 2026-12-21 | Sürüm 0.2.0 → 0.2.1 | Hata paketi sonrası sürüm numarası yükseltildi (`Cargo.toml`, `Cargo.lock`, HANDOFF). `cargo test` 25/25, release yeniden derlendi, `./install.sh` ile `~/.local/bin/pressplay` güncellendi; git `v0.2.1` etiketi eklendi |
