    use super::*;
    use super::candidates::*;
    use super::chain::*;
    use super::geom::*;
    use super::params::*;
    use super::preprocess::*;
    use super::refine::*;
    use super::s1::*;
    use image::DynamicImage;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn synthetic_subject_image() -> (Vec<f32>, usize, usize) {
        // Mirrors low-dose geometry: 400x600 target, source 1200x1800
        // (lam0 = 1/3). Bright-ish body ellipse on dark background and three
        // darker-inverted / brighter bones.
        let w = 400usize;
        let h = 600usize;
        let mut img = vec![0.0f32; w * h];
        // Full-height body strip so T12-level lateral samples stay in-body;
        // background remains the dominant histogram mode.
        for y in 0..h {
            for x in 110..290usize {
                img[y * w + x] = 100.0;
            }
        }
        // Synthetic rib-like lateral texture above L1 (T12 level) so the
        // anatomy anchor has a realistic positive rib cue instead of an
        // artificial advantage for upward-shifted chains.
        for y in 0..24usize {
            for x in 115..285usize {
                let stripe = ((x / 7) % 2) == 0;
                img[y * w + x] = if stripe { 230.0 } else { 40.0 };
            }
        }
        // Three bright bone octagons at target positions (200, 150/300/450).
        for &cy in &[150.0f64, 300.0, 450.0] {
            let hw = 28.0f64;
            let hh = 18.0f64;
            let poly = octagon(200.0, cy, hw, hh);
            fill_polygon(&mut img, w, h, &poly, 230.0);
        }
        (img, w, h)
    }

    fn octagon(cx: f64, cy: f64, hw: f64, hh: f64) -> Vec<[f64; 2]> {
        let chamfer = 0.35;
        vec![
            [cx - hw * (1.0 - chamfer), cy - hh],
            [cx + hw * (1.0 - chamfer), cy - hh],
            [cx + hw, cy - hh * (1.0 - chamfer)],
            [cx + hw, cy + hh * (1.0 - chamfer)],
            [cx + hw * (1.0 - chamfer), cy + hh],
            [cx - hw * (1.0 - chamfer), cy + hh],
            [cx - hw, cy + hh * (1.0 - chamfer)],
            [cx - hw, cy - hh * (1.0 - chamfer)],
        ]
    }

    fn fill_polygon(img: &mut [f32], w: usize, h: usize, points: &[[f64; 2]], value: f32) {
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        for p in points {
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
        }
        let y0 = (min_y.floor() as i32).max(0) as usize;
        let y1 = (max_y.ceil() as i32).min(h as i32 - 1) as usize;
        let x0 = (min_x.floor() as i32).max(0) as usize;
        let x1 = (max_x.ceil() as i32).min(w as i32 - 1) as usize;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let px = x as f64 + 0.5;
                let py = y as f64 + 0.5;
                if point_in_poly(px, py, points) {
                    img[y * w + x] = value;
                }
            }
        }
    }

    fn point_in_poly(x: f64, y: f64, points: &[[f64; 2]]) -> bool {
        let mut inside = false;
        let n = points.len();
        let mut j = n - 1;
        for i in 0..n {
            let pi = points[i];
            let pj = points[j];
            let intersect = ((pi[1] > y) != (pj[1] > y))
                && (x < (pj[0] - pi[0]) * (y - pi[1]) / (pj[1] - pi[1]) + pi[0]);
            if intersect {
                inside = !inside;
            }
            j = i;
        }
        inside
    }

    fn synthetic_templates() -> BTreeMap<String, Template> {
        let mut map = BTreeMap::new();
        // Source coordinates are 3x the target (1200x1800, lam0=1/3).
        for (level, cy_src) in [("L1", 450.0), ("L2", 900.0), ("L3", 1350.0)] {
            let cen = [600.0f64, cy_src];
            let hw = 84.0f64;
            let hh = 54.0f64;
            let chamfer = 0.35;
            let contour = vec![
                [cen[0] - hw * (1.0 - chamfer), cen[1] - hh],
                [cen[0] + hw * (1.0 - chamfer), cen[1] - hh],
                [cen[0] + hw, cen[1] - hh * (1.0 - chamfer)],
                [cen[0] + hw, cen[1] + hh * (1.0 - chamfer)],
                [cen[0] + hw * (1.0 - chamfer), cen[1] + hh],
                [cen[0] - hw * (1.0 - chamfer), cen[1] + hh],
                [cen[0] - hw, cen[1] + hh * (1.0 - chamfer)],
                [cen[0] - hw, cen[1] - hh * (1.0 - chamfer)],
            ];
            let template = Template::build(
                level,
                &contour,
                &[0, 1],
                "高剂量X线/R01.png",
                -1,
                2.0,
            )
            .unwrap();
            map.insert(level.to_string(), template);
        }
        map
    }

    fn synthetic_geoms(warnings: &mut Vec<String>) -> BTreeMap<String, LevelGeom> {
        build_level_geoms(&synthetic_templates(), 1800.0, warnings)
    }

    #[test]
    fn polarity_body_mask_and_dt_are_reasonable() {
        let (img, w, h) = synthetic_subject_image();
        let body = body_region(&img, w, h);
        assert_eq!(body.bg, 0);
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for (i, &v) in img.iter().enumerate() {
            if body.mask[i] {
                sum += v as f64;
                count += 1;
            }
        }
        let body_mean = sum / count as f64;
        assert!(body_mean > body.bg as f64);
        // Polarity rule: body brighter than background -> -1 (standard X-ray).
        let polarity = if body_mean < body.bg as f64 { 1 } else { -1 };
        assert_eq!(polarity, -1);
        // Distance transform at bone center should be deep inside the body.
        let idx = 150 * w + 200;
        assert!(body.dt[idx] > 40.0, "dt={}", body.dt[idx]);

        // Inverted intensity (dark body on bright background) flips polarity.
        let inv: Vec<f32> = img.iter().map(|&v| 255.0 - v).collect();
        let body_inv = body_region(&inv, w, h);
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for (i, &v) in inv.iter().enumerate() {
            if body_inv.mask[i] {
                sum += v as f64;
                count += 1;
            }
        }
        let mean_inv = sum / count as f64;
        assert!(mean_inv < body_inv.bg as f64);
        let polarity_inv = if mean_inv < body_inv.bg as f64 { 1 } else { -1 };
        assert_eq!(polarity_inv, 1);
    }

    #[test]
    fn coarse_localization_and_dp_recover_three_levels() {
        let (img, w, h) = synthetic_subject_image();
        // Inverted image variant should also produce a positive-polarity chain.
        for inverted in [false, true] {
            let img_use: Vec<f32> = if inverted {
                img.iter().map(|&v| 255.0 - v).collect()
            } else {
                img.clone()
            };
            let mut warnings = Vec::new();
            let geoms = synthetic_geoms(&mut warnings);
            assert!(warnings.iter().any(|w| w.starts_with("L4:")));
            let opts = LocateOptions::default();
            let mut warns = Vec::new();
            let out = run_core(
                &img_use, w, h, &geoms, 1800.0, &mut warns, &opts,
            )
            .unwrap();
            assert_eq!(out.polarity, if inverted { 1 } else { -1 });
            assert_eq!(out.selected.len(), 3, "warnings: {:?}", warns);
            for (level, expected_y) in [("L1", 150.0), ("L2", 300.0), ("L3", 450.0)] {
                let p = out.selected.get(level).expect("level selected");
                let err = ((p.cx - 200.0).powi(2) + (p.cy - expected_y).powi(2)).sqrt();
                assert!(err < 6.0, "{level} center error too large: {err}, {:?}", p);
                assert!((p.lam - 1.0 / 3.0).abs() < 0.025, "{level} lam={}", p.lam);
                assert!(p.phi_deg.abs() < 6.0, "{level} phi={}", p.phi_deg);
                assert!(p.score > 0.2, "{level} score={}", p.score);
            }
        }
    }

    #[test]
    fn dp_allows_missing_middle_level() {
        let mut warnings = Vec::new();
        let geoms = synthetic_geoms(&mut warnings);
        let mut pools: BTreeMap<String, Vec<CoarseCand>> = BTreeMap::new();
        let mk = |x: f64, y: f64, lam: f64, phi: f64| CoarseCand {
            score: 0.5,
            x,
            y,
            lam,
            phi,
        };
        pools.insert("L1".to_string(), vec![mk(200.0, 150.0, 1.0 / 3.0, 0.0)]);
        pools.insert("L3".to_string(), vec![mk(200.0, 450.0, 1.0 / 3.0, 0.0)]);
        let params = Params::default();
        let selected = dp_select(&geoms, &pools, &params);
        assert!(selected.contains_key("L1"));
        assert!(selected.contains_key("L3"));
        assert!(!selected.contains_key("L2"));
    }

    #[test]
    fn candidate_fields_are_parseable_and_preview_written() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let subject = root.join("S01");
        let low_dir = subject.join("低剂量X线序列");
        let high_dir = subject.join("高剂量X线");
        fs::create_dir_all(&low_dir).unwrap();
        fs::create_dir_all(&high_dir).unwrap();
        let (img, w, h) = synthetic_subject_image();

        let low_img = DynamicImage::ImageLuma8(
            image::GrayImage::from_fn(w as u32, h as u32, |x, y| {
                image::Luma([img[y as usize * w + x as usize].clamp(0.0, 255.0) as u8])
            }),
        )
        .to_luma8();
        // write PNG via DynamicImage
        {
            let source = DynamicImage::ImageLuma8(
                image::GrayImage::from_fn(1200, 1800, |_x, _y| image::Luma([10u8])),
            );
            source.save(high_dir.join("R01.png")).unwrap();
        }
        low_img.save(low_dir.join("f0001.png")).unwrap();

        let templates = synthetic_templates();
        let store = crate::store::SubjectStore::new(&subject).unwrap();
        fs::create_dir_all(subject.join(".anno")).unwrap();
        store.save_templates(&templates, None).unwrap();

        let out_path = root.join("preview.png");
        let options = LocateOptions {
            vertebrae: None,
            include_alternatives: true,
            max_alternatives: 2,
        };
        let result = locate_vertebrae(
            "S01",
            "低剂量X线序列",
            "f0001.png",
            Some(root),
            &options,
            Some(&out_path),
        )
        .unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["subject"], "S01");
        assert_eq!(result["series"], "低剂量X线序列");
        assert_eq!(result["image_size"][0], w as i64);
        assert_eq!(result["image_size"][1], h as i64);
        assert_eq!(result["polarity"], -1);
        assert_eq!(result["template_version"], 1);
        assert!(result["template_source"]
            .as_str()
            .unwrap()
            .contains("R01.png"));
        assert!(result["elapsed_ms"].is_u64());
        let candidates = result["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 3);
        let mut seen = BTreeSet::new();
        for cand in candidates {
            let level = cand["vertebra"].as_str().unwrap().to_string();
            seen.insert(level.clone());
            for key in [
                "vertebra",
                "cx",
                "cy",
                "lam",
                "phi_deg",
                "angle_deg",
                "sign",
                "template_version",
                "template_source",
                "score",
                "confidence",
                "source",
            ] {
                assert!(cand.get(key).is_some(), "missing {key} in candidate");
            }
            assert_eq!(cand["sign"], -1);
            assert_eq!(cand["source"], "global_localizer");
            assert!(cand["confidence"].as_f64().unwrap() >= 0.0);
            let phi = cand["phi_deg"].as_f64().unwrap();
            let angle = cand["angle_deg"].as_f64().unwrap();
            let base = templates[&level].endplate.angle_deg;
            let expected = geometry::wrap_deg(base + phi);
            let diff = ((angle - expected + 180.0).rem_euclid(360.0)) - 180.0;
            assert!(diff.abs() < 1e-4, "angle mismatch: {angle} vs {expected}");
        }
        assert!(seen.contains("L1") && seen.contains("L2") && seen.contains("L3"));
        let alts = result["alternatives"].as_object().unwrap();
        assert!(alts.contains_key("L1"));
        assert!(out_path.is_file());
        let bytes = fs::read(&out_path).unwrap();
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));

        // Vertex filter + no output path: only L1 returned and nothing written.
        let filter_opts = LocateOptions {
            vertebrae: Some(vec!["L1".to_string()]),
            include_alternatives: false,
            max_alternatives: 5,
        };
        let out2 = root.join("should_not_be_written.png");
        let filtered = locate_vertebrae(
            "S01",
            "低剂量X线序列",
            "f0001.png",
            Some(root),
            &filter_opts,
            None,
        )
        .unwrap();
        assert_eq!(filtered["candidates"].as_array().unwrap().len(), 1);
        assert_eq!(filtered["candidates"][0]["vertebra"], "L1");
        assert!(!out2.exists());
    }

    fn save_real_predictions(
        result: &Value,
        out_dir: &Path,
        tag: &str,
    ) -> Result<(), String> {
        fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
        let path = out_dir.join(format!("{tag}.json"));
        let text = serde_json::to_string_pretty(result).map_err(|e| e.to_string())?;
        fs::write(path, text).map_err(|e| e.to_string())
    }

    /// Real-frame smoke test. Must be explicitly enabled with environment
    /// variables; returns immediately (no work, no files) when unset.
    ///
    /// Environment:
    /// - `LL_LOCALIZE_DATA_ROOT`: data root (e.g. raw dir or temp subject copy)
    /// - `LL_LOCALIZE_SUBJECT`: subject folder name (default `0001`)
    /// - `LL_LOCALIZE_CASES`: `series|frame|tag;series|frame|tag` (optional)
    /// - `LL_LOCALIZE_OUT`: output directory (default temp dir)
    #[test]
    #[ignore]
    fn real_frames_smoke() {
        let Ok(data_root) = std::env::var("LL_LOCALIZE_DATA_ROOT") else {
            return;
        };
        let data_root = PathBuf::from(data_root);
        let subject =
            std::env::var("LL_LOCALIZE_SUBJECT").unwrap_or_else(|_| "0001".to_string());
        let out_dir = std::env::var("LL_LOCALIZE_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("rust-localize"));
        let cases_raw = std::env::var("LL_LOCALIZE_CASES").unwrap_or_else(|_| {
            "低剂量X线序列|f0233.jpg|f0233;低剂量X线序列|f0003.jpg|f0003;高剂量X线|R01.jpg|R01"
                .to_string()
        });
        for case in cases_raw.split(';').filter(|s| !s.trim().is_empty()) {
            let parts: Vec<&str> = case.split('|').collect();
            if parts.len() < 3 {
                continue;
            }
            let (series, frame, tag) = (parts[0], parts[1], parts[2]);
            let preview = out_dir.join(format!("{tag}_preview.png"));
            let options = LocateOptions {
                vertebrae: None,
                include_alternatives: std::env::var("LL_LOCALIZE_ALT").is_ok(),
                max_alternatives: std::env::var("LL_LOCALIZE_ALT")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(5),
            };
            match locate_vertebrae(
                &subject,
                series,
                frame,
                Some(&data_root),
                &options,
                Some(&preview),
            ) {
                Ok(value) => {
                    eprintln!(
                        "{tag}: elapsed_ms={} polarity={} candidates={} warnings={}",
                        value["elapsed_ms"],
                        value["polarity"],
                        value["candidates"].as_array().map(|a| a.len()).unwrap_or(0),
                        value["warnings"]
                    );
                    save_real_predictions(&value, &out_dir, tag).unwrap();
                }
                Err(err) => {
                    panic!("{tag} failed: {err}");
                }
            }
        }
    }

    #[test]
    fn s1_specialized_search_recovers_visible_s1_and_rejects_weak_evidence() {
        let w = 400usize;
        let h = 600usize;
        let mut img = vec![0.0f32; w * h];
        let (ex, ey, rx, ry) = (200.0f64, 300.0f64, 150.0, 280.0);
        for y in 0..h {
            for x in 0..w {
                let dx = (x as f64 + 0.5 - ex) / rx;
                let dy = (y as f64 + 0.5 - ey) / ry;
                if dx * dx + dy * dy <= 1.0 {
                    img[y * w + x] = 100.0;
                }
            }
        }
        // Only a visible S1 body exists (no other bones to create false edges).
        let s1_poly = octagon(256.0, 495.0, 28.0, 18.0);
        fill_polygon(&mut img, w, h, &s1_poly, 230.0);

        let mut templates = BTreeMap::new();
        for (level, cx, cy) in [("L5", 600.0, 1350.0), ("S1", 768.0, 1575.0)] {
            let contour = octagon(cx, cy, 84.0, 54.0);
            let template = Template::build(
                level,
                &contour,
                &[0, 1],
                "高剂量X线/R01.png",
                -1,
                2.0,
            )
            .unwrap();
            templates.insert(level.to_string(), template);
        }
        let mut warnings = Vec::new();
        let geoms = build_level_geoms(&templates, 1800.0, &mut warnings);
        let params = Params::default();
        let lam0 = h as f64 / 1800.0;
        let scale = lam0 / (958.0 / 2874.0);
        let sigma = params.sigma0 * scale;
        let (gx, gy) = sobel_normalized_preprocess(&img, w, h, sigma, &params);
        let body = body_region(&img, w, h);
        let mut refined = BTreeMap::new();
        refined.insert(
            "L5".to_string(),
            RefinedPlacement {
                cx: 200.0,
                cy: 420.0,
                lam: 1.0 / 3.0,
                phi_deg: 0.0,
                score: 0.5,
                confidence: None,
            },
        );
        let found = run_s1_specialized(
            &img,
            &gx,
            &gy,
            w,
            h,
            &geoms,
            &refined,
            &body.mask,
            -1.0,
            lam0,
        )
        .expect("S1 search should return an outcome");
        let placement = found
            .placement
            .expect("visible S1 should be accepted at medium/high tier");
        assert!((placement.cx - 256.0).abs() < 12.0, "cx={}", placement.cx);
        assert!((placement.cy - 495.0).abs() < 12.0, "cy={}", placement.cy);
        assert!(placement.score > 0.30, "comb score={}", placement.score);
        assert!(matches!(found.tier.as_str(), "high" | "medium"));
        let conf = placement.confidence.unwrap_or(0.0);
        assert!(conf > 0.3 && conf < 0.95, "confidence={conf}");

        // No gradient evidence -> tier stays very_low and S1 is not filled.
        let zeros = vec![0.0f32; w * h];
        let body_zero = body_region(&zeros, w, h);
        let outcome = run_s1_specialized(
            &zeros,
            &zeros,
            &zeros,
            w,
            h,
            &geoms,
            &refined,
            &body_zero.mask,
            -1.0,
            lam0,
        )
        .expect("S1 search should still classify weak evidence");
        assert!(outcome.placement.is_none());
        assert!(
            matches!(outcome.tier.as_str(), "very_low" | "low" | "out_of_fov"),
            "tier={}",
            outcome.tier
        );
    }

    #[test]
    fn s1_tier_thresholds_match_prototype_calibration() {
        // Low-dose cases (from prototype B's 9-frame calibration table).
        let low_cases = [
            // (comb, ep, ep_pos_frac, z_ep, raw_line_snr, prior_pen, expected tier/action)
            (0.463, 0.499, 1.00, 2.77, 0.64, 0.030, "medium", "candidate_visible_low_contrast_review"),
            (0.431, 0.529, 1.00, 2.58, 0.71, 0.038, "low", "default_missing_review"),
            (0.238, 0.288, 0.89, 1.49, 0.75, 0.054, "very_low", "do_not_fill_missing"),
            (0.226, 0.305, 0.79, 1.11, 0.41, 0.067, "very_low", "do_not_fill_missing"),
            (0.253, 0.332, 0.84, 1.42, 0.82, 0.054, "very_low", "do_not_fill_missing"),
            (0.262, 0.286, 0.84, 1.38, 0.71, 0.056, "very_low", "do_not_fill_missing"),
        ];
        for (comb, ep, frac, z, snr, pen, tier, action) in low_cases {
            let got = classify_s1_tier(true, comb, ep, frac, z, snr, pen, true);
            assert_eq!(got, (tier, action), "low case comb={comb}");
        }
        // High-dose cases.
        let high_cases = [
            (0.613, 0.656, 1.00, 3.43, 4.66, 0.023, "high", "auto_fill"),
            (0.507, 0.706, 1.00, 3.20, 7.71, 0.065, "high", "auto_fill"),
            (0.395, 0.500, 0.89, 2.52, 4.25, 0.182, "medium", "fill_with_review"),
        ];
        for (comb, ep, frac, z, snr, pen, tier, action) in high_cases {
            let got = classify_s1_tier(false, comb, ep, frac, z, snr, pen, true);
            assert_eq!(got, (tier, action), "high case comb={comb}");
        }
        // Out-of-FOV always overrides.
        assert_eq!(
            classify_s1_tier(false, 0.61, 0.66, 1.0, 3.4, 4.6, 0.02, false),
            ("out_of_fov", "do_not_fill_or_missing_but_review_fov")
        );
        // Confidence calibration stays ordered and not inflated.
        let c_high = s1_tier_confidence("high", 0.613);
        let c_med = s1_tier_confidence("medium", 0.463);
        let c_low = s1_tier_confidence("low", 0.431);
        assert!(c_high > c_med && c_med > c_low && c_high <= 0.90);
        assert!(c_med <= 0.55);
    }
