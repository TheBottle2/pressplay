use crate::models::{
    hotkey_action_for, record_filter_allows, chord_modifier_codes, AppState, Command,
    HotkeyAction, HotkeyConfig, MacroEvent, MacroRecording, RecordFilter,
};
use crossbeam_channel::{Receiver, Sender};
use evdev::{Device, EventType};
use log::{debug, error, info};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::io::{AsRawFd, BorrowedFd};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

pub struct Recorder {
    state: Arc<Mutex<AppState>>,
    recording: Arc<Mutex<MacroRecording>>,
    /// Player'ın okuduğu event kopyası — LoadMacro sonrası senkronizasyon için.
    /// (Sync thread sadece Recording→Idle geçişinde kopyalar, Load'da geçiş olmaz.)
    player_events: Arc<Mutex<Vec<MacroEvent>>>,
    /// Hotkey eşleşmesi için basılı-tuş takibinde okunur; recent listesi için yazılır.
    hotkey_config: Arc<Mutex<HotkeyConfig>>,
    /// Klavye/fare kayıt filtresi (UI'dan SetRecordFilter ile).
    filter: Arc<Mutex<RecordFilter>>,
    cmd_rx: Receiver<Command>,
    event_tx: Sender<String>,
}

impl Recorder {
    pub fn new(
        state: Arc<Mutex<AppState>>,
        recording: Arc<Mutex<MacroRecording>>,
        player_events: Arc<Mutex<Vec<MacroEvent>>>,
        hotkey_config: Arc<Mutex<HotkeyConfig>>,
        filter: Arc<Mutex<RecordFilter>>,
        cmd_rx: Receiver<Command>,
        event_tx: Sender<String>,
    ) -> Self {
        Self {
            state,
            recording,
            player_events,
            hotkey_config,
            filter,
            cmd_rx,
            event_tx,
        }
    }

    /// Başarılı Save/Load sonrası recent listesini günceller + diske yazar.
    fn note_recent(&self, path: &str) {
        let mut cfg = self.hotkey_config.lock().unwrap();
        HotkeyConfig::push_recent(&mut cfg.recent_files, path);
        crate::save_config(&cfg);
    }

    fn enumerate_input_devices() -> Vec<PathBuf> {
        let mut devices = Vec::new();

        let entries = match fs::read_dir("/dev/input") {
            Ok(e) => e,
            Err(_) => {
                error!("Cannot read /dev/input - root or input group required!");
                return devices;
            }
        };

        for entry in entries {
            if let Ok(entry) = entry {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("event") {
                        if let Ok(device) = Device::open(&path) {
                            let has_key = device.supported_events().contains(EventType::KEY);
                            let has_rel = device.supported_events().contains(EventType::RELATIVE);
                            let has_abs = device.supported_events().contains(EventType::ABSOLUTE);

                            let name_str = device.name().unwrap_or("").to_lowercase();
                            let is_power = name_str.contains("power")
                                || name_str.contains("video")
                                || name_str.contains("lid");

                            if (has_key || has_rel || has_abs) && !is_power {
                                info!(
                                    "Recording device: {:?} - {}",
                                    path,
                                    device.name().unwrap_or("unknown")
                                );
                                devices.push(path);
                            }
                        }
                    }
                }
            }
        }

        devices
    }

    pub fn run(self) {
        let device_paths = Self::enumerate_input_devices();

        if device_paths.is_empty() {
            error!("No input devices found!");
            return;
        }

        let mut devices: HashMap<PathBuf, Device> = HashMap::new();
        for path in &device_paths {
            if let Ok(device) = Device::open(path) {
                devices.insert(path.clone(), device);
            }
        }

        let mut recording_active = false;
        let mut start_time = SystemTime::now();
        let mut local_buffer: Vec<MacroEvent> = Vec::with_capacity(10_000);
        // Hotkey eşleşmesi için basılı tuşlar; baskılanan (kayda alınmayan) tuşlar.
        let mut pressed: HashSet<u16> = HashSet::new();
        let mut suppressed: HashSet<u16> = HashSet::new();

        info!("Recorder thread started. Watching {} devices.", devices.len());

        use nix::poll::{poll, PollFd, PollFlags, PollTimeout};

        loop {
            if let Ok(cmd) = self.cmd_rx.try_recv() {
                match cmd {
                    Command::StartRecording => {
                        recording_active = true;
                        start_time = SystemTime::now();
                        local_buffer.clear();
                        // pressed: fiziksel olarak basılı tuşlar (hotkey chord'u dahil)
                        // kayıt boyunca takip edilmeye devam etmeli. suppressed da
                        // temizlenmez; aksi halde kaydı başlatan hotkey'in release'leri
                        // (key-up) kaydın başına sızar. Sadece artık basılı olmayan
                        // bayat kayıtları at.
                        suppressed.retain(|k| pressed.contains(k));
                        *self.state.lock().unwrap() = AppState::Recording;
                        self.event_tx.send("Recording started".to_string()).ok();
                        info!("Recording started");
                    }
                    Command::StopRecording => {
                        recording_active = false;
                        // Local buffer'ı ana recording'e aktar + süreyi hesapla
                        let (count, duration_us) = {
                            let mut rec = self.recording.lock().unwrap();
                            rec.events = local_buffer.clone();
                            rec.duration_us = local_buffer
                                .last()
                                .map(|e| e.timestamp_us)
                                .unwrap_or(0);
                            // Player kopyasını anında güncelle (eski 5ms sync thread
                            // yarışı: Stop'tan hemen sonra Play eski/boş makro oynatabiliyordu).
                            let mut pe = self.player_events.lock().unwrap();
                            *pe = rec.events.clone();
                            (rec.events.len(), rec.duration_us)
                        };
                        *self.state.lock().unwrap() = AppState::Idle;
                        self.event_tx
                            .send(format!(
                                "Recording stopped ({} events, {})",
                                count,
                                MacroRecording::format_duration(duration_us)
                            ))
                            .ok();
                        info!(
                            "Recording stopped, {} events recorded (duration: {}µs)",
                            count, duration_us
                        );
                    }
                    Command::SaveMacro(path) => {
                        // Kayıt sürerken recording.events henüz güncel değil
                        // (veriler local_buffer'da); eski/boş makroyu kaydetmeyi engelle.
                        if recording_active {
                            self.event_tx
                                .send("Save failed: stop recording first".to_string())
                                .ok();
                            error!("Macro save error: recording still active");
                        } else {
                            let result = {
                                let rec = self.recording.lock().unwrap();
                                if rec.events.is_empty() {
                                    Err("No events to record!".to_string())
                                } else {
                                    rec.save_to_file(&path)
                                }
                            };
                            match result {
                                Ok(()) => {
                                    self.note_recent(&path);
                                    self.event_tx
                                        .send(format!("Macro saved: {}", path))
                                        .ok();
                                    info!("Macro saved: {}", path);
                                }
                                Err(e) => {
                                    self.event_tx.send(format!("Save failed: {}", e)).ok();
                                    error!("Macro save error: {}", e);
                                }
                            }
                        }
                    }
                    Command::LoadMacro(path) => {
                        // Kayıt sürerken yükleme yapılırsa Stop'ta local_buffer yüklenen
                        // makroyu ezerdi; kayıt bitmeden yüklemeyi reddet.
                        if recording_active {
                            self.event_tx
                                .send("Load failed: stop recording first".to_string())
                                .ok();
                            error!("Macro load error: recording still active");
                        } else {
                            match MacroRecording::load_from_file(&path) {
                                Ok(loaded) => {
                                    let (count, duration_us, name) = (
                                        loaded.events.len(),
                                        loaded.duration_us,
                                        loaded.name.clone(),
                                    );
                                    {
                                        let mut rec = self.recording.lock().unwrap();
                                        *rec = loaded;
                                        // Player kopyasını da hemen güncelle (anında)
                                        let mut pe = self.player_events.lock().unwrap();
                                        *pe = rec.events.clone();
                                    }
                                    self.note_recent(&path);
                                    self.event_tx
                                        .send(format!(
                                            "Macro loaded: {} ({} events, {})",
                                            name,
                                            count,
                                            MacroRecording::format_duration(duration_us)
                                        ))
                                        .ok();
                                    info!("Macro loaded: {} ({} events)", path, count);
                                }
                                Err(e) => {
                                    self.event_tx.send(format!("Load failed: {}", e)).ok();
                                    error!("Macro load error: {}", e);
                                }
                            }
                        }
                    }
                    Command::SetRecordFilter { keyboard, mouse } => {
                        // En az biri açık kalmalı (UI da kelepçeler; çift güvence)
                        let (kb, m) = if keyboard || mouse {
                            (keyboard, mouse)
                        } else {
                            (true, true)
                        };
                        *self.filter.lock().unwrap() = RecordFilter { keyboard: kb, mouse: m };
                        info!("Record filter: keyboard={} mouse={}", kb, m);
                    }
                    Command::Quit => {
                        info!("Recorder thread stopping");
                        break;
                    }
                    _ => {}
                }
            }

            let mut fds: Vec<PollFd> = devices
                .values()
                .map(|dev| unsafe {
                    let borrowed = BorrowedFd::borrow_raw(dev.as_raw_fd());
                    PollFd::new(borrowed, PollFlags::POLLIN)
                })
                .collect();

            // 1ms timeout - düşük gecikme için kritik
            match poll(&mut fds, PollTimeout::from(1u16)) {
                Ok(n) => {
                    if n > 0 {
                        let mut paths_with_events = Vec::new();
                        for (i, fd) in fds.iter().enumerate() {
                            if let Some(revents) = fd.revents() {
                                if revents.contains(PollFlags::POLLIN) {
                                    if let Some((path, _)) = devices.iter().nth(i) {
                                        paths_with_events.push(path.clone());
                                    }
                                }
                            }
                        }

                        for path in paths_with_events {
                            if let Some(device) = devices.get_mut(&path) {
                                if let Ok(events) = device.fetch_events() {
                                    for event in events {
                                        if event.event_type() == EventType::SYNCHRONIZATION {
                                            continue;
                                        }

                                        let code = event.code();
                                        let value = event.value();
                                        let etype = event.event_type();

                                        // Basılı-tuş takibi (kayıt aktif olmasa da güncel tutulur)
                                        if etype == EventType::KEY {
                                            if value == 1 {
                                                pressed.insert(code);
                                                // Hotkey tetiklendi mi? Tetik tuşu + chord
                                                // modifier'larını kayda alma.
                                                let cfg = self.hotkey_config.lock().unwrap();
                                                if let Some(action) =
                                                    hotkey_action_for(&cfg, &pressed)
                                                {
                                                    let combo = match action {
                                                        HotkeyAction::Record => &cfg.record,
                                                        HotkeyAction::Play => &cfg.play,
                                                        HotkeyAction::Stop => &cfg.stop,
                                                    };
                                                    let mods = chord_modifier_codes(combo);
                                                    // Tetik tuşu her zaman baskılanır.
                                                    suppressed.insert(code);
                                                    if recording_active {
                                                        let trigger_ts_us = MacroEvent::from_evdev(
                                                            &event, start_time,
                                                        )
                                                        .timestamp_us;
                                                        // Chord'a ait modifier basışlarını
                                                        // buffer'dan çıkar. Sadece çıkarılan
                                                        // (veya kayıtta hiç olmayan)
                                                        // modifier'ların release'lerini baskıla;
                                                        // gerçekten kullanılmış modifier'lar
                                                        // kayıtta kalır ve release'i de yazılır.
                                                        let to_suppress =
                                                            strip_chord_modifier_presses(
                                                                &mut local_buffer,
                                                                &mods,
                                                                trigger_ts_us,
                                                            );
                                                        for m in &mods {
                                                            if to_suppress.contains(m) {
                                                                suppressed.insert(*m);
                                                            } else {
                                                                suppressed.remove(m);
                                                            }
                                                        }
                                                    } else {
                                                        // Kayıt yokken (ör. kaydı başlatan
                                                        // hotkey): release'ler kayda girmesin.
                                                        suppressed.extend(mods);
                                                    }
                                                }
                                            } else if value == 0 {
                                                pressed.remove(&code);
                                                if suppressed.remove(&code) {
                                                    // Basışı atlanan tuşun bırakılışı da atlanır
                                                    continue;
                                                }
                                            }
                                        }

                                        if recording_active {
                                            // Baskılanmış hotkey tuşları kayda girmez
                                            if etype == EventType::KEY && suppressed.contains(&code)
                                            {
                                                continue;
                                            }
                                            // Klavye/fare filtresi (fare tuşları EV_KEY gelir)
                                            if !record_filter_allows(
                                                &self.filter.lock().unwrap(),
                                                etype.0,
                                                code,
                                            ) {
                                                continue;
                                            }
                                            let macro_event =
                                                MacroEvent::from_evdev(&event, start_time);
                                            local_buffer.push(macro_event);
                                            debug!("Recorded: {:?}", macro_event);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    error!("Poll error: {}", e);
                }
            }
        }
    }
}

/// Bu pencereden daha eski, hâlâ basılı bir modifier "chord için basılmış"
/// sayılmaz; gerçek kullanım (ör. uzun süre Ctrl basılı tutma) olarak korunur.
const CHORD_STRIP_WINDOW_US: u64 = 1_000_000;

/// Hotkey chord'una ait modifier basışlarını buffer'dan çıkarır ve release'i
/// baskılanması gereken modifier kodlarını döndürür.
///
/// Her modifier için buffer'da hâlâ basılı olan (eşleşen release'i gelmemiş)
/// son basış aranır:
/// - Basış yoksa (kayıttan önce basılmış): release baskılanır.
/// - Basış `CHORD_STRIP_WINDOW_US`'ten eskiyse veya sonrasında chord dışı bir
///   tuş olayı (ör. Ctrl+C) varsa: modifier gerçekten kullanılmıştır; basış
///   kayıtta kalır, release'i de kayda girer (baskılanmaz).
/// - Aksi halde basış (ve varsa repeat'leri) silinir, release baskılanır.
///
/// Böylece modifier'lar ile tetik tuşu arasına fare hareketi girse bile chord
/// basışları kayda sızmaz; önceden başka bir işlem için kullanılan modifier
/// bozulmaz.
fn strip_chord_modifier_presses(
    buffer: &mut Vec<MacroEvent>,
    mods: &[u16],
    trigger_ts_us: u64,
) -> Vec<u16> {
    use crate::models::EV_KEY;
    if mods.is_empty() || buffer.is_empty() {
        return mods.to_vec();
    }

    let chord_set: HashSet<u16> = mods.iter().copied().collect();
    let mut remove_indices: Vec<usize> = Vec::new();
    let mut suppress: Vec<u16> = Vec::new();

    for &m in mods {
        // Bu modifier'ın buffer'daki aktif (release'i gelmemiş) basışı.
        let mut active_idx: Option<usize> = None;
        for i in (0..buffer.len()).rev() {
            let e = &buffer[i];
            if e.event_type == EV_KEY && e.code == m && (e.value == 0 || e.value == 1) {
                if e.value == 1 {
                    active_idx = Some(i);
                }
                break;
            }
        }

        let Some(idx) = active_idx else {
            // Kayıtta basışı yok (kayıttan önce basılmış): release'i yazma.
            suppress.push(m);
            continue;
        };

        let age = trigger_ts_us.saturating_sub(buffer[idx].timestamp_us);
        let used_legitimately = age > CHORD_STRIP_WINDOW_US
            || buffer[idx + 1..].iter().any(|e| {
                e.event_type == EV_KEY && !chord_set.contains(&e.code)
            });
        if used_legitimately {
            // Basış kayıtta kalır; release'i de kayda girmeli.
            continue;
        }

        remove_indices.push(idx);
        for (j, e) in buffer.iter().enumerate().skip(idx + 1) {
            if e.event_type == EV_KEY && e.code == m && e.value == 2 {
                remove_indices.push(j);
            }
        }
        suppress.push(m);
    }

    remove_indices.sort_unstable();
    remove_indices.dedup();
    for idx in remove_indices.into_iter().rev() {
        buffer.remove(idx);
    }
    suppress
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EV_KEY, EV_REL};

    fn key(ts: u64, code: u16, value: i32) -> MacroEvent {
        MacroEvent { timestamp_us: ts, event_type: EV_KEY, code, value }
    }

    fn rel(ts: u64, code: u16, value: i32) -> MacroEvent {
        MacroEvent { timestamp_us: ts, event_type: EV_REL, code, value }
    }

    #[test]
    fn strips_contiguous_chord_modifiers() {
        let mut buf = vec![key(10, 29, 1), key(20, 56, 1), key(30, 42, 1)];
        let sup = strip_chord_modifier_presses(&mut buf, &[29, 56, 42], 100);
        assert!(buf.is_empty());
        assert_eq!(sup, vec![29, 56, 42]);
    }

    #[test]
    fn strips_chord_modifiers_even_with_mouse_motion_between() {
        // Modifier'lar ile tetik tuşu arasına fare hareketi girmiş.
        let mut buf = vec![
            key(10, 29, 1),
            key(20, 56, 1),
            key(30, 42, 1),
            rel(40, 0, 5),
            rel(50, 1, -3),
        ];
        let sup = strip_chord_modifier_presses(&mut buf, &[29, 56, 42], 200);
        assert_eq!(buf, vec![rel(40, 0, 5), rel(50, 1, -3)]);
        assert_eq!(sup, vec![29, 56, 42]);
    }

    #[test]
    fn keeps_modifier_used_for_earlier_key() {
        // Ctrl+C kaydedildikten sonra Ctrl hâlâ basılıyken Alt+Shift+Stop:
        // Ctrl korunur (ve release'i baskılanmaz), Alt/Shift chord'a ait → silinir.
        let mut buf = vec![
            key(10, 29, 1),  // Ctrl down
            key(20, 46, 1),  // C down
            key(30, 46, 0),  // C up
            key(40, 56, 1),  // Alt down
            key(50, 42, 1),  // Shift down
            rel(60, 0, 4),
        ];
        let sup = strip_chord_modifier_presses(&mut buf, &[29, 56, 42], 100);
        assert_eq!(
            buf,
            vec![key(10, 29, 1), key(20, 46, 1), key(30, 46, 0), rel(60, 0, 4)]
        );
        assert_eq!(sup, vec![56, 42]);
    }

    #[test]
    fn modifier_held_before_recording_is_suppressed_not_added() {
        // Kayıttan önce basılmış modifier'ın buffer'da basışı yoktur;
        // release'i kayda girmemeli ama buffer'a da dokunulmaz.
        let mut buf = vec![rel(10, 0, 2)];
        let sup = strip_chord_modifier_presses(&mut buf, &[29, 56], 100);
        assert_eq!(buf, vec![rel(10, 0, 2)]);
        assert_eq!(sup, vec![29, 56]);
    }

    #[test]
    fn old_held_modifier_is_not_stripped() {
        // 1 saniyeden eski basış gerçek kullanım sayılır; basış ve release korunur.
        let mut buf = vec![key(1_000, 29, 1), rel(5_000, 0, 1)];
        let sup = strip_chord_modifier_presses(&mut buf, &[29], 2_000_000);
        assert_eq!(buf, vec![key(1_000, 29, 1), rel(5_000, 0, 1)]);
        assert!(sup.is_empty());
    }

    #[test]
    fn repress_after_normal_use_is_stripped() {
        // Ctrl+C, Ctrl bırak, sonra chord için Ctrl+Alt: ikinci Ctrl basışı silinir.
        let mut buf = vec![
            key(10, 29, 1),  // Ctrl down (normal kullanım)
            key(20, 46, 1),  // C down
            key(30, 46, 0),  // C up
            key(40, 29, 0),  // Ctrl up
            key(50, 56, 1),  // Alt down (chord)
            key(60, 29, 1),  // Ctrl down (chord)
            rel(70, 0, 1),
        ];
        let sup = strip_chord_modifier_presses(&mut buf, &[29, 56], 100);
        assert_eq!(
            buf,
            vec![
                key(10, 29, 1),
                key(20, 46, 1),
                key(30, 46, 0),
                key(40, 29, 0),
                rel(70, 0, 1)
            ]
        );
        assert_eq!(sup, vec![29, 56]);
    }
}