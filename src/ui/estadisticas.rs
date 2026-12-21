//! Ventana de estadísticas (como el panel de OBS): imagen, equipo y salidas, cada segundo.

use super::*;

const ID_STATS_TEXT: i32 = 10;

/// Lo que recuerda la ventana entre una actualización y la siguiente.
pub(super) struct StatsWindow {
    pub(super) hwnd: HWND,
    last: Instant,
    /// Bytes enviados por destino en la actualización anterior (para los kbps del último segundo).
    sent: std::collections::HashMap<String, u64>,
    gpu: Option<crate::report::GpuMeter>,
}

impl App {
    pub(super) fn open_stats(&mut self) {
        if let Some(w) = &self.stats {
            unsafe {
                let _ = SetForegroundWindow(w.hwnd);
            }
            return;
        }
        let (w, h) = (self.px(560), self.px(460));
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("StreamingoStats"),
                &tw("Estadísticas"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                w,
                h,
                Some(self.hwnd),
                None,
                GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)),
                None,
            )
        };
        let Ok(hwnd) = hwnd else { return };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, self as *mut App as isize) };
        let style = WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32);
        let text = child(hwnd, w!("EDIT"), "", style, ID_STATS_TEXT);
        theme::dark_edit(text);
        unsafe { SendMessageW(text, WM_SETFONT, Some(WPARAM(self.font.0 as usize)), Some(LPARAM(1))) };
        theme::dark_window(hwnd);
        resize_stats(hwnd);
        self.stats = Some(StatsWindow { hwnd, last: Instant::now() - std::time::Duration::from_secs(2), sent: Default::default(), gpu: crate::report::GpuMeter::new() });
        self.update_stats();
    }

    /// Una vez por segundo con la ventana abierta.
    pub(super) fn update_stats(&mut self) {
        let Some(w) = self.stats.as_mut() else { return };
        if w.last.elapsed() < std::time::Duration::from_secs(1) {
            return;
        }
        let secs = w.last.elapsed().as_secs_f64();
        w.last = Instant::now();
        let e = &self.engine;
        let st = e.stats();
        let cfg = e.config();
        let mut dests = Vec::new();
        for d in e.stream_statuses() {
            let bytes = d.bytes_sent.load(Ordering::Relaxed);
            let before = w.sent.insert(d.name.clone(), bytes).unwrap_or(bytes);
            let kbps = (bytes.saturating_sub(before) as f64 * 8.0 / 1000.0 / secs) as u64;
            let state = match (&*d.failure.lock(), &*d.state.lock()) {
                (Some(f), _) => format!("caído ({f})"),
                (None, DestState::Live) => "en directo".into(),
                (None, DestState::Connecting) => "conectando".into(),
                (None, DestState::Reconnecting { attempt, .. }) => format!("reconectando ({attempt})"),
                (None, DestState::Stopped) => "parado".into(),
            };
            dests.push((d.name.clone(), state, kbps, d.dropped_frames.load(Ordering::Relaxed), d.reconnects.load(Ordering::Relaxed), bytes as f64 / 1e6));
        }
        let view = crate::report::StatsView {
            fps: st.fps,
            target_fps: cfg.video.fps,
            render_ms: st.render_ms,
            frames_rendered: st.frames_rendered,
            encoder_dropped: st.encoder_dropped,
            video_kbps: st.video_kbps,
            video_target_kbps: st.video_target_kbps,
            cpu: self.last_cpu.get(),
            gpu: w.gpu.as_mut().and_then(|g| g.sample()),
            memory_mb: crate::report::private_mb(),
            disk_free_gb: disk_free_gb(&cfg.recording.folder),
            streaming: e.stream_since().map(|t| t.elapsed().as_secs()),
            recording: e.record_duration().map(|d| d.as_secs()),
            dests,
        };
        set_text(item(w.hwnd, ID_STATS_TEXT), &crate::report::stats_text(&view));
    }
}

/// Espacio libre en la unidad de esa carpeta, en GB.
fn disk_free_gb(folder: &str) -> Option<f64> {
    let mut free = 0u64;
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&wide(folder), Some(&mut free), None, None) }.ok()?;
    Some(free as f64 / 1e9)
}

fn resize_stats(hwnd: HWND) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
        let _ = MoveWindow(item(hwnd, ID_STATS_TEXT), 8, 8, r.right - 16, r.bottom - 16, true);
    }
}

pub(super) unsafe extern "system" fn stats_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
        match msg {
            WM_SIZE => {
                resize_stats(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                if !p.is_null() {
                    (*p).stats = None;
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => dialog_colors(msg, wparam, lparam),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
