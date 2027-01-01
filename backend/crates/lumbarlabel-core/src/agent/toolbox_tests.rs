    use super::*;
    use crate::models::{Measurement, MissingRecord, Template, Transform};
    use crate::store::SubjectStore;
    use serde_json::json;
    use tempfile::tempdir;

    fn make_image(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut img = image::GrayImage::new(160, 120);
        for y in 0..120u32 {
            for x in 0..160u32 {
                let v = (110.0
                    + 30.0 * ((x as f32) / 7.0).sin() * ((y as f32) / 5.0).cos())
                    .clamp(0.0, 255.0) as u8;
                img.put_pixel(x, y, image::Luma([v]));
            }
        }
        img.save(path).unwrap();
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        data_root: PathBuf,
        subject_root: PathBuf,
        image_path: PathBuf,
    }

    fn make_fixture() -> Fixture {
        let temp = tempdir().unwrap();
        let data_root = temp.path().join("data");
        let subject_root = data_root.join("0001");
        let series_dir = subject_root.join("高剂量X线");
        for name in ["R01.jpg", "R02.jpg", "R03.jpg"] {
            make_image(&series_dir.join(name));
        }
        let mut session = Session::new(&subject_root).unwrap();
        for vertebra in ["L1", "L2"] {
            let mut template = Template::build(
                vertebra,
                &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
                &[0, 1],
                "高剂量X线/R01.jpg",
                1,
                1.0,
            )
            .unwrap();
            session.save_template(&mut template).unwrap();
        }
        let image_path = series_dir.join("R01.jpg");
        Fixture {
            _temp: temp,
            data_root,
            subject_root,
            image_path,
        }
    }

    fn make_job(
        fixture: &Fixture,
        task: &str,
        vertebra: Option<&str>,
        repeat: Option<&str>,
    ) -> Arc<AgentJob> {
        Arc::new(
            AgentJob::new(
                "agent_test",
                "0001",
                "高剂量X线",
                "R01.jpg",
                repeat,
                task,
                vertebra,
                1000.0,
                12,
            )
            .with_subject_root(Some(fixture.subject_root.clone()))
            .with_frame_count(1),
        )
    }

    fn make_toolbox(
        fixture: &Fixture,
        job: Arc<AgentJob>,
        allowed_vertebrae: Option<HashSet<String>>,
    ) -> AgentToolbox {
        let workdir = fixture.data_root.join("work").join("tb");
        let config = AgentConfig::default();
        AgentToolbox::new(
            &fixture.data_root,
            job,
            config,
            workdir,
            None,
            allowed_vertebrae,
        )
        .unwrap()
    }

    fn draft_args() -> Value {
        json!({
            "vertebra": "L1",
            "cx": 70,
            "cy": 50,
            "lam": 0.8,
            "phi_deg": 0,
            "template_version": 1,
        })
    }

    #[test]
    fn tool_schemas_and_policy_follow_task_and_repeat_scope() {
        let fixture = make_fixture();
        let mut review = make_toolbox(&fixture, make_job(&fixture, "review", None, None), None);
        let names: Vec<String> = review
            .tool_schemas()
            .iter()
            .map(|schema| schema["function"]["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "get_annotation_guide",
                "get_frame_context",
                "list_templates",
                "get_qc_issues"
            ]
        );
        assert_eq!(
            review.execute("save_draft", &draft_args()).unwrap_err(),
            "tool not available: save_draft"
        );
        assert_eq!(
            review.execute("unknown", &json!({})).unwrap_err(),
            "tool not available: unknown"
        );
        assert_eq!(
            review.execute("get_frame_context", &json!([])).unwrap_err(),
            "tool arguments must be an object"
        );

        let repeat = make_toolbox(
            &fixture,
            make_job(&fixture, "review", None, Some("R2")),
            None,
        );
        let repeat_names: Vec<String> = repeat
            .tool_schemas()
            .iter()
            .map(|schema| schema["function"]["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            repeat_names,
            vec!["get_annotation_guide", "get_frame_context", "list_templates"]
        );

        let annotate = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        assert_eq!(annotate.tool_schemas().len(), 16);
        let annotate_names: Vec<String> = annotate
            .tool_schemas()
            .iter()
            .map(|schema| schema["function"]["name"].as_str().unwrap().to_string())
            .collect();
        for name in ["locate_vertebrae", "render_bone_enhanced"] {
            assert!(annotate_names.contains(&name.to_string()), "missing {name}");
        }
        let repeat_annotate = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), Some("R2")),
            None,
        );
        let names: Vec<String> = repeat_annotate
            .tool_schemas()
            .iter()
            .filter_map(|schema| {
                schema["function"]["name"].as_str().map(str::to_string)
            })
            .collect();
        assert!(!names.contains(&"track_from_previous".to_string()));
        assert!(!names.contains(&"get_qc_issues".to_string()));
        assert!(names.contains(&"save_draft".to_string()));
    }

    #[test]
    fn blind_context_hides_primary_annotations_in_repeat_scope() {
        let fixture = make_fixture();
        // Put a confirmed primary L1 annotation.
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut measurement = Measurement::from_template(
            &template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        measurement.vertebra = "L1".to_string();
        measurement.review_state = "confirmed".to_string();
        measurement.source = "human".to_string();
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(measurement).unwrap();

        // Primary context includes the annotation.
        let mut primary = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let (primary_ctx, _) = primary
            .execute("get_frame_context", &json!({}))
            .unwrap();
        assert!(primary_ctx["annotations"].get("L1").is_some());

        // Repeated blind context hides it completely.
        let mut blind = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), Some("R2")),
            None,
        );
        let (ctx, _) = blind.execute("get_frame_context", &json!({})).unwrap();
        assert_eq!(ctx["existing_hidden"], true);
        assert_eq!(ctx["frame_status"], "hidden");
        assert_eq!(ctx["annotations"], json!({}));
        assert_eq!(ctx["blind_repeat"], "R2");
        assert_eq!(ctx["unrecorded"], json!(VERTEBRAE));
        assert!(ctx["templates"]["L1"].is_array());
        assert!(!ctx.to_string().contains("66"));
    }

    #[test]
    fn render_controls_and_preview_bytes_are_tracked() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (result, images) = toolbox
            .execute(
                "render_vertebra",
                &json!({
                    "vertebra": "L1",
                    "candidate": {
                        "vertebra": "L1",
                        "cx": 70,
                        "cy": 50,
                        "lam": 0.8,
                        "phi_deg": 0,
                    },
                }),
            )
            .unwrap();
        assert_eq!(images.len(), 1);
        assert!(images[0].starts_with(b"\x89PNG"));
        assert!(result.get("path").is_none());
        assert!(result.get("contour").is_none());
        assert_eq!(result["vertebra"], "L1");
        assert_eq!(result["candidate"]["input_mode"], "transform");
        assert_eq!(toolbox.take_latest_preview().unwrap(), images[0]);
        assert!(toolbox.take_latest_preview().is_none());
        assert_eq!(toolbox.render_counter, 1);
        assert!(!fixture
            .data_root
            .join("work")
            .join("tb")
            .join("render_1.png")
            .exists());

        // Candidate cache allows rendering by vertebra without re-sending.
        let chain = toolbox
            .execute(
                "propose_chain_from_seed",
                &json!({
                    "vertebra": "L1",
                    "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                }),
            )
            .unwrap();
        assert_eq!(chain.0["found"], true);
        let cached = toolbox.candidate_cache.get("L1").cloned().unwrap();
        assert!(cached.get("cx").is_some());

        // Non-preview tools return no images.
        let (grid, grid_images) = toolbox
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap_or_else(|err| panic!("render_grid failed: {err}"));
        assert_eq!(grid_images.len(), 1);
        assert_eq!(grid["rows"], 2);

        let (guide, no_images) = toolbox
            .execute("get_annotation_guide", &json!({}))
            .unwrap();
        assert!(guide.as_str().unwrap().contains("标注指南"));
        assert!(no_images.is_empty());
    }

    #[test]
    fn fit_template_tool_returns_candidate_and_caches_it_without_writing() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let target = toolbox.write_target_path().unwrap();
        let (result, images) = toolbox
            .execute(
                "fit_template",
                &json!({
                    "vertebra": "L1",
                    "candidate": {
                        "vertebra": "L1",
                        "cx": 72, "cy": 52, "lam": 0.82, "phi_deg": 1.0,
                        "template_version": 1
                    },
                    "search_radius": 8,
                    "max_candidates": 3
                }),
            )
            .unwrap();
        assert!(images.is_empty());
        assert_eq!(result["ok"], true);
        assert_eq!(result["vertebra"], "L1");
        assert_eq!(result["candidate"]["vertebra"], "L1");
        assert_eq!(result["candidate"]["input_mode"], "fit");
        assert!(result["candidate"]["cx"].as_f64().unwrap().is_finite());
        assert!(result["candidates"].as_array().unwrap().len() >= 1);
        assert!(result["candidates"].as_array().unwrap().len() <= 3);
        assert!(result["score"].as_f64().unwrap() >= 0.0);
        assert_eq!(result["initial"]["cx"], 72.0);
        assert!(toolbox.candidate_cache.contains_key("L1"));
        assert!(!target.exists(), "fit_template must not write annotations");
        // The cached candidate can be rendered without re-sending it.
        let (rendered, _) = toolbox
            .execute(
                "render_vertebra",
                &json!({"vertebra": "L1", "show_existing": false}),
            )
            .unwrap();
        assert_eq!(rendered["candidate"]["vertebra"], "L1");
        let fit_cx = result["candidate"]["cx"].as_f64().unwrap();
        let rendered_cx = rendered["candidate"]["cx"].as_f64().unwrap();
        assert!(
            (rendered_cx - fit_cx).abs() < 1.0,
            "cached fit candidate should be used: fit={fit_cx} rendered={rendered_cx}"
        );
    }

    #[test]
    fn render_argument_validation_matches_python_messages() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        assert_eq!(
            toolbox
                .execute("render_template", &json!({"vertebra": "XX"}))
                .unwrap_err(),
            "unknown vertebra: XX"
        );
        assert_eq!(
            toolbox
                .execute("render_vertebra", &json!({"vertebra": "XX"}))
                .unwrap_err(),
            "unknown vertebra: 'XX'; pass vertebra (L1..S1) or candidate.vertebra"
        );
        assert_eq!(
            toolbox
                .execute("render_frame", &json!({"candidates": "bad"}))
                .unwrap_err(),
            "candidates must be a list or object"
        );
        assert_eq!(
            toolbox
                .execute("render_landmarks", &json!({"landmarks": []}))
                .unwrap_err(),
            "landmarks must be a non-empty list"
        );
        assert_eq!(
            toolbox
                .execute("list_templates", &json!({"vertebra": "XX"}))
                .unwrap_err(),
            "unknown vertebra: XX"
        );
        assert_eq!(
            toolbox
                .execute("adjust_candidate", &json!({"candidate": "x"}))
                .unwrap_err(),
            "candidate must be an object"
        );
        assert_eq!(
            toolbox
                .execute("fit_template", &json!({"vertebra": "XX"}))
                .unwrap_err(),
            "unknown vertebra: XX"
        );
        let missing_initial = toolbox
            .execute("fit_template", &json!({"vertebra": "L1"}))
            .unwrap_err();
        assert!(missing_initial.contains("provide candidate or explicit"), "{missing_initial}");
        assert_eq!(
            toolbox
                .execute("propose_chain_from_seeds", &json!({"seeds": [{"vertebra":"L1"}]}))
                .unwrap_err(),
            "seeds must be a list of at least 2 candidates"
        );
        assert_eq!(
            toolbox
                .execute("track_from_previous", &json!({"vertebrae": ["XX"]}))
                .unwrap_err(),
            "vertebrae must be a list of L1..S1"
        );
        assert_eq!(
            toolbox
                .execute("mark_missing", &json!({"vertebra": "L1", "reason": "weird"}))
                .unwrap_err(),
            "unknown missing reason: weird"
        );
        assert_eq!(
            toolbox
                .execute("locate_vertebrae", &json!({"vertebrae": ["XX"]}))
                .unwrap_err(),
            "vertebrae must be a list of L1..S1"
        );
    }

    #[test]
    fn save_draft_writes_llm_draft_and_rejects_duplicates_and_manual_drafts() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let (tool_result, images) = toolbox
            .execute("save_draft", &draft_args())
            .unwrap();
        assert!(images.is_empty());
        assert_eq!(tool_result["ok"], true);
        assert_eq!(tool_result["saved"], true);
        assert_eq!(tool_result["result"]["vertebra"], "L1");
        assert_eq!(tool_result["result"]["review_state"], "draft");
        assert_eq!(tool_result["result"]["source"], "llm");
        assert_eq!(tool_result["result"]["frame"], "R01.jpg");
        assert_eq!(toolbox.drafts.len(), 1);
        assert_eq!(toolbox.drafts[0]["vertebra"], "L1");
        assert_eq!(toolbox.wrote, true);
        assert_eq!(toolbox.last_write_summary, "已保存 L1 草稿");
        assert!(toolbox.write_complete());
        // Annotation file now exists with draft.
        let target = toolbox.write_target_path().unwrap();
        assert!(target.exists());
        let store = SubjectStore::new(&fixture.subject_root).unwrap();
        let saved = store.load_frame(&fixture.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "draft");
        assert_eq!(saved.vertebrae["L1"].source, "llm");
        // Same vertebra twice in same run refused (interleave a read so the
        // adjacent-identical-call guard does not mask the duplicate-write rule).
        toolbox.execute("get_frame_context", &json!({})).unwrap();
        let err = toolbox.execute("save_draft", &draft_args()).unwrap_err();
        assert!(err.contains("already saved or marked missing in this run"), "{err}");

        // Another task: manual human draft is never overwritten and is skipped.
        let fixture2 = make_fixture();
        let mut session = Session::new(&fixture2.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut human = Measurement::from_template(
            &template,
            &Transform {
                cx: 60.0,
                cy: 45.0,
                lam: 0.8,
                phi_deg: 0.0,
            },
        );
        human.vertebra = "L1".to_string();
        human.review_state = "draft".to_string();
        human.source = "human".to_string();
        session.open_image(&fixture2.image_path, 160, 120);
        session.add_measurement(human).unwrap();
        let mut toolbox = make_toolbox(
            &fixture2,
            make_job(&fixture2, "annotate_frame", None, None),
            None,
        );
        let mut two = draft_args();
        two["vertebra"] = json!("L1");
        // All manual -> error.
        let err = toolbox.execute("save_draft", &two).unwrap_err();
        assert!(err.contains("refusing to overwrite manual draft(s)"), "{err}");
        assert!(err.contains("existing non-LLM measurement draft") || err.contains("existing non-LLM"));
        // Batch with one clean L2 + one manual L1 saves L2 and warns.
        let (batch, _) = toolbox
            .execute(
                "save_drafts",
                &json!({
                    "candidates": [
                        draft_args(),
                        {
                            "vertebra": "L2",
                            "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                            "template_version": 1
                        }
                    ]
                }),
            )
            .unwrap();
        assert_eq!(batch["ok"], true);
        assert_eq!(batch["saved"], 1);
        assert_eq!(batch["skipped"].as_array().unwrap().len(), 1);
        assert!(toolbox
            .job
            .warnings()
            .iter()
            .any(|warning| warning.contains("人工草稿未覆盖")));
        let saved = SubjectStore::new(&fixture2.subject_root)
            .unwrap()
            .load_frame(&fixture2.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].source, "human");
        assert_eq!(saved.vertebrae["L1"].centroid, [60.0, 45.0]);
        assert_eq!(saved.vertebrae["L2"].source, "llm");
    }

    #[test]
    fn confirmed_records_are_rejected_and_target_scope_enforced() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut confirmed = Measurement::from_template(
            &template,
            &Transform {
                cx: 68.0,
                cy: 48.0,
                lam: 0.9,
                phi_deg: 1.0,
            },
        );
        confirmed.vertebra = "L1".to_string();
        confirmed.review_state = "confirmed".to_string();
        confirmed.source = "human".to_string();
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(confirmed).unwrap();

        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let err = toolbox.execute("save_draft", &draft_args()).unwrap_err();
        assert!(err.contains("confirmed"), "{err}");
        // Target scope refuses L2 before even reaching draft write.
        let mut l2 = draft_args();
        l2["vertebra"] = json!("L2");
        let err = toolbox.execute("save_draft", &l2).unwrap_err();
        assert!(err.contains("this task only allows L1"), "{err}");
        // Review task refuses writes (not even available).
        let mut review = make_toolbox(
            &fixture,
            make_job(&fixture, "review", None, None),
            None,
        );
        assert_eq!(
            review.execute("mark_missing", &json!({"vertebra": "L1"})).unwrap_err(),
            "tool not available: mark_missing"
        );

        // Allowed pending vertebrae subset enforced.
        let fixture2 = make_fixture();
        let mut allowed = HashSet::new();
        allowed.insert("L1".to_string());
        let mut pending = make_toolbox(
            &fixture2,
            make_job(&fixture2, "track_frames", None, None),
            Some(allowed),
        );
        let err = pending.execute("save_draft", &l2).unwrap_err();
        assert!(err.contains("L2 is not a pending target level for R01.jpg"), "{err}");
        let (saved, _) = pending.execute("save_draft", &draft_args()).unwrap();
        assert_eq!(saved["ok"], true);
        assert!(pending.write_complete());
    }

    #[test]
    fn mark_missing_writes_draft_and_repeat_writes_stay_isolated() {
        let fixture = make_fixture();
        // Primary confirmed L1.
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut primary = Measurement::from_template(
            &template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        primary.vertebra = "L1".to_string();
        primary.review_state = "confirmed".to_string();
        primary.source = "human".to_string();
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(primary).unwrap();

        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (missing, _) = toolbox
            .execute(
                "mark_missing",
                &json!({"vertebra": "L2", "reason": "occluded", "note": "重叠"}),
            )
            .unwrap();
        assert_eq!(missing["ok"], true);
        assert_eq!(missing["review_state"], "draft");
        assert_eq!(missing["source"], "llm");
        assert_eq!(missing["reason"], "occluded");
        assert_eq!(toolbox.missing.len(), 1);
        assert_eq!(toolbox.missing[0]["note"], "重叠");
        assert_eq!(toolbox.last_write_summary, "已标记 L2 缺失");
        assert!(toolbox.wrote);

        // Repeat job is blind and writes only repeat-scoped draft.
        let mut blind = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), Some("R2")),
            None,
        );
        let (saved, _) = blind.execute("save_draft", &draft_args()).unwrap();
        assert_eq!(saved["ok"], true);
        let repeat_target = blind.write_target_path().unwrap();
        assert!(repeat_target.exists());
        let repeat_frame = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .load_repeat(&fixture.image_path, "R2", 160, 120)
            .unwrap();
        assert_eq!(repeat_frame.vertebrae["L1"].review_state, "draft");
        assert_eq!(repeat_frame.vertebrae["L1"].source, "llm");
        // Primary annotation untouched.
        let primary_frame = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .load_frame(&fixture.image_path, 160, 120);
        assert_eq!(primary_frame.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(primary_frame.vertebrae["L1"].source, "human");

        // mark_missing with existing confirmed repeat record is rejected.
        let mut repeat_confirmed = Session::new(&fixture.subject_root).unwrap();
        let mut missing_record = MissingRecord::new("L1");
        missing_record.review_state = "confirmed".to_string();
        missing_record.source = "human".to_string();
        repeat_confirmed
            .open_repeat(&fixture.image_path, "R3", 160, 120)
            .unwrap();
        repeat_confirmed.mark_missing(missing_record).unwrap();
        let mut blind2 = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), Some("R3")),
            None,
        );
        let err = blind2
            .execute("mark_missing", &json!({"vertebra": "L1"}))
            .unwrap_err();
        assert!(err.contains("confirmed"), "{err}");
        // Blind get_qc_issues is unavailable.
        let err = blind2.execute("get_qc_issues", &json!({})).unwrap_err();
        assert_eq!(err, "tool not available: get_qc_issues");
        // Repeat track_from_previous is excluded from schema/dispatch.
        let err = blind2
            .execute("track_from_previous", &json!({}))
            .unwrap_err();
        assert_eq!(err, "tool not available: track_from_previous");
    }

    #[test]
    fn adjust_and_batch_validation_edges() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (adjusted, _) = toolbox
            .execute(
                "adjust_candidate",
                &json!({
                    "candidate": {
                        "vertebra": "L1",
                        "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0
                    },
                    "dx": 2.0, "dy": -1.0, "scale_factor": 1.1, "rotate_deg": 3.0
                }),
            )
            .unwrap();
        assert_eq!(adjusted["cx"], 72.0);
        assert_eq!(adjusted["cy"], 49.0);
        assert_eq!(adjusted["lam"], 0.88);
        assert_eq!(adjusted["phi_deg"], 3.0);

        assert_eq!(
            toolbox
                .execute("save_drafts", &json!({"candidates": "bad"}))
                .unwrap_err(),
            "candidates must be a list"
        );
        assert_eq!(
            toolbox
                .execute("save_drafts", &json!({"candidates": []}))
                .unwrap_err(),
            "candidates must not be empty"
        );
        let too_many: Vec<Value> = (0..7).map(|_| draft_args()).collect();
        let err = toolbox
            .execute("save_drafts", &json!({"candidates": too_many}))
            .unwrap_err();
        assert_eq!(err, "at most 6 candidates per call");

        let (templates, _) = toolbox
            .execute("list_templates", &json!({"vertebra": "L1"}))
            .unwrap();
        assert!(templates["templates"]["L1"].is_array());
        let (ctx, _) = toolbox.execute("get_frame_context", &json!({})).unwrap();
        assert_eq!(ctx["subject"], "0001");
        assert_eq!(ctx["frame"], "R01.jpg");
        let (track, _) = toolbox
            .execute("track_from_previous", &json!({"vertebrae": ["L1"]}))
            .unwrap();
        assert_eq!(track["found"], false);
    }
    #[test]
    fn templates_expose_source_size_scale_hints_and_frame_completion() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (listed, _) = toolbox.execute("list_templates", &json!({})).unwrap();
        let item = &listed["templates"]["L1"][0];
        assert_eq!(item["source_image_size"], json!([160, 120]));
        assert_eq!(item["template_coordinate_frame"], "source_image");
        assert_eq!(item["matches_current_frame_size"], true);
        let hint = item["initial_lam_hint"].as_f64().unwrap();
        assert!((hint - 1.0).abs() < 1e-6, "{hint}");
        let (context, _) = toolbox.execute("get_frame_context", &json!({})).unwrap();
        assert_eq!(context["templates"]["L1"][0]["source_image_size"], json!([160, 120]));
        assert_eq!(context["templates"]["L1"][0]["matches_current_frame_size"], true);
        assert_eq!(toolbox.required_levels(), ["L1", "L2"]);
        assert_eq!(toolbox.pending_remaining(), ["L1", "L2"]);
        assert!(!toolbox.write_complete());
        let l2 = json!({
            "vertebra": "L2", "cx": 70, "cy": 50, "lam": 0.8,
            "phi_deg": 0, "template_version": 1
        });
        let (saved, _) = toolbox
            .execute("save_drafts", &json!({"candidates": [draft_args(), l2]}))
            .unwrap();
        assert_eq!(saved["saved"], 2);
        assert!(toolbox.pending_remaining().is_empty());
        assert!(toolbox.write_complete());
        assert_eq!(toolbox.completion_summary(), "已保存 L1、L2 草稿");
    }

    fn confirmed_measurement(template: &Template, vertebra: &str) -> Measurement {
        let mut measurement = Measurement::from_template(
            template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        measurement.vertebra = vertebra.to_string();
        measurement.review_state = "confirmed".to_string();
        measurement.source = "human".to_string();
        measurement
    }

    #[test]
    fn annotate_frame_targets_only_unrecorded_levels_and_keeps_explicit_targets() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        session.open_image(&fixture.image_path, 160, 120);
        session
            .add_measurement(confirmed_measurement(&template, "L1"))
            .unwrap();

        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        assert_eq!(toolbox.required_levels(), ["L2"]);
        assert_eq!(toolbox.pending_remaining(), ["L2"]);
        assert!(!toolbox.write_complete());
        let l2 = json!({
            "vertebra": "L2", "cx": 70, "cy": 50, "lam": 0.8,
            "phi_deg": 0, "template_version": 1
        });
        let (saved, _) = toolbox.execute("save_draft", &l2).unwrap();
        assert_eq!(saved["ok"], true);
        assert!(toolbox.pending_remaining().is_empty());
        assert!(toolbox.write_complete());

        // Explicit annotate_vertebra still targets its requested level and
        // surfaces the confirmed overwrite conflict.
        let mut explicit = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        assert_eq!(explicit.required_levels(), ["L1"]);
        assert_eq!(explicit.pending_remaining(), ["L1"]);
        let err = explicit.execute("save_draft", &draft_args()).unwrap_err();
        assert!(err.contains("confirmed"), "{err}");
    }

    #[test]
    fn annotate_frame_with_all_levels_recorded_has_no_targets() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let l1 = session.template("L1").unwrap().clone();
        session.open_image(&fixture.image_path, 160, 120);
        session
            .add_measurement(confirmed_measurement(&l1, "L1"))
            .unwrap();
        let mut missing = MissingRecord::new("L2");
        missing.review_state = "confirmed".to_string();
        missing.source = "human".to_string();
        session.mark_missing(missing).unwrap();

        let toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        assert!(toolbox.required_levels().is_empty());
        assert!(toolbox.pending_remaining().is_empty());
    }

    #[test]
    fn annotate_frame_repeat_targets_read_repeat_records_only() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let l1 = session.template("L1").unwrap().clone();
        session.open_image(&fixture.image_path, 160, 120);
        session
            .add_measurement(confirmed_measurement(&l1, "L1"))
            .unwrap();
        let mut primary_missing = MissingRecord::new("L2");
        primary_missing.review_state = "confirmed".to_string();
        primary_missing.source = "human".to_string();
        session.mark_missing(primary_missing).unwrap();

        // Primary frame is fully recorded, but the blind repeat is empty so
        // both templated levels are still pending in repeat scope.
        let repeat_job = make_job(&fixture, "annotate_frame", None, Some("R2"));
        let repeat = make_toolbox(&fixture, repeat_job, None);
        assert_eq!(repeat.required_levels(), ["L1", "L2"]);
        assert_eq!(repeat.pending_remaining(), ["L1", "L2"]);
        let repeat_path = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .repeat_path(&fixture.image_path, "R2")
            .unwrap();
        assert!(
            !repeat_path.exists(),
            "constructing the toolbox must not create repeat files"
        );

        // Recording L2 in the repeat leaves L1 pending, even though L1 is
        // confirmed on the primary frame (no primary leak into targets).
        let mut repeat_session = Session::new(&fixture.subject_root).unwrap();
        let l2 = repeat_session.template("L2").unwrap().clone();
        repeat_session
            .open_repeat(&fixture.image_path, "R2", 160, 120)
            .unwrap();
        repeat_session
            .add_measurement(confirmed_measurement(&l2, "L2"))
            .unwrap();
        let repeat_after = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, Some("R2")),
            None,
        );
        assert_eq!(repeat_after.required_levels(), ["L1"]);
        assert_eq!(repeat_after.pending_remaining(), ["L1"]);
    }

    fn add_template(fixture: &Fixture, vertebra: &str) {
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let mut template = Template::build(
            vertebra,
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "高剂量X线/R01.jpg",
            1,
            1.0,
        )
        .unwrap();
        session.save_template(&mut template).unwrap();
    }

    fn vertebra_render_args(vertebra: &str, cx: f64) -> Value {
        json!({
            "vertebra": vertebra,
            "candidate": {
                "vertebra": vertebra,
                "cx": cx,
                "cy": 50.0,
                "lam": 0.8,
                "phi_deg": 0.0,
                "template_version": 1
            },
            "show_existing": false
        })
    }

    fn quick_fit_args(vertebra: &str, cx: f64) -> Value {
        json!({
            "vertebra": vertebra,
            "cx": cx,
            "cy": 50.0,
            "lam": 0.8,
            "phi_deg": 0.0,
            "template_version": 1,
            "search_radius": 1.0,
            "scale_range": 0.0,
            "angle_range_deg": 0.0,
            "max_candidates": 1,
            "denoise": false
        })
    }

    fn adjust_args(dx: f64) -> Value {
        json!({
            "candidate": {
                "vertebra": "L1",
                "cx": 70.0,
                "cy": 50.0,
                "lam": 0.8,
                "phi_deg": 0.0
            },
            "dx": dx
        })
    }

    #[test]
    fn adjacent_identical_tool_calls_are_rejected_without_rerunning() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let target = toolbox.write_target_path().unwrap();
        let (_, images) = toolbox
            .execute("render_frame", &json!({"title": "same"}))
            .unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(toolbox.render_counter, 1);
        let _ = toolbox.take_latest_preview();

        let err = toolbox
            .execute("render_frame", &json!({"title": "same"}))
            .unwrap_err();
        assert_eq!(err, REPEAT_CALL_ERROR);
        assert!(err.contains("重复调用"));
        assert!(err.contains("save_draft / mark_missing"));
        assert_eq!(toolbox.render_counter, 1, "rejected call must not render");
        assert!(toolbox.take_latest_preview().is_none());
        assert!(!fixture
            .data_root
            .join("work")
            .join("tb")
            .join("render_2.png")
            .exists());
        assert!(!target.exists(), "guard must never write annotations");

        // Object key order is normalized before signature comparison.
        let first_render = vertebra_render_args("L1", 70.0);
        toolbox
            .execute("render_vertebra", &first_render)
            .unwrap();
        let mut reordered = Map::new();
        for key in ["show_existing", "candidate", "vertebra"] {
            if let Some(value) = first_render.get(key) {
                reordered.insert(key.to_string(), value.clone());
            }
        }
        let err = toolbox
            .execute("render_vertebra", &Value::Object(reordered))
            .unwrap_err();
        assert_eq!(err, REPEAT_CALL_ERROR);

        // Different parameters for the same tool are allowed.
        let (rendered, _) = toolbox
            .execute("render_vertebra", &vertebra_render_args("L2", 70.0))
            .unwrap();
        assert_eq!(rendered["vertebra"], "L2");

        // Rejected duplicates do not consume budget: render_frame budget is 2
        // for annotate_frame, first call above used 1 and duplicate used none.
        toolbox
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap();
        toolbox
            .execute("render_frame", &json!({"title": "other"}))
            .unwrap();
        let err = toolbox
            .execute("render_frame", &json!({"title": "third"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 2 次）"), "{err}");
    }

    #[test]
    fn annotate_vertebra_observation_budgets_are_enforced() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let target = toolbox.write_target_path().unwrap();

        toolbox
            .execute("render_frame", &json!({"title": "a"}))
            .unwrap();
        let before = toolbox.render_counter;
        let err = toolbox
            .execute("render_frame", &json!({"title": "b"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 1 次）"), "{err}");
        assert!(err.contains("save_draft / mark_missing"), "{err}");
        assert_eq!(toolbox.render_counter, before);

        toolbox
            .execute("render_template", &json!({"vertebra": "L1"}))
            .unwrap();
        let before = toolbox.render_counter;
        let err = toolbox
            .execute("render_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_template 最多 1 次）"), "{err}");
        assert_eq!(toolbox.render_counter, before);

        for cx in [70.0, 71.0, 72.0] {
            toolbox
                .execute("render_vertebra", &vertebra_render_args("L1", cx))
                .unwrap();
        }
        let err = toolbox
            .execute("render_vertebra", &vertebra_render_args("L1", 73.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_vertebra 最多 3 次）"), "{err}");

        toolbox
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap();
        let err = toolbox
            .execute(
                "render_landmarks",
                &json!({"landmarks": [{"label": "L1", "x": 20, "y": 20}]}),
            )
            .unwrap_err();
        assert!(
            err.contains("render_grid 与 render_landmarks 合计最多 1 次"),
            "{err}"
        );

        toolbox
            .execute("fit_template", &quick_fit_args("L1", 70.0))
            .unwrap();
        toolbox
            .execute("fit_template", &quick_fit_args("L1", 71.0))
            .unwrap();
        let err = toolbox
            .execute("fit_template", &quick_fit_args("L1", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（fit_template 最多 2 次）"), "{err}");

        toolbox.execute("adjust_candidate", &adjust_args(1.0)).unwrap();
        toolbox.execute("adjust_candidate", &adjust_args(2.0)).unwrap();
        let err = toolbox
            .execute("adjust_candidate", &adjust_args(3.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（adjust_candidate 最多 2 次）"), "{err}");

        // Context/read tools and writes are not observation-budget limited.
        toolbox
            .execute("get_frame_context", &json!({}))
            .unwrap();
        toolbox
            .execute("list_templates", &json!({"vertebra": "L1"}))
            .unwrap();
        toolbox
            .execute("get_annotation_guide", &json!({}))
            .unwrap();
        assert!(!target.exists());
        let (saved, _) = toolbox.execute("save_draft", &draft_args()).unwrap();
        assert_eq!(saved["ok"], true);
        assert!(target.exists());
    }

    #[test]
    fn annotate_frame_observation_budgets_include_fit_per_vertebra_and_total() {
        let fixture = make_fixture();
        add_template(&fixture, "L3");
        add_template(&fixture, "L4");
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let target = toolbox.write_target_path().unwrap();

        toolbox
            .execute("render_frame", &json!({"title": "a"}))
            .unwrap();
        toolbox
            .execute("render_frame", &json!({"title": "b"}))
            .unwrap();
        let err = toolbox
            .execute("render_frame", &json!({"title": "c"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 2 次）"), "{err}");

        toolbox
            .execute("render_template", &json!({"vertebra": "L1"}))
            .unwrap();
        let err = toolbox
            .execute("render_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_template 最多 1 次）"), "{err}");

        for cx in [70.0, 71.0, 72.0, 73.0] {
            toolbox
                .execute("render_vertebra", &vertebra_render_args("L1", cx))
                .unwrap();
        }
        let err = toolbox
            .execute("render_vertebra", &vertebra_render_args("L1", 74.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_vertebra 最多 4 次）"), "{err}");

        toolbox
            .execute(
                "render_landmarks",
                &json!({"landmarks": [{"label": "L1", "x": 20, "y": 20}]}),
            )
            .unwrap();
        let err = toolbox
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap_err();
        assert!(
            err.contains("render_grid 与 render_landmarks 合计最多 1 次"),
            "{err}"
        );

        // Same vertebra at most twice.
        toolbox
            .execute("fit_template", &quick_fit_args("L1", 70.0))
            .unwrap();
        toolbox
            .execute("fit_template", &quick_fit_args("L1", 71.0))
            .unwrap();
        let err = toolbox
            .execute("fit_template", &quick_fit_args("L1", 72.0))
            .unwrap_err();
        assert!(
            err.contains("fit_template 对 L1 最多 2 次"),
            "{err}"
        );

        // Total 8: remaining 6 fits over L2/L3/L4 fill the budget.
        for level in ["L2", "L3", "L4"] {
            toolbox
                .execute("fit_template", &quick_fit_args(level, 70.0))
                .unwrap();
            toolbox
                .execute("fit_template", &quick_fit_args(level, 71.0))
                .unwrap();
        }
        let err = toolbox
            .execute("fit_template", &quick_fit_args("L2", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（fit_template 最多 8 次）"), "{err}");

        for dx in 1..=6 {
            toolbox
                .execute("adjust_candidate", &adjust_args(dx as f64))
                .unwrap();
        }
        let err = toolbox
            .execute("adjust_candidate", &adjust_args(7.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（adjust_candidate 最多 6 次）"), "{err}");
        assert!(!target.exists(), "observation tools must not write annotations");
    }

    #[test]
    fn track_frames_and_review_observation_budgets_are_enforced() {
        let fixture = make_fixture();
        let mut track = make_toolbox(
            &fixture,
            make_job(&fixture, "track_frames", None, None),
            None,
        );
        track
            .execute("render_frame", &json!({"title": "a"}))
            .unwrap();
        let err = track
            .execute("render_frame", &json!({"title": "b"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 1 次）"), "{err}");

        track
            .execute("render_template", &json!({"vertebra": "L1"}))
            .unwrap();
        let err = track
            .execute("render_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_template 最多 1 次）"), "{err}");

        for cx in [70.0, 71.0] {
            track
                .execute("render_vertebra", &vertebra_render_args("L1", cx))
                .unwrap();
        }
        let err = track
            .execute("render_vertebra", &vertebra_render_args("L1", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_vertebra 最多 2 次）"), "{err}");

        track
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap();
        let err = track
            .execute(
                "render_landmarks",
                &json!({"landmarks": [{"label": "L1", "x": 20, "y": 20}]}),
            )
            .unwrap_err();
        assert!(
            err.contains("render_grid 与 render_landmarks 合计最多 1 次"),
            "{err}"
        );

        for level in ["L1", "L2"] {
            track
                .execute("fit_template", &quick_fit_args(level, 70.0))
                .unwrap();
            track
                .execute("fit_template", &quick_fit_args(level, 71.0))
                .unwrap();
        }
        let err = track
            .execute("fit_template", &quick_fit_args("L1", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（fit_template 最多 4 次）"), "{err}");

        // Review budgets apply when a render tool is somehow exposed to the
        // review task (the normal schema only exposes review read tools).
        let mut review = make_toolbox(
            &fixture,
            make_job(&fixture, "review", None, None),
            None,
        );
        for name in [
            "render_frame",
            "render_template",
            "render_vertebra",
            "render_grid",
            "render_landmarks",
        ] {
            review.allowed.insert(name.to_string());
        }
        review
            .execute("render_frame", &json!({"title": "a"}))
            .unwrap();
        let err = review
            .execute("render_frame", &json!({"title": "b"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 1 次）"), "{err}");

        review
            .execute("render_template", &json!({"vertebra": "L1"}))
            .unwrap();
        let err = review
            .execute("render_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_template 最多 1 次）"), "{err}");

        for cx in [70.0, 71.0] {
            review
                .execute("render_vertebra", &vertebra_render_args("L1", cx))
                .unwrap();
        }
        let err = review
            .execute("render_vertebra", &vertebra_render_args("L1", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_vertebra 最多 2 次）"), "{err}");

        review
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap();
        let err = review
            .execute(
                "render_landmarks",
                &json!({"landmarks": [{"label": "L1", "x": 20, "y": 20}]}),
            )
            .unwrap_err();
        assert!(
            err.contains("render_grid 与 render_landmarks 合计最多 1 次"),
            "{err}"
        );
    }

    fn octagon_contour(cx: f64, cy: f64, hw: f64, hh: f64) -> Vec<[f64; 2]> {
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

    fn make_locate_fixture() -> Fixture {
        let temp = tempdir().unwrap();
        let data_root = temp.path().join("data");
        let subject_root = data_root.join("S01");
        let series_dir = subject_root.join("高剂量X线");
        fs::create_dir_all(&series_dir).unwrap();
        let contours: Vec<(String, Vec<[f64; 2]>)> = [("L1", 150.0), ("L2", 300.0), ("L3", 450.0)]
            .into_iter()
            .map(|(level, cy)| {
                (level.to_string(), octagon_contour(200.0, cy, 28.0, 18.0))
            })
            .collect();
        let mut img = image::GrayImage::new(400, 600);
        for y in 0..600u32 {
            for x in 0..400u32 {
                let dx = (x as f64 + 0.5 - 200.0) / 130.0;
                let dy = (y as f64 + 0.5 - 300.0) / 250.0;
                let mut value = if dx * dx + dy * dy <= 1.0 { 100u8 } else { 0u8 };
                for (_, contour) in &contours {
                    if point_in_poly(x as f64 + 0.5, y as f64 + 0.5, contour) {
                        value = 230;
                    }
                }
                img.put_pixel(x, y, image::Luma([value]));
            }
        }
        let image_path = series_dir.join("R01.png");
        img.save(&image_path).unwrap();
        let store = SubjectStore::new(&subject_root).unwrap();
        let mut templates = std::collections::BTreeMap::new();
        for (level, contour) in &contours {
            let template = Template::build(
                level,
                contour,
                &[0, 1],
                "高剂量X线/R01.png",
                -1,
                2.0,
            )
            .unwrap();
            templates.insert(level.clone(), template);
        }
        store.save_templates(&templates, None).unwrap();
        Fixture {
            _temp: temp,
            data_root,
            subject_root,
            image_path,
        }
    }

    #[test]
    fn locate_vertebrae_caches_candidates_and_saves_returned_results() {
        let fixture = make_locate_fixture();
        // make_job uses R01.jpg; the locate fixture stores R01.png, so build
        // the job explicitly for this frame.
        let job = Arc::new(
            AgentJob::new(
                "agent_locate",
                "S01",
                "高剂量X线",
                "R01.png",
                None,
                "annotate_frame",
                None,
                1000.0,
                12,
            )
            .with_subject_root(Some(fixture.subject_root.clone()))
            .with_frame_count(1),
        );
        let workdir = fixture.data_root.join("work").join("locate");
        let mut toolbox = AgentToolbox::new(
            &fixture.data_root,
            job,
            AgentConfig::default(),
            workdir,
            None,
            None,
        )
        .unwrap();
        let (result, images) = toolbox
            .execute(
                "locate_vertebrae",
                &json!({"include_alternatives": true}),
            )
            .unwrap();
        assert_eq!(images.len(), 1);
        assert!(images[0].starts_with(b"\x89PNG"));
        assert_eq!(result["ok"], true);
        assert!(result.get("path").is_none());
        let candidates = result["candidates"].as_array().unwrap().clone();
        assert_eq!(candidates.len(), 3, "result: {result}");
        for level in ["L1", "L2", "L3"] {
            assert!(toolbox.candidate_cache.contains_key(level), "cache {level}");
        }
        assert!(result["candidates"][0].get("score").is_some());
        assert!(result["candidates"][0].get("confidence").is_some());
        assert!(result["candidates"][0].get("source").is_some());
        assert_eq!(toolbox.take_latest_preview().unwrap(), images[0]);

        // Second locate in the same task is rejected by the observation budget.
        let err = toolbox
            .execute("locate_vertebrae", &json!({"vertebrae": ["L1"]}))
            .unwrap_err();
        assert!(
            err.contains("已达到观察上限（locate_vertebrae 最多 1 次）"),
            "{err}"
        );

        // Cached locate candidates can be rendered by vertebra without resending.
        let (rendered, _) = toolbox
            .execute(
                "render_vertebra",
                &json!({"vertebra": "L1", "show_existing": false}),
            )
            .unwrap();
        let locate_cx = candidates[0]["cx"].as_f64().unwrap();
        let rendered_cx = rendered["candidate"]["cx"].as_f64().unwrap();
        assert!(
            (rendered_cx - locate_cx).abs() < 1e-3,
            "cached locate candidate should be used: locate={locate_cx} rendered={rendered_cx}"
        );

        // Returned candidates (with extra score/confidence/source metadata) can
        // be saved directly via both save_draft and save_drafts.
        let (single, _) = toolbox
            .execute("save_draft", &candidates[0])
            .unwrap();
        assert_eq!(single["ok"], true);
        assert_eq!(single["result"]["review_state"], "draft");
        assert_eq!(single["result"]["source"], "llm");
        let (batch, _) = toolbox
            .execute(
                "save_drafts",
                &json!({"candidates": [candidates[1], candidates[2]]}),
            )
            .unwrap();
        assert_eq!(batch["ok"], true);
        assert_eq!(batch["saved"], 2);
        for row in batch["results"].as_array().unwrap() {
            assert_eq!(row["review_state"], "draft");
            assert_eq!(row["source"], "llm");
            assert!((row["cx"].as_f64().unwrap() - 200.0).abs() < 15.0);
            assert!(row.get("phi_deg").is_some(), "saved draft row should keep phi_deg: {row}");
        }
        let saved = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .load_frame(&fixture.image_path, 400, 600);
        for level in ["L1", "L2", "L3"] {
            assert_eq!(saved.vertebrae[level].review_state, "draft");
            assert_eq!(saved.vertebrae[level].source, "llm");
        }
        assert!(toolbox.write_complete());
    }

    #[test]
    fn levels_missing_from_full_frame_locate_cannot_be_fitted_or_saved_from_scratch() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        toolbox
            .locate_full_levels
            .get_or_insert_with(HashSet::new)
            .insert("L1".to_string());
        // L2 was not returned by the full-frame locate and has no cached
        // candidate, so inventing a rough placement via fit is blocked.
        let err = toolbox
            .execute("fit_template", &quick_fit_args("L2", 70.0))
            .unwrap_err();
        assert!(err.contains("locate_vertebrae 未在当前帧定位到 L2"), "{err}");
        // Directly saving an invented L2 candidate is blocked as well.
        let draft = json!({
            "vertebra": "L2", "cx": 70, "cy": 50, "lam": 0.8,
            "phi_deg": 0, "template_version": 1
        });
        let err = toolbox.execute("save_draft", &draft).unwrap_err();
        assert!(err.contains("locate_vertebrae 未在当前帧定位到 L2"), "{err}");
    }

    #[test]
    fn render_bone_enhanced_returns_preview_and_enforces_budget() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (result, images) = toolbox
            .execute("render_bone_enhanced", &json!({}))
            .unwrap();
        assert_eq!(images.len(), 1);
        assert!(images[0].starts_with(b"\x89PNG"));
        assert_eq!(result["ok"], true);
        assert_eq!(result["width"], 160);
        assert_eq!(result["height"], 120);
        assert_eq!(result["options"]["spine_mask"], true);
        assert_eq!(result["options"]["grid"], false);
        assert!(result["options"]["max_size"].is_null());
        assert!(result.get("path").is_none());
        assert_eq!(toolbox.take_latest_preview().unwrap(), images[0]);
        assert_eq!(toolbox.render_counter, 1);

        let err = toolbox
            .execute("render_bone_enhanced", &json!({"grid": true}))
            .unwrap_err();
        assert!(
            err.contains("已达到观察上限（render_bone_enhanced 最多 1 次）"),
            "{err}"
        );

        // Optional max_size is clamped to the schema range and passed through.
        let mut second = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let (clamped, _) = second
            .execute(
                "render_bone_enhanced",
                &json!({"spine_mask": false, "grid": true, "max_size": 50}),
            )
            .unwrap();
        assert_eq!(clamped["options"]["spine_mask"], false);
        assert_eq!(clamped["options"]["grid"], true);
        assert_eq!(clamped["options"]["max_size"], 300);
    }

    fn seed_adjust_measurement(
        fixture: &Fixture,
        level: &str,
        cx: f64,
        cy: f64,
        lam: f64,
        phi_deg: f64,
        review_state: &str,
        source: &str,
    ) {
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template(level).unwrap().clone();
        let mut measurement = Measurement::from_template(
            &template,
            &Transform {
                cx,
                cy,
                lam,
                phi_deg,
            },
        );
        measurement.vertebra = level.to_string();
        measurement.review_state = review_state.to_string();
        measurement.source = source.to_string();
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(measurement).unwrap();
    }

    fn make_adjust_job(fixture: &Fixture, vertebra: &str, repeat: Option<&str>) -> Arc<AgentJob> {
        Arc::new(
            AgentJob::new(
                "agent_adjust",
                "0001",
                "高剂量X线",
                "R01.jpg",
                repeat,
                "adjust_annotation",
                Some(vertebra),
                1000.0,
                8,
            )
            .with_subject_root(Some(fixture.subject_root.clone()))
            .with_frame_count(1)
            .with_instruction(Some("稍微向右下移动".to_string())),
        )
    }

    #[test]
    fn adjust_toolbox_exposes_only_local_tools_and_enforces_target_scope() {
        let fixture = make_fixture();
        seed_adjust_measurement(&fixture, "L1", 70.0, 50.0, 0.8, 0.0, "draft", "llm");
        seed_adjust_measurement(&fixture, "L2", 60.0, 90.0, 0.8, 0.0, "draft", "llm");
        let job = make_adjust_job(&fixture, "L1", None);
        let mut toolbox = make_toolbox(&fixture, job, None);
        let names: Vec<String> = toolbox
            .tool_schemas()
            .iter()
            .map(|schema| schema["function"]["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "get_annotation_guide",
                "get_frame_context",
                "list_templates",
                "render_template",
                "render_bone_enhanced",
                "render_vertebra",
                "adjust_candidate",
                "fit_template",
                "save_draft",
            ]
        );
        for forbidden in [
            "locate_vertebrae",
            "render_frame",
            "render_grid",
            "render_landmarks",
            "propose_chain_from_seed",
            "propose_chain_from_seeds",
            "track_from_previous",
            "get_qc_issues",
            "save_drafts",
            "mark_missing",
        ] {
            assert!(!names.contains(&forbidden.to_string()), "leaked {forbidden}");
            assert!(
                toolbox.execute(forbidden, &json!({})).is_err(),
                "{forbidden} must be rejected"
            );
        }
        let cached = toolbox.candidate_cache.get("L1").cloned().unwrap();
        assert_eq!(cached["cx"], 70.0);
        assert_eq!(cached["cy"], 50.0);
        assert_eq!(cached["template_version"], 1);
        assert_eq!(cached["template_source"], "高剂量X线/R01.jpg");
        assert_eq!(toolbox.required_levels(), ["L1"]);

        // render_vertebra without candidate uses the seeded selected candidate.
        let (rendered, images) = toolbox
            .execute("render_vertebra", &json!({"vertebra": "L1"}))
            .unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(rendered["candidate"]["cx"], 70.0);
        let err = toolbox
            .execute("render_vertebra", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("adjust_annotation 仅允许查看并调整当前目标层 L1"), "{err}");

        // fit_template works on the target without locate_vertebrae.
        let (fitted, fit_images) = toolbox
            .execute("fit_template", &json!({"vertebra": "L1", "max_candidates": 2}))
            .unwrap();
        assert!(fit_images.is_empty());
        assert_eq!(fitted["vertebra"], "L1");
        assert_eq!(fitted["candidate"]["vertebra"], "L1");
        assert_eq!(fitted["candidate"]["template_version"], 1);
        assert!(toolbox.candidate_cache.contains_key("L1"));

        // adjust_candidate merges template fields from the seeded candidate.
        let (adjusted, _) = toolbox
            .execute(
                "adjust_candidate",
                &json!({
                    "candidate": {"vertebra": "L1", "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0},
                    "dx": 5,
                    "dy": 3,
                    "rotate_deg": 2,
                }),
            )
            .unwrap();
        assert_eq!(adjusted["cx"], 75.0);
        assert_eq!(adjusted["cy"], 53.0);
        assert_eq!(adjusted["phi_deg"], 2.0);
        assert_eq!(adjusted["template_version"], 1);
        assert_eq!(adjusted["template_source"], "高剂量X线/R01.jpg");
        assert_eq!(toolbox.candidate_cache.get("L1").unwrap()["cx"], 75.0);

        let err = toolbox
            .execute(
                "adjust_candidate",
                &json!({"candidate": {"vertebra": "L2", "cx": 60, "cy": 90, "lam": 0.8, "phi_deg": 0}, "dx": 1}),
            )
            .unwrap_err();
        assert!(err.contains("adjust_annotation 仅允许调整当前选中的 AI 草稿 L1"), "{err}");
        let err = toolbox
            .execute("fit_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("adjust_annotation 仅允许调整当前选中的 AI 草稿 L1"), "{err}");
        let err = toolbox
            .execute(
                "save_draft",
                &json!({"vertebra": "L2", "cx": 60, "cy": 90, "lam": 0.8, "phi_deg": 0, "template_version": 1}),
            )
            .unwrap_err();
        assert!(err.contains("adjust_annotation 仅允许调整当前选中的 AI 草稿 L1"), "{err}");

        let saved_candidate = json!({
            "vertebra": "L1", "cx": 75, "cy": 53, "lam": 0.8, "phi_deg": 2,
            "sign": 1, "template_version": 1, "template_source": "高剂量X线/R01.jpg"
        });
        let (saved, _) = toolbox.execute("save_draft", &saved_candidate).unwrap();
        assert_eq!(saved["saved"], true);
        assert_eq!(saved["result"]["vertebra"], "L1");
        assert_eq!(saved["result"]["review_state"], "draft");
        assert_eq!(saved["result"]["source"], "llm");
        assert_eq!(saved["result"]["cx"], 75.0);
        assert_eq!(toolbox.required_levels(), ["L1"]);
        assert!(toolbox.pending_remaining().is_empty());
        assert!(toolbox.write_complete());
        // Duplicate write of the same level is rejected.
        let mut again = saved_candidate.clone();
        again["cx"] = json!(76);
        let err = toolbox.execute("save_draft", &again).unwrap_err();
        assert!(err.contains("already saved or marked missing"), "{err}");

        // Other levels were never modified.
        let saved_frame = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .load_frame(&fixture.image_path, 160, 120);
        assert_eq!(saved_frame.vertebrae["L2"].centroid[0], 60.0);
        assert_eq!(saved_frame.vertebrae["L2"].centroid[1], 90.0);
    }

    #[test]
    fn adjust_seed_candidate_converts_measurement_without_transform() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut measurement = Measurement::from_template(
            &template,
            &Transform {
                cx: 82.0,
                cy: 44.0,
                lam: 0.75,
                phi_deg: 12.0,
            },
        );
        measurement.vertebra = "L1".to_string();
        measurement.review_state = "draft".to_string();
        measurement.source = "llm".to_string();
        let expected_phi = 12.0;
        let expected_lam = measurement.transform.as_ref().unwrap().lam;
        measurement.transform = None;
        measurement.angle_deg = crate::geometry::wrap_deg(
            template.endplate.angle_deg + expected_phi,
        );
        measurement.area_px2 = template.area_px2 * expected_lam * expected_lam;
        measurement.centroid = [82.0, 44.0];
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(measurement).unwrap();

        let candidate = adjust_annotation_seed_candidate(
            &fixture.subject_root,
            &fixture.image_path,
            None,
            "L1",
        )
        .unwrap();
        assert_eq!(candidate["vertebra"], "L1");
        assert!((candidate["cx"].as_f64().unwrap() - 82.0).abs() < 1e-6);
        assert!((candidate["cy"].as_f64().unwrap() - 44.0).abs() < 1e-6);
        assert!((candidate["lam"].as_f64().unwrap() - expected_lam).abs() < 1e-6);
        assert!((candidate["phi_deg"].as_f64().unwrap() - expected_phi).abs() < 1e-6);
        assert_eq!(candidate["sign"], template.endplate.sign);
        assert_eq!(candidate["template_version"], template.version);
        assert_eq!(candidate["template_source"], template.source_image);
    }

