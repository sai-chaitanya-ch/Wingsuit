//! Real Windows desktop overlay verification & screenshot generator.
//!
//! Run with:
//!   $env:WINGSUIT_OVERLAY_SHOTS_DIR = "<dir>"
//!   cargo test --locked --manifest-path clients\Cargo.toml -p wingsuit-windows --test overlay_shots -- --nocapture

#[cfg(windows)]
mod win_shots {
    use std::path::Path;
    use std::process::{Child, Command};
    use std::time::Duration;

    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };
    use wingsuit_client_core::plan::Mapping;
    use wingsuit_windows::overlay::{
        COLOR_CANOPY, ConfirmAnchor, CursorCompanion, OverlayCanvas, OverlayScene, parse_draw_line,
    };
    use wingsuit_windows::win::overlay::{GdiTextBlitter, OverlayHandle, enumerate_monitors};

    fn write_bmp(path: &Path, w: i32, h: i32, bgra: &[u8]) {
        let row_bytes = (w * 3 + 3) & !3;
        let data_size = (row_bytes * h) as u32;
        let mut out = Vec::with_capacity(54 + data_size as usize);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&(54 + data_size).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&24u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&data_size.to_le_bytes());
        out.extend_from_slice(&2835u32.to_le_bytes());
        out.extend_from_slice(&2835u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for y in (0..h).rev() {
            for x in 0..w {
                let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
                out.push(bgra[i]);
                out.push(bgra[i + 1]);
                out.push(bgra[i + 2]);
            }
            let pad = (row_bytes - w * 3).max(0) as usize;
            out.extend(std::iter::repeat_n(0u8, pad));
        }
        std::fs::write(path, out).expect("write bmp");
    }

    fn capture_desktop_bgra(left: i32, top: i32, w: i32, h: i32) -> Vec<u8> {
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp.into());
            let _ = BitBlt(mem, 0, 0, w, h, Some(screen), left, top, SRCCOPY);
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
            let _ = GetDIBits(
                mem,
                bmp,
                0,
                h as u32,
                Some(buf.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            buf
        }
    }

    fn composite_premul_bgra(bg: &[u8], fg: &[u8]) -> Vec<u8> {
        let mut out = bg.to_vec();
        for (o, f) in out.chunks_exact_mut(4).zip(fg.chunks_exact(4)) {
            let a = f64::from(f[3]) / 255.0;
            if a <= 0.002 {
                continue;
            }
            let inv = 1.0 - a;
            o[0] = (f64::from(f[0]) + f64::from(o[0]) * inv).clamp(0.0, 255.0) as u8;
            o[1] = (f64::from(f[1]) + f64::from(o[1]) * inv).clamp(0.0, 255.0) as u8;
            o[2] = (f64::from(f[2]) + f64::from(o[2]) * inv).clamp(0.0, 255.0) as u8;
            o[3] = 255;
        }
        out
    }

    fn find_fixture_hwnd(pid: u32) -> Option<HWND> {
        for (hwnd, w) in wingsuit_windows::win::probe::windows() {
            if w.owner.pid == pid {
                return Some(HWND(hwnd as *mut _));
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn save_scenario(
        dir: &Path,
        name: &str,
        bg: &[u8],
        w: i32,
        h: i32,
        origin_x: i32,
        origin_y: i32,
        scale: f64,
        scene: &OverlayScene,
        now_ms: u64,
    ) {
        let mut canvas = OverlayCanvas::new(w, h, origin_x, origin_y, scale);
        let mut blitter = GdiTextBlitter::new();
        let tb = blitter
            .as_mut()
            .map(|b| b as &mut dyn wingsuit_windows::overlay::TextBlitter);
        canvas.render(scene, now_ms, tb);
        let comp = composite_premul_bgra(bg, &canvas.pixels);
        write_bmp(&dir.join(format!("{name}.bmp")), w, h, &comp);
    }

    #[test]
    fn capture_overlay_desktop_scenarios() {
        let Some(out_dir_s) = std::env::var_os("WINGSUIT_OVERLAY_SHOTS_DIR") else {
            return;
        };
        let out_dir = Path::new(&out_dir_s);
        std::fs::create_dir_all(out_dir).unwrap();

        let mons = enumerate_monitors();
        assert!(!mons.is_empty());
        let mon = &mons[0];

        // Start a real Windows fixture app so overlays sit over an actual live window.
        let fixture_exe = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("target")
            .join("debug")
            .join("wingsuit-fixture.exe");
        let child: Option<Child> = fixture_exe
            .is_file()
            .then(|| Command::new(&fixture_exe).spawn().expect("spawn wingsuit-fixture"));

        let mut fx_rect = RECT {
            left: mon.left + 80,
            top: mon.top + 80,
            right: mon.left + 900,
            bottom: mon.top + 620,
        };
        if let Some(c) = child.as_ref() {
            for _ in 0..40 {
                if let Some(hwnd) = find_fixture_hwnd(c.id()) {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        let _ = ShowWindow(hwnd, SW_SHOW);
                        let _ = SetForegroundWindow(hwnd);
                        let _ = GetWindowRect(hwnd, &mut fx_rect);
                    }
                    std::thread::sleep(Duration::from_millis(250));
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }

        // Start the real Win32 transparent click-through overlay (WDA_EXCLUDEFROMCAPTURE).
        let ov = OverlayHandle::start(true);
        assert!(ov.is_available());
        let (cap_x, cap_y) = (fx_rect.left.max(mon.left), fx_rect.top.max(mon.top));
        let cap_w = 880.min(mon.width - (cap_x - mon.left)).max(400);
        let cap_h = 580.min(mon.height - (cap_y - mon.top)).max(320);
        let bg = capture_desktop_bgra(cap_x, cap_y, cap_w, cap_h);
        let map = Mapping {
            region: [f64::from(cap_x), f64::from(cap_y), f64::from(cap_w), f64::from(cap_h)],
            frame: [cap_w as u32, cap_h as u32],
        };

        // 1. Transparent overlay over real app with cursor companion + highlight around Name input.
        let mut s1 = OverlayScene::new(true);
        s1.apply(
            parse_draw_line(
                "1",
                r#"highlight 204 74 462 48 "Name field" keep"#,
                Some(&map),
                None,
                None,
                0,
                1,
            )
            .unwrap(),
        )
        .unwrap();
        s1.cursor = Some(CursorCompanion {
            x: f64::from(cap_x + 686),
            y: f64::from(cap_y + 98),
            label: Some("Wingsuit".into()),
            color: COLOR_CANOPY,
            clip_rect: None,
        });
        save_scenario(
            out_dir,
            "1_overlay_real_app",
            &bg,
            cap_w,
            cap_h,
            cap_x,
            cap_y,
            mon.scale,
            &s1,
            0,
        );

        // 2. Point, circle, arrow, highlight, label, and click ripple.
        let mut s2 = OverlayScene::new(true);
        for (i, line) in [
            r#"point 110 110 "Point marker" keep"#,
            r#"circle 280 150 42 "Circle" keep"#,
            r#"arrow 120 260 360 190 "Arrow guide" keep"#,
            r#"highlight 420 90 260 80 "Highlight region" keep"#,
            r#"label 420 220 "Readable Canopy Label" keep"#,
        ]
        .iter()
        .enumerate()
        {
            s2.apply(parse_draw_line(&i.to_string(), line, Some(&map), None, None, 0, i as u64 + 1).unwrap())
                .unwrap();
        }
        s2.add_ripple(f64::from(cap_x + 360), f64::from(cap_y + 190), COLOR_CANOPY, 0, None);
        save_scenario(
            out_dir,
            "2_overlay_annotations",
            &bg,
            cap_w,
            cap_h,
            cap_x,
            cap_y,
            mon.scale,
            &s2,
            160,
        );

        // 3. Numbered guidance steps.
        let mut s3 = OverlayScene::new(true);
        for (i, line) in [
            r#"step 1 70 110 "Click text field" keep"#,
            r#"highlight 50 92 340 48 keep"#,
            r#"arrow 390 116 440 210 straight keep"#,
            r#"step 2 440 210 "Enter summary" keep"#,
            r#"arrow 590 230 560 330 keep"#,
            r#"step 3 560 330 "Review & submit" keep"#,
        ]
        .iter()
        .enumerate()
        {
            s3.apply(parse_draw_line(&i.to_string(), line, Some(&map), None, None, 0, i as u64 + 1).unwrap())
                .unwrap();
        }
        save_scenario(
            out_dir,
            "3_overlay_numbered_steps",
            &bg,
            cap_w,
            cap_h,
            cap_x,
            cap_y,
            mon.scale,
            &s3,
            0,
        );

        // 4. Target-anchored confirmation ring centered on Press me button.
        let mut s4 = OverlayScene::new(true);
        s4.apply(
            parse_draw_line(
                "h",
                r#"highlight 206 226 218 54 "Action target" color=amber keep"#,
                Some(&map),
                None,
                None,
                0,
                1,
            )
            .unwrap(),
        )
        .unwrap();
        s4.confirm_anchor = Some(ConfirmAnchor {
            confirm_id: "cf-demo".into(),
            x: f64::from(cap_x + 315),
            y: f64::from(cap_y + 253),
            summary: "click Press me (awaiting Allow in Wingsuit)".into(),
            clip_rect: None,
        });
        save_scenario(
            out_dir,
            "4_overlay_confirm_anchor",
            &bg,
            cap_w,
            cap_h,
            cap_x,
            cap_y,
            mon.scale,
            &s4,
            0,
        );

        // 5. Overlay while main Wingsuit window is minimized (simulated desktop background).
        let mut s5 = OverlayScene::new(true);
        s5.apply(
            parse_draw_line(
                "s1",
                r#"step 1 92 52 "Follow step while Wingsuit is minimized" keep"#,
                Some(&map),
                None,
                None,
                0,
                1,
            )
            .unwrap(),
        )
        .unwrap();
        s5.apply(
            parse_draw_line(
                "h1",
                r#"highlight 204 74 462 48 "Target stays visible & click-through" keep"#,
                Some(&map),
                None,
                None,
                0,
                2,
            )
            .unwrap(),
        )
        .unwrap();
        s5.cursor = Some(CursorCompanion {
            x: f64::from(cap_x + 686),
            y: f64::from(cap_y + 98),
            label: None,
            color: COLOR_CANOPY,
            clip_rect: None,
        });
        save_scenario(
            out_dir,
            "5_overlay_main_minimized",
            &bg,
            cap_w,
            cap_h,
            cap_x,
            cap_y,
            mon.scale,
            &s5,
            0,
        );

        // Clean shutdown check.
        ov.clear_all();
        ov.shutdown();
        if let Some(mut c) = child {
            if let Some(hwnd) = find_fixture_hwnd(c.id()) {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
