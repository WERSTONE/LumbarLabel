    use super::*;
    use crate::agent::config::{save_config_from, EnvMap};
    use crate::models::{Measurement, MissingRecord, Template, Transform, VERTEBRAE};
    use crate::paths::resolve_path;
    use crate::session::Session;
    use crate::store::SubjectStore;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::tempdir;
    use tokio::sync::Semaphore;

    #[derive(Clone)]
    enum Turn {
        Message(Value, Value),
        Error(String),
    }

    fn tool_call(id: &str, name: &str, args: Value) -> Turn {
        Turn::Message(
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": id,
                    "type": "function",
                    "function": {"name": name, "arguments": args.to_string()},
                }],
            }),
            json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}),
        )
    }

    fn final_turn(text: &str) -> Turn {
        Turn::Message(
            json!({"role": "assistant", "content": text}),
            json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}),
        )
    }

    struct ScriptedProvider {
        turns: Mutex<std::collections::VecDeque<Turn>>,
        pub calls: Mutex<Vec<Vec<Value>>>,
        pub tool_names: Mutex<Vec<Vec<String>>>,
        entered: Option<Arc<Semaphore>>,
        release: Option<Arc<Semaphore>>,
        block_call: Option<usize>,
        call_count: AtomicUsize,
    }

    impl ScriptedProvider {
        fn new(turns: Vec<Turn>) -> Arc<Self> {
            Arc::new(Self {
                turns: Mutex::new(turns.into()),
                calls: Mutex::new(Vec::new()),
                tool_names: Mutex::new(Vec::new()),
                entered: None,
                release: None,
                block_call: None,
                call_count: AtomicUsize::new(0),
            })
        }

        fn gated(
            turns: Vec<Turn>,
            block_call: usize,
            entered: Arc<Semaphore>,
            release: Arc<Semaphore>,
        ) -> Arc<Self> {
            Arc::new(Self {
                turns: Mutex::new(turns.into()),
                calls: Mutex::new(Vec::new()),
                tool_names: Mutex::new(Vec::new()),
                entered: Some(entered),
                release: Some(release),
                block_call: Some(block_call),
                call_count: AtomicUsize::new(0),
            })
        }
    }

    impl AgentProvider for ScriptedProvider {
        fn chat<'a>(
            &'a self,
            messages: Vec<Value>,
            tools: Vec<Value>,
            _timeout: f64,
            cancel: CancellationToken,
        ) -> super::super::provider::ChatFuture<'a> {
            Box::pin(async move {
                let call_index =
                    self.call_count.fetch_add(1, Ordering::SeqCst) + 1;
                if self.block_call == Some(call_index) {
                    if let Some(entered) = &self.entered {
                        entered.add_permits(1);
                    }
                    if let Some(release) = &self.release {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => {
                                return Err(ProviderError::new("已取消"));
                            }
                            _ = release.acquire() => {}
                        }
                    }
                }
                self.calls.lock().unwrap().push(messages);
                let names: Vec<String> = tools
                    .iter()
                    .filter_map(|tool| {
                        tool.get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .collect();
                self.tool_names.lock().unwrap().push(names);
                let turn = self
                    .turns
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| final_turn("已完成"));
                match turn {
                    Turn::Message(message, usage) => Ok((message, usage)),
                    Turn::Error(message) => Err(ProviderError::new(message)),
                }
            })
        }
    }

    struct Env {
        _temp: tempfile::TempDir,
        subject_root: PathBuf,
        image_path: PathBuf,
        config_path: PathBuf,
        manager: AgentManager,
        history_calls: Arc<Mutex<Vec<(PathBuf, String, HistorySnapshot)>>>,
    }

    fn make_image(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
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

    fn make_job(turns: Vec<Turn>) -> Arc<ScriptedProvider> {
        ScriptedProvider::new(turns)
    }

    fn fixture_with_provider(
        provider_factory: ProviderFactory,
    ) -> Env {
        fixture_with_env_and_provider(provider_factory, EnvMap::new())
    }

    fn fixture_with_env_and_provider(
        provider_factory: ProviderFactory,
        env_map: EnvMap,
    ) -> Env {
        let temp = tempdir().unwrap();
        let data_root = temp.path().join("data");
        let subject_root = data_root.join("0001");
        let series_dir = subject_root.join("高剂量X线");
        for name in ["R01.jpg", "R02.jpg", "R03.jpg", "R04.jpg"] {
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
        let config_path = temp.path().join("config").join("agent.json");
        let history_calls = Arc::new(Mutex::new(Vec::new()));
        let history_clone = history_calls.clone();
        let callback: HistoryCallback = Arc::new(move |root, label, before| {
            history_clone.lock().unwrap().push((
                root.to_path_buf(),
                label.to_string(),
                before.to_vec(),
            ));
        });
        let manager = AgentManager::new(&data_root)
            .with_config_path(&config_path)
            .with_env(env_map)
            .with_history_callback(callback)
            .with_provider_factory(provider_factory);
        let saved = save_config_from(
            &json!({
                "enabled": true,
                "base_url": "http://127.0.0.1:9/v1",
                "model": "fake-vision",
                "api_key": "test-secret-key",
                "max_steps": 6,
                "timeout_s": 90,
            }),
            &config_path,
            &EnvMap::new(),
        )
        .unwrap();
        assert!(saved.enabled);
        Env {
            _temp: temp,
            subject_root,
            image_path,
            config_path,
            manager,
            history_calls,
        }
    }

    fn factory_for(provider: Arc<ScriptedProvider>) -> ProviderFactory {
        Arc::new(move |_config: &AgentConfig, _cancel: CancellationToken| {
            provider.clone() as Arc<dyn AgentProvider>
        })
    }

    fn fixture(provider: Arc<ScriptedProvider>) -> Env {
        fixture_with_provider(factory_for(provider))
    }

    fn fixture_with_env(
        provider: Arc<ScriptedProvider>,
        env_map: EnvMap,
    ) -> Env {
        fixture_with_env_and_provider(factory_for(provider), env_map)
    }

    async fn wait_job(manager: &AgentManager, job_id: &str) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let job = manager.get_job(job_id, 0).unwrap();
            let status = job["status"].as_str().unwrap_or("");
            if status != "queued" && status != "running" {
                return job;
            }
            if tokio::time::Instant::now() >= deadline {
                panic!("job did not finish: {job}");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn start(manager: &AgentManager, payload: Value) -> Value {
        manager.start_job(&payload, None).unwrap()
    }

    fn review_payload() -> Value {
        json!({
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "task": "review",
        })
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
    fn manager_is_send_sync_and_default_config_is_safe() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<AgentManager>();
        let temp = tempdir().unwrap();
        let manager = AgentManager::new(temp.path().join("data"))
            .with_config_path(temp.path().join("agent.json"))
            .with_env(EnvMap::new());
        let public = manager.public_config();
        assert_eq!(public["enabled"], false);
        assert_eq!(public["configured"], false);
        assert!(public.get("api_key").is_none());
        assert!(manager.config().api_key.is_empty());
        let err = manager.start_job(&review_payload(), None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("AI 助手未启用"));
    }

    #[tokio::test]
    async fn config_update_test_connection_and_capabilities_interface() {
        let provider = make_job(vec![final_turn("ok")]);
        let env = fixture_with_provider(factory_for(provider));
        let manager = &env.manager;
        let public = manager.public_config();
        assert_eq!(public["enabled"], true);
        assert_eq!(public["has_api_key"], true);
        assert_eq!(public["configured"], true);
        assert!(!public.to_string().contains("test-secret-key"));

        let updated = manager
            .update_config(&json!({"enabled": true, "max_steps": 4}))
            .unwrap();
        assert_eq!(updated["max_steps"], 4);
        let bad = manager
            .update_config(&json!({"base_url": "ftp://example.com"}))
            .unwrap_err();
        assert!(bad.contains("Base URL"));

        // Connection test against closed port returns ok=false with
        // localized message (no secret leak).
        let result = manager.test_connection(&json!({})).await;
        assert_eq!(result["ok"], false);
        assert!(!result.to_string().contains("test-secret-key"));

        // Capabilities with invalid base URL returns Err (API maps 400).
        let err = manager
            .test_capabilities(&json!({"base_url": "ftp://bad"}))
            .await
            .unwrap_err();
        assert!(err.contains("Base URL"));

        // Cross-endpoint key isolation is visible through overrides arriving
        // at test_connection; we verify invalid override validation here and
        // detailed network behavior in provider tests.
        let caps = manager
            .test_capabilities(&json!({
                "base_url": "http://127.0.0.1:9/v1",
                "model": "m"
            }))
            .await
            .unwrap();
        assert_eq!(caps["ok"], false);
        assert_eq!(caps["tool_calling"], false);
        assert_eq!(caps["vision"], false);
        assert!(!caps.to_string().contains("test-secret-key"));
    }

    #[tokio::test]
    async fn annotate_job_writes_draft_preview_and_history() {
        let provider = make_job(vec![
            tool_call(
                "c1",
                "render_vertebra",
                json!({
                    "vertebra": "L1",
                    "candidate": {
                        "vertebra": "L1",
                        "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0
                    }
                }),
            ),
            tool_call("c2", "save_draft", draft_args()),
            final_turn("已保存 L1 草稿"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L1",
            }),
        );
        assert_eq!(job["status"], "queued");
        assert_eq!(job["subject"], "0001");
        assert_eq!(job["vertebra"], "L1");
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        assert_eq!(done["result"]["message"], "已保存 L1 草稿");
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        assert_eq!(done["result"]["drafts"][0]["vertebra"], "L1");
        assert_eq!(done["result"]["drafts"][0]["review_state"], "draft");
        assert_eq!(done["result"]["drafts"][0]["source"], "llm");
        assert_eq!(done["result"]["history_recorded"], true);
        assert_eq!(done["result"]["history_label"], "Agent：L1 草稿");
        assert_eq!(done["result"]["usage"]["prompt_tokens"], 20);
        assert_eq!(done["result"]["usage"]["completion_tokens"], 10);
        assert_eq!(done["result"]["usage"]["total_tokens"], 30);
        assert_eq!(done["has_preview"], true);
        assert_eq!(done["preview_version"], 1);
        let names: Vec<&str> = done["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["render_vertebra", "save_draft"]);
        // Preview bytes served by manager.
        let preview = manager
            .get_preview(job["id"].as_str().unwrap())
            .expect("preview bytes");
        assert!(preview.starts_with(b"\x89PNG"));
        // Rendered image attached in the next provider turn.
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let second = &calls[1];
        assert!(second.iter().any(|message| {
            message
                .get("content")
                .and_then(Value::as_array)
                .map(|parts| {
                    parts.iter().any(|part| part["type"] == "image_url")
                })
                .unwrap_or(false)
        }));
        // Tool schemas exposed include save_draft for annotation tasks.
        assert!(provider.tool_names.lock().unwrap()[0]
            .contains(&"save_draft".to_string()));

        // History callback captured before=None for the new frame annotation.
        let calls = env.history_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, resolve_path(&env.subject_root));
        assert_eq!(calls[0].1, "Agent：L1 草稿");
        assert_eq!(calls[0].2.len(), 1);
        assert!(calls[0].2[0].1.is_none());
        // Draft persisted on disk.
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "draft");
        assert_eq!(saved.vertebrae["L1"].source, "llm");
    }

    #[tokio::test]
    async fn review_job_is_read_only_and_rejects_write_tools() {
        let provider = make_job(vec![
            tool_call("c1", "get_frame_context", json!({})),
            tool_call("c2", "save_draft", draft_args()),
            final_turn("未发现明显异常。"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let job = start(manager, review_payload());
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        assert_eq!(done["result"]["message"], "未发现明显异常。");
        assert_eq!(done["result"]["drafts"], json!([]));
        assert_eq!(done["result"]["history_recorded"], false);
        assert!(provider
            .tool_names
            .lock()
            .unwrap()
            .iter()
            .all(|names| !names.contains(&"save_draft".to_string())));
        let error_events: Vec<&Value> = done["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["status"] == "error")
            .collect();
        assert_eq!(error_events.len(), 1);
        assert!(error_events[0]["detail"]
            .as_str()
            .unwrap()
            .contains("not available"));
        assert!(env.history_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn confirmed_record_is_never_overwritten_and_warns() {
        let provider = make_job(vec![
            tool_call("c1", "save_draft", draft_args()),
            final_turn("L1 已确认，跳过。"),
        ]);
        let env = fixture(provider);
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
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
        let original = confirmed.to_value();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(confirmed).unwrap();
        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L1",
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        assert_eq!(done["result"]["drafts"], json!([]));
        assert_eq!(done["result"]["history_recorded"], false);
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("已确认记录未覆盖")));
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(saved.vertebrae["L1"].source, "human");
        let orig_centroid = original["centroid"].as_array().unwrap();
        assert_eq!(
            saved.vertebrae["L1"].centroid[0],
            orig_centroid[0].as_f64().unwrap()
        );
        assert_eq!(
            saved.vertebrae["L1"].centroid[1],
            orig_centroid[1].as_f64().unwrap()
        );
    }

    #[tokio::test]
    async fn repeat_job_is_blind_and_writes_repeat_scope_only() {
        let provider = make_job(vec![
            tool_call("c1", "get_frame_context", json!({})),
            tool_call("c2", "save_draft", draft_args()),
            final_turn("已保存盲标草稿"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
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
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(primary).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L1",
                "repeat": "R2",
            }),
        );
        assert_eq!(job["repeat"], "R2");
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let drafts = done["result"]["drafts"].as_array().unwrap();
        assert_eq!(drafts.len(), 1);
        // Model saw hidden repeat context only.
        let calls = provider.calls.lock().unwrap();
        let tool_message = calls[1].last().unwrap();
        let content = tool_message["content"].as_str().unwrap();
        assert!(content.contains("\"existing_hidden\":true"), "{content}");
        assert!(content.contains("\"annotations\":{}"), "{content}");
        assert!(!content.contains("66"), "{content}");
        // Repeat file has draft, primary remains confirmed.
        let store = SubjectStore::new(&env.subject_root).unwrap();
        let repeat_frame = store
            .load_repeat(&env.image_path, "R2", 160, 120)
            .unwrap();
        assert_eq!(repeat_frame.vertebrae["L1"].review_state, "draft");
        assert_eq!(repeat_frame.vertebrae["L1"].source, "llm");
        let primary_frame = store.load_frame(&env.image_path, 160, 120);
        assert_eq!(primary_frame.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(primary_frame.vertebrae["L1"].source, "human");
        // History snapshot points at repeat file, not primary.
        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        let target = history[0].2[0].0.clone();
        assert!(target
            .to_string_lossy()
            .contains("repeats"));
    }

    #[tokio::test]
    async fn cancel_job_and_queued_cancel_and_shutdown() {
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let provider = ScriptedProvider::gated(
            vec![final_turn("不应到达")],
            1,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(provider);
        let manager = &env.manager;
        // Queued cancel: current_thread test runtime won't poll spawned task
        // before we cancel.
        let queued = start(manager, review_payload());
        assert_eq!(queued["status"], "queued");
        let cancelled = manager.cancel_job(queued["id"].as_str().unwrap()).unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["error"], "已取消");
        assert_eq!(cancelled["cancel_requested"], true);
        let done = wait_job(manager, queued["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "cancelled");
        assert_eq!(done["error"], "已取消");

        // Running cancel wakes the provider through its cancellation token.
        let job = start(manager, review_payload());
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let snap = manager.cancel_job(job["id"].as_str().unwrap()).unwrap();
        assert!(snap["cancel_requested"].as_bool().unwrap());
        release.add_permits(1);
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "cancelled");
        assert_eq!(done["error"], "已取消");
        // Terminal cancel is a no-op.
        let again = manager.cancel_job(job["id"].as_str().unwrap()).unwrap();
        assert_eq!(again["status"], "cancelled");

        // cancel_active_jobs / shutdown cancel an active gated job.
        let entered2 = Arc::new(Semaphore::new(0));
        let release2 = Arc::new(Semaphore::new(0));
        let provider2 = ScriptedProvider::gated(
            vec![final_turn("late")],
            1,
            entered2.clone(),
            release2.clone(),
        );
        manager.set_provider_factory(factory_for(provider2));
        let job2 = start(manager, review_payload());
        tokio::time::timeout(Duration::from_secs(2), entered2.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        manager.shutdown().await;
        let done2 = wait_job(manager, job2["id"].as_str().unwrap()).await;
        assert_eq!(done2["status"], "cancelled");
        assert_eq!(done2["error"], "已取消");
    }

    #[tokio::test]
    async fn retry_failed_and_cancelled_jobs_sets_retry_of() {
        let failing = make_job(vec![Turn::Error("模型服务认证失败".to_string())]);
        let env = fixture(failing);
        let manager = &env.manager;
        let job = start(manager, review_payload());
        let failed = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(failed["status"], "failed");
        assert!(failed["error"].as_str().unwrap().contains("认证失败"));
        assert_eq!(failed["retry_of"], Value::Null);

        let retry_provider = make_job(vec![final_turn("重试完成")]);
        manager.set_provider_factory(factory_for(retry_provider));
        let retried = manager
            .retry_job(job["id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_ne!(retried["id"], job["id"]);
        assert_eq!(retried["retry_of"], job["id"]);
        assert_eq!(retried["task"], "review");
        assert_eq!(retried["subject"], "0001");
        let finished = wait_job(manager, retried["id"].as_str().unwrap()).await;
        assert_eq!(finished["status"], "completed");
        assert_eq!(finished["retry_of"], job["id"]);
        assert_eq!(finished["result"]["message"], "重试完成");
        assert_eq!(
            manager
                .get_job(job["id"].as_str().unwrap(), 0)
                .unwrap()["status"],
            "failed"
        );

        // Missing job.
        assert!(manager.retry_job("does-not-exist").unwrap().is_none());

        // Busy job rejects retry.
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let gated = ScriptedProvider::gated(
            vec![final_turn("busy done")],
            1,
            entered.clone(),
            release.clone(),
        );
        manager.set_provider_factory(factory_for(gated));
        let busy_job = start(manager, review_payload());
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let err = manager
            .retry_job(busy_job["id"].as_str().unwrap())
            .unwrap_err();
        assert_eq!(err.status_code(), 409);
        assert!(err.message().contains("仍在运行"));
        release.add_permits(1);
        wait_job(manager, busy_job["id"].as_str().unwrap()).await;

        // Disabled config rejects retry with 400.
        manager
            .update_config(&json!({"enabled": false}))
            .unwrap();
        let err = manager
            .retry_job(job["id"].as_str().unwrap())
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("未启用"));
    }

    #[tokio::test]
    async fn second_active_job_for_same_subject_is_rejected() {
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let gated = ScriptedProvider::gated(
            vec![final_turn("done")],
            1,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(gated);
        let manager = &env.manager;
        let job = start(manager, review_payload());
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let err = manager.start_job(&review_payload(), None).unwrap_err();
        assert_eq!(err.status_code(), 409);
        assert!(err.message().contains("已有 AI 助手任务正在运行"));
        let active = manager
            .active_job_for_subject("0001", Some(&env.subject_root))
            .unwrap();
        assert_eq!(active["id"], job["id"]);
        assert!(manager
            .active_job_for_subject("9999", None)
            .is_none());
        release.add_permits(1);
        wait_job(manager, job["id"].as_str().unwrap()).await;
        assert!(manager
            .active_job_for_subject("0001", Some(&env.subject_root))
            .is_none());
    }

    #[tokio::test]
    async fn step_limit_flag_only_when_exhausted_and_review_caps_at_four() {
        let normal = make_job(vec![
            tool_call("c1", "get_frame_context", json!({})),
            final_turn("复核完成"),
        ]);
        let env = fixture(normal);
        let manager = &env.manager;
        manager
            .update_config(&json!({"max_steps": 2}))
            .unwrap();
        let job = start(manager, review_payload());
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        assert_eq!(done["step"], 2);
        assert_eq!(done["max_steps"], 2);
        assert_eq!(done["step_limit_reached"], false);
        assert!(!done["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("达到最大步骤上限")));

        let exhausted = make_job(vec![
            tool_call("e1", "get_frame_context", json!({})),
            tool_call("e2", "get_frame_context", json!({})),
        ]);
        manager.set_provider_factory(factory_for(exhausted));
        let job2 = start(manager, review_payload());
        let done2 = wait_job(manager, job2["id"].as_str().unwrap()).await;
        assert_eq!(done2["status"], "completed");
        assert_eq!(done2["step"], 2);
        assert_eq!(done2["step_limit_reached"], true);
        assert!(done2["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("达到最大步骤上限")));

        // Review task uses min(config.max_steps, 4).
        manager
            .update_config(&json!({"max_steps": 12}))
            .unwrap();
        let normal2 = make_job(vec![
            tool_call("a1", "get_frame_context", json!({})),
            final_turn("ok"),
        ]);
        manager.set_provider_factory(factory_for(normal2));
        let job3 = start(manager, review_payload());
        let done3 = wait_job(manager, job3["id"].as_str().unwrap()).await;
        assert_eq!(done3["max_steps"], 4);
    }

    #[tokio::test]
    async fn duplicate_invalid_tool_calls_stop_after_three_failures() {
        let provider = make_job(vec![
            tool_call("c1", "get_qc_issues", json!({})),
            tool_call("c2", "get_qc_issues", json!({})),
            tool_call("c3", "get_qc_issues", json!({})),
        ]);
        let env = fixture(provider);
        let manager = &env.manager;
        // Add a confirmed annotation so get_qc_issues may not fail; instead use
        // a review repeat? Force a tool failure with save_draft in review is
        // "tool not available" but review tool schemas omit it; provider can
        // still call it. Use annotate_vertebra L1 and invalid tool args JSON.
        manager.set_provider_factory(Arc::new(move |_cfg, _cancel| {
            ScriptedProvider::new(vec![
                Turn::Message(
                    json!({
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "x1",
                            "type": "function",
                            "function": {"name": "get_frame_context", "arguments": "not json"}
                        }]
                    }),
                    json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}),
                ),
                Turn::Message(
                    json!({
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "x2",
                            "type": "function",
                            "function": {"name": "get_frame_context", "arguments": "not json"}
                        }]
                    }),
                    json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}),
                ),
                Turn::Message(
                    json!({
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "x3",
                            "type": "function",
                            "function": {"name": "get_frame_context", "arguments": "not json"}
                        }]
                    }),
                    json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}),
                ),
            ]) as Arc<dyn AgentProvider>
        }));
        let job = start(manager, review_payload());
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        // The third identical invalid-JSON tool call trips the repeat-failure fuse.
        assert_eq!(done["step"], 3);
        assert_eq!(done["result"]["message"], "工具调用失败：invalid tool arguments JSON");
        assert!(done["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("重复调用无效工具参数")));
    }

    #[tokio::test]
    async fn track_frames_batches_drafts_and_groups_history() {
        let provider = make_job(vec![
            tool_call("f1a", "track_from_previous", json!({"vertebrae": ["L1"]})),
            tool_call("f1b", "save_draft", draft_args()),
            final_turn("R02 已处理"),
            tool_call("f2a", "track_from_previous", json!({"vertebrae": ["L1"]})),
            tool_call("f2b", "save_draft", draft_args()),
            final_turn("R03 已处理"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        // Confirmed anchor on R01.
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut anchor = Measurement::from_template(
            &template,
            &Transform {
                cx: 70.0,
                cy: 50.0,
                lam: 0.8,
                phi_deg: 0.0,
            },
        );
        anchor.vertebra = "L1".to_string();
        anchor.review_state = "confirmed".to_string();
        anchor.source = "human".to_string();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(anchor).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "track_frames",
                "frame_count": 2,
            }),
        );
        assert_eq!(job["frame_count"], 2);
        assert_eq!(job["target_frames"], json!(["R02.jpg", "R03.jpg"]));
        assert_eq!(job["max_steps"], 10);
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let frames = done["result"]["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["frame"], "R02.jpg");
        assert_eq!(frames[0]["pending"], json!(["L1", "L2"]));
        assert_eq!(frames[0]["drafts"], 1);
        assert_eq!(frames[0]["skipped"], false);
        assert_eq!(frames[0]["unhandled"], json!(["L2"]));
        let drafts = done["result"]["drafts"].as_array().unwrap();
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0]["frame"], "R02.jpg");
        assert_eq!(drafts[1]["frame"], "R03.jpg");
        assert_eq!(
            done["result"]["message"],
            "已处理 2/2 帧：草稿 2 · 未处理 2 节段"
        );
        assert!(done["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("未处理节段")));
        assert_eq!(done["result"]["history_recorded"], true);
        assert_eq!(done["result"]["history_label"], "Agent：批量跟踪草稿");
        // Every provider call mentions R02 or R03, never anchor R01 task.
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 6);
        for call in calls.iter() {
            let text = serde_json::to_string(call).unwrap();
            assert!(text.contains("R02.jpg") || text.contains("R03.jpg"));
        }
        // Both frame drafts exist; anchor untouched.
        let store = SubjectStore::new(&env.subject_root).unwrap();
        let r02 = store
            .load_frame(&env.subject_root.join("高剂量X线").join("R02.jpg"), 160, 120);
        let r03 = store
            .load_frame(&env.subject_root.join("高剂量X线").join("R03.jpg"), 160, 120);
        assert_eq!(r02.vertebrae["L1"].review_state, "draft");
        assert_eq!(r03.vertebrae["L1"].review_state, "draft");
        let r01 = store.load_frame(&env.image_path, 160, 120);
        assert_eq!(r01.vertebrae["L1"].review_state, "confirmed");
        // Grouped history entry includes both frames' annotation files.
        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].1, "Agent：批量跟踪草稿");
        assert_eq!(history[0].2.len(), 2);
        assert!(history[0].2.iter().all(|(_, before)| before.is_none()));
    }

    #[tokio::test]
    async fn track_frames_skips_fully_recorded_frames_without_model_calls() {
        let provider = make_job(vec![final_turn("R03 已处理")]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        // R02: L1 + L2 recorded (confirmed), no pending templated levels left
        // (remaining levels are untemplated -> no_template).
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let series_dir = env.subject_root.join("高剂量X线");
        let r02 = series_dir.join("R02.jpg");
        session.open_image(&r02, 160, 120);
        for level in ["L1", "L2"] {
            let mut m = Measurement::from_template(
                &template,
                &Transform {
                    cx: 70.0,
                    cy: 50.0,
                    lam: 0.8,
                    phi_deg: 0.0,
                },
            );
            m.vertebra = level.to_string();
            m.review_state = "confirmed".to_string();
            m.source = "human".to_string();
            session.add_measurement(m).unwrap();
        }
        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "track_frames",
                "frame_count": 2,
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        // Only R03 reached the provider (one final turn).
        assert_eq!(provider.calls.lock().unwrap().len(), 1);
        let calls = provider.calls.lock().unwrap();
        assert!(serde_json::to_string(&calls[0]).unwrap().contains("R03.jpg"));
        let frames = done["result"]["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["frame"], "R02.jpg");
        assert_eq!(frames[0]["skipped"], true);
        assert_eq!(frames[0]["pending"], json!([]));
        assert_eq!(frames[0]["drafts"], 0);
        assert_eq!(frames[1]["skipped"], false);
        assert_eq!(frames[1]["unhandled"], json!(["L1", "L2"]));
        assert!(done["events"].as_array().unwrap().iter().any(|event| {
            event["kind"] == "status" && event["title"] == "跳过 R02.jpg"
        }));
        assert_eq!(
            done["result"]["message"],
            "已处理 2/2 帧：草稿 0 · 未处理 2 节段"
        );
        // R02 records untouched.
        let saved = SubjectStore::new(&env.subject_root).unwrap().load_frame(&r02, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "confirmed");
    }

    #[tokio::test]
    async fn track_frames_cancel_mid_batch_keeps_first_frame_and_groups_history() {
        // Frame 1: track + save_draft + final (3 calls). Call 4 starts frame 2
        // and blocks until cancelled.
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let provider = ScriptedProvider::gated(
            vec![
                tool_call("f1a", "track_from_previous", json!({"vertebrae": ["L1"]})),
                tool_call("f1b", "save_draft", draft_args()),
                final_turn("R02 已处理"),
                final_turn("R03 不应完成"),
            ],
            4,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut anchor = Measurement::from_template(
            &template,
            &Transform {
                cx: 70.0,
                cy: 50.0,
                lam: 0.8,
                phi_deg: 0.0,
            },
        );
        anchor.vertebra = "L1".to_string();
        anchor.review_state = "confirmed".to_string();
        anchor.source = "human".to_string();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(anchor).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "track_frames",
                "frame_count": 2,
            }),
        );
        tokio::time::timeout(Duration::from_secs(3), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let cancel = manager.cancel_job(job["id"].as_str().unwrap()).unwrap();
        assert_eq!(cancel["status"], "running");
        assert_eq!(cancel["error"], Value::Null);
        release.add_permits(1);
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "cancelled", "{done}");
        assert_eq!(done["error"], "已取消");
        let drafts = done["result"]["drafts"].as_array().unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0]["frame"], "R02.jpg");
        assert_eq!(done["result"]["history_recorded"], true);
        assert_eq!(done["result"]["history_label"], "Agent：批量跟踪草稿");
        let frames = done["result"]["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["frame"], "R02.jpg");
        assert_eq!(frames[0]["drafts"], 1);
        let store = SubjectStore::new(&env.subject_root).unwrap();
        let r02 = store.load_frame(&env.subject_root.join("高剂量X线").join("R02.jpg"), 160, 120);
        let r03 = store.load_frame(&env.subject_root.join("高剂量X线").join("R03.jpg"), 160, 120);
        assert_eq!(r02.vertebrae["L1"].review_state, "draft");
        assert!(r03.vertebrae.is_empty());
        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].2.len(), 1);
        // Ensure provider only got 4 calls (second frame aborted).
        assert_eq!(provider.calls.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn track_frames_rejects_repeat_and_end_of_series() {
        let provider = make_job(vec![]);
        let env = fixture(provider);
        let manager = &env.manager;
        let repeat_err = manager
            .start_job(
                &json!({
                    "subject": "0001",
                    "series": "高剂量X线",
                    "frame": "R01.jpg",
                    "task": "track_frames",
                    "frame_count": 1,
                    "repeat": "R2",
                }),
                None,
            )
            .unwrap_err();
        assert_eq!(repeat_err.status_code(), 400);
        assert!(repeat_err.message().contains("盲标副本内不支持批量跟踪"));
        let end_err = manager
            .start_job(
                &json!({
                    "subject": "0001",
                    "series": "高剂量X线",
                    "frame": "R04.jpg",
                    "task": "track_frames",
                    "frame_count": 2,
                }),
                None,
            )
            .unwrap_err();
        assert_eq!(end_err.status_code(), 400);
        assert!(end_err.message().contains("没有可跟踪的帧"));
        let preflight_err = manager
            .track_preflight("0001", "高剂量X线", "R01.jpg", Some(2), Some("R2"))
            .unwrap_err();
        assert!(preflight_err.message().contains("repeat"));
        let preflight = manager
            .track_preflight("0001", "高剂量X线", "R01.jpg", Some(2), None)
            .unwrap();
        assert_eq!(preflight["frame_count"], 2);
    }

    #[tokio::test]
    async fn list_get_after_preview_prune_and_cleanup() {
        let provider = make_job(vec![final_turn("done")]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut ids = Vec::new();
        for _ in 0..3 {
            let job = start(manager, review_payload());
            ids.push(job["id"].as_str().unwrap().to_string());
            let done = wait_job(manager, job["id"].as_str().unwrap()).await;
            assert_eq!(done["status"], "completed");
        }
        let list = manager.list_jobs(Some("0001"), 20);
        assert_eq!(list.len(), 3);
        assert!(list.iter().all(|job| job["subject"] == "0001"));
        assert_eq!(list[0]["id"], ids[2]);
        let other = manager.list_jobs(Some("nope"), 20);
        assert!(other.is_empty());
        let limited = manager.list_jobs(None, 2);
        assert_eq!(limited.len(), 2);

        let after = manager.get_job(&ids[2], 0).unwrap()["next_seq"].as_u64().unwrap();
        let page = manager.get_job(&ids[2], after as i64).unwrap();
        assert_eq!(page["events"], json!([]));
        assert!(manager.get_job("missing", 0).is_none());
        assert!(manager.get_preview("missing").is_none());

        // Prune old finished jobs above MAX_JOBS (24).
        for _ in 0..(MAX_JOBS + 2 - 3) {
            let job = start(manager, review_payload());
            wait_job(manager, job["id"].as_str().unwrap()).await;
        }
        let all_jobs = manager.list_jobs(None, 50);
        assert!(all_jobs.len() as i64 <= MAX_JOBS, "jobs={}", all_jobs.len());
        // Oldest job was pruned.
        assert!(manager.get_job(&ids[0], 0).is_none());
        assert_eq!(provider.calls.lock().unwrap().len(), (MAX_JOBS + 2) as usize);
    }

    #[tokio::test]
    async fn history_callback_panic_is_reported_as_warning() {
        let provider = make_job(vec![
            tool_call("c1", "save_draft", draft_args()),
            final_turn("done"),
        ]);
        let env = fixture_with_provider(factory_for(provider));
        env.manager.set_history_callback(Some(Arc::new(
            |_root: &Path, _label: &str, _before: &[(PathBuf, Option<Vec<u8>>)]| {
                panic!("history boom");
            },
        )));
        let job = start(
            &env.manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L1",
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        assert_eq!(done["result"]["history_recorded"], false);
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("无法记录撤销历史")));
    }

    #[tokio::test]
    async fn config_path_update_and_data_root_switch_surface() {
        let provider = make_job(vec![]);
        let env = fixture(provider);
        let manager = &env.manager;
        assert_eq!(manager.config_path(), Some(env.config_path.clone()));
        let new_root = env._temp.path().join("other-root");
        std::fs::create_dir_all(&new_root).unwrap();
        let switched = manager.set_data_root(&new_root);
        assert_eq!(switched, resolve_path(&new_root));
        assert_eq!(manager.data_root(), resolve_path(&new_root));
        // Missing subject errors cleanly as 400.
        let err = manager.start_job(&review_payload(), None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        // Public config doesn't expose secret; updates persist to temp file.
        let cfg = manager
            .update_config(&json!({"model": "new-model"}))
            .unwrap();
        assert_eq!(cfg["model"], "new-model");
        assert!(cfg.get("api_key").is_none());
        let raw: Value = serde_json::from_str(
            &std::fs::read_to_string(&env.config_path).unwrap(),
        )
        .unwrap();
        assert_eq!(raw["model"], "new-model");
        assert_eq!(raw["api_key"], "test-secret-key");
        let _ = MissingRecord::new("L1");
        let _ = VERTEBRAE;
        let _ = HashMap::<String, String>::new();
    }
    #[tokio::test]
    async fn render_messages_are_pruned_and_images_are_compact() {
        let render = |id: &str, show_existing: bool| {
            tool_call(
                id,
                "render_vertebra",
                json!({
                    "vertebra": "L1",
                    "show_existing": show_existing,
                    "candidate": {
                        "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                        "template_version": 1
                    },
                }),
            )
        };
        let provider = make_job(vec![
            render("r1", false),
            render("r2", true),
            render("r3", false),
            final_turn("完成"),
        ]);
        let env = fixture(provider.clone());
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_vertebra", "vertebra": "L1"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        let last = &calls[3];
        let image_messages: Vec<&Value> = last
            .iter()
            .filter(|message| is_render_image_message(message))
            .collect();
        assert!(
            image_messages.len() <= MAX_CONTEXT_RENDER_MESSAGES,
            "too many image messages: {}",
            image_messages.len()
        );
        assert!(image_messages.len() >= 1);
        for message in &image_messages {
            for part in message["content"].as_array().unwrap() {
                if part["type"] == "image_url" {
                    assert_eq!(part["image_url"]["detail"], "low");
                    let url = part["image_url"]["url"].as_str().unwrap();
                    assert!(
                        url.starts_with("data:image/jpeg;base64,")
                            || url.starts_with("data:image/png;base64,"),
                        "{url}"
                    );
                }
            }
        }
        assert!(last.iter().any(|message| {
            message.get("content").and_then(Value::as_str).is_some_and(|text| {
                text.contains("Earlier rendered image omitted")
            })
        }));
    }

    #[tokio::test]
    async fn annotate_frame_nudges_unfinished_levels_and_auto_completes() {
        let mut l2 = draft_args();
        l2["vertebra"] = json!("L2");
        let provider = make_job(vec![
            final_turn("提前结束"),
            tool_call("s1", "save_drafts", json!({"candidates": [draft_args(), l2]})),
        ]);
        let env = fixture(provider.clone());
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let nudge_text = calls[1]
            .iter()
            .filter_map(|message| message.get("content").and_then(Value::as_str))
            .any(|text| text.contains("尚未处理以下必需节段：L1、L2"));
        assert!(nudge_text, "missing nudge in second request");
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 2);
        assert_eq!(done["result"]["message"], "已保存 L1、L2 草稿；提前结束");
        assert_eq!(done["result"]["model_note"], "提前结束");
        assert!(done["result"].get("incomplete_levels").is_none());
    }

    #[tokio::test]
    async fn partial_failure_after_write_keeps_partial_summary() {
        let provider = make_job(vec![
            tool_call("s1", "save_draft", draft_args()),
            Turn::Error("模型断开".to_string()),
        ]);
        let env = fixture(provider.clone());
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "failed", "{done}");
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        assert!(done["result"]["message"]
            .as_str()
            .unwrap()
            .contains("后续模型请求失败"));
        assert!(done["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("已保留")));
    }

    #[tokio::test]
    async fn pause_holds_between_steps_and_resume_completes_with_action_data() {
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let provider = ScriptedProvider::gated(
            vec![
                tool_call(
                    "r",
                    "render_vertebra",
                    json!({
                        "vertebra": "L1",
                        "candidate": {
                            "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                            "template_version": 1
                        }
                    }),
                ),
                tool_call("s", "save_draft", draft_args()),
            ],
            1,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(provider.clone());
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_vertebra", "vertebra": "L1"
            }),
        );
        let id = job["id"].as_str().unwrap().to_string();
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let paused = env.manager.pause_job(&id).unwrap();
        assert_eq!(paused["paused"], true);
        // The provider request is still in flight, so the worker has not yet
        // reached the pause boundary.
        assert_eq!(paused["pause_pending"], true);
        assert_eq!(paused["status"], "running");
        release.add_permits(1);
        tokio::time::sleep(Duration::from_millis(80)).await;
        let mid = env.manager.get_job(&id, 0).unwrap();
        assert_eq!(mid["status"], "running", "{mid}");
        assert_eq!(mid["paused"], true);
        assert_eq!(mid["pause_pending"], false);
        assert!(
            mid["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["kind"] == "status" && event["title"] == "已暂停"),
            "missing paused status event: {mid}"
        );
        assert!(
            mid["events"]
                .as_array()
                .unwrap()
                .iter()
                .all(|event| event["kind"] != "tool"),
            "no tool should run while paused: {mid}"
        );
        let resumed = env.manager.resume_job(&id).unwrap();
        assert_eq!(resumed["paused"], false);
        assert_eq!(resumed["pause_pending"], false);
        let done = wait_job(&env.manager, &id).await;
        assert_eq!(done["status"], "completed", "{done}");
        let tool_events: Vec<&Value> = done["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["kind"] == "tool")
            .collect();
        assert_eq!(tool_events.len(), 2);
        assert_eq!(tool_events[0]["name"], "render_vertebra");
        assert_eq!(tool_events[0]["data"]["action"], "observe_vertebra");
        assert_eq!(tool_events[0]["data"]["transform"]["cx"], 70.0);
        assert_eq!(tool_events[0]["data"]["preview_version"], 1);
        assert_eq!(tool_events[0]["data"]["round"], 1);
        assert_eq!(tool_events[1]["name"], "save_draft");
        assert_eq!(tool_events[1]["data"]["action"], "save_draft");
        assert_eq!(tool_events[1]["data"]["candidates"][0]["vertebra"], "L1");
        assert_eq!(tool_events[1]["data"]["round"], 2);
        assert!(env
            .manager
            .get_preview_version(&id, Some(1))
            .unwrap()
            .starts_with(b"\x89PNG"));
        assert!(env.manager.get_preview_version(&id, Some(99)).is_none());
    }

    #[tokio::test]
    async fn cancel_while_paused_finishes_cancelled_without_running_tools() {
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let provider = ScriptedProvider::gated(
            vec![tool_call(
                "r",
                "render_vertebra",
                json!({
                    "vertebra": "L1",
                    "candidate": {
                        "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                        "template_version": 1
                    }
                }),
            )],
            1,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(provider);
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_vertebra", "vertebra": "L1"
            }),
        );
        let id = job["id"].as_str().unwrap().to_string();
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let paused = env.manager.pause_job(&id).unwrap();
        assert_eq!(paused["paused"], true);
        assert_eq!(paused["pause_pending"], true);
        release.add_permits(1);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let waiting = env.manager.get_job(&id, 0).unwrap();
        assert_eq!(waiting["paused"], true);
        assert_eq!(waiting["pause_pending"], false);
        let cancelled = env.manager.cancel_job(&id).unwrap();
        assert_eq!(cancelled["status"], "running");
        assert_eq!(cancelled["cancel_requested"], true);
        assert_eq!(cancelled["paused"], false);
        assert_eq!(cancelled["pause_pending"], false);
        let done = wait_job(&env.manager, &id).await;
        assert_eq!(done["status"], "cancelled", "{done}");
        assert_eq!(done["paused"], false);
        assert_eq!(done["pause_pending"], false);
        assert!(done["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["kind"] != "tool"));
    }

    #[tokio::test]
    async fn annotate_without_writes_does_not_echo_model_success_claim() {
        let provider = make_job(vec![
            tool_call("c1", "save_draft", draft_args()),
            final_turn("已完成：保存 L1 草稿"),
        ]);
        let env = fixture(provider);
        let manager = &env.manager;
        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L2",
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        assert_eq!(done["result"]["drafts"], json!([]));
        assert_eq!(done["result"]["missing"], json!([]));
        let message = done["result"]["message"].as_str().unwrap();
        assert!(message.contains("未执行任何写入"), "{message}");
        assert!(message.contains("L2"), "{message}");
        assert!(
            done["result"].get("model_note").is_none(),
            "misleading success claim must not be stored as model_note: {done}"
        );
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("未处理节段：L2")));
    }

    #[tokio::test]
    async fn annotate_frame_excludes_recorded_levels_from_targets_and_warnings() {
        let mut l2 = draft_args();
        l2["vertebra"] = json!("L2");
        let provider = make_job(vec![
            tool_call("s1", "save_draft", l2),
            final_turn("不应到达"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut confirmed = Measurement::from_template(
            &template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        confirmed.vertebra = "L1".to_string();
        confirmed.review_state = "confirmed".to_string();
        confirmed.source = "human".to_string();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(confirmed).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        // Only L2 was required, so saving it auto-completed after one model call.
        assert_eq!(provider.calls.lock().unwrap().len(), 1);
        let calls = provider.calls.lock().unwrap();
        let user_prompt = calls[0][1]["content"].as_str().unwrap();
        assert!(user_prompt.contains("Required levels: L2."), "{user_prompt}");
        assert!(!user_prompt.contains("L1"), "{user_prompt}");
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        assert_eq!(done["result"]["drafts"][0]["vertebra"], "L2");
        assert_eq!(done["result"]["message"], "已保存 L2 草稿");
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings
            .iter()
            .all(|warning| !warning.as_str().unwrap().contains("未处理节段")));
        assert!(done["result"].get("incomplete_levels").is_none());
        // Confirmed L1 remains untouched.
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(saved.vertebrae["L1"].source, "human");
        assert_eq!(saved.vertebrae["L2"].review_state, "draft");
    }

    #[tokio::test]
    async fn annotate_frame_with_all_levels_recorded_completes_without_model_call() {
        let provider = make_job(vec![final_turn("不应到达")]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut confirmed = Measurement::from_template(
            &template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        confirmed.vertebra = "L1".to_string();
        confirmed.review_state = "confirmed".to_string();
        confirmed.source = "human".to_string();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(confirmed).unwrap();
        let mut missing = MissingRecord::new("L2");
        missing.review_state = "confirmed".to_string();
        missing.source = "human".to_string();
        session.mark_missing(missing).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        assert!(provider.calls.lock().unwrap().is_empty());
        assert_eq!(done["result"]["message"], "当前帧无待处理节段");
        assert_eq!(done["result"]["drafts"], json!([]));
        assert_eq!(done["result"]["missing"], json!([]));
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(done["result"].get("incomplete_levels").is_none());
        assert!(done["events"].as_array().unwrap().iter().any(|event| {
            event["kind"] == "status" && event["title"] == "跳过当前帧"
        }));
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(saved.missing["L2"].review_state, "confirmed");
    }

    #[tokio::test]
    async fn model_rounds_capture_diagnostics_and_events_capture_timing() {
        let long_content = "a".repeat(260);
        let provider = make_job(vec![
            Turn::Message(
                json!({
                    "role": "assistant",
                    "content": long_content,
                    "reasoning_content": "hidden reasoning text",
                    "_meta": {"finish_reason": "tool_calls", "reasoning_chars": 42},
                    "tool_calls": [{
                        "id": "c1",
                        "type": "function",
                        "function": {"name": "get_frame_context", "arguments": "{}"}
                    }]
                }),
                json!({"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}),
            ),
            final_turn("done"),
        ]);
        let env = fixture(provider.clone());
        let job = start(&env.manager, review_payload());
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let rounds = done["result"]["model_rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), 2, "{rounds:?}");
        assert_eq!(rounds[0]["round"], 1);
        assert!(rounds[0]["duration_ms"].as_u64().is_some());
        assert_eq!(rounds[0]["prompt_tokens"], 11);
        assert_eq!(rounds[0]["completion_tokens"], 7);
        assert_eq!(rounds[0]["total_tokens"], 18);
        assert_eq!(rounds[0]["finish_reason"], "tool_calls");
        assert_eq!(rounds[0]["assistant_chars"], 260);
        assert_eq!(
            rounds[0]["assistant_preview"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            200
        );
        assert_eq!(rounds[0]["reasoning_chars"], 42);
        assert_eq!(rounds[0]["tool_count"], 1);
        assert!(!rounds[0].to_string().contains("hidden reasoning text"));
        assert_eq!(rounds[1]["round"], 2);
        assert_eq!(rounds[1]["prompt_tokens"], 10);
        assert_eq!(rounds[1]["completion_tokens"], 5);
        assert_eq!(rounds[1]["total_tokens"], 15);
        assert_eq!(rounds[1]["finish_reason"], Value::Null);
        assert_eq!(rounds[1]["assistant_chars"], 4);
        assert_eq!(rounds[1]["assistant_preview"], "done");
        assert_eq!(rounds[1]["reasoning_chars"], 0);
        assert_eq!(rounds[1]["tool_count"], 0);

        // Internal metadata and nonstandard reasoning fields are stripped
        // before the assistant message enters the next API request.
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for message in &calls[1] {
            assert!(message.get("_meta").is_none(), "{message}");
            assert!(message.get("reasoning_content").is_none(), "{message}");
            assert!(message.get("reasoning").is_none(), "{message}");
        }
        drop(calls);

        let events = done["events"].as_array().unwrap();
        let tool_event = events
            .iter()
            .find(|event| event["kind"] == "tool" && event["name"] == "get_frame_context")
            .expect("tool event");
        assert_eq!(tool_event["data"]["round"], 1);
        assert!(tool_event["data"]["model_ms"].as_u64().is_some(), "{tool_event}");
        assert!(tool_event["data"]["tool_ms"].as_u64().is_some(), "{tool_event}");
        assert!(tool_event["seq"].as_u64().is_some());
        assert!(tool_event["updated_seq"].as_u64().is_some());
    }

    #[tokio::test]
    async fn model_rounds_record_provider_error_entries() {
        let provider = make_job(vec![Turn::Error("模型断开".to_string())]);
        let env = fixture(provider);
        let job = start(&env.manager, review_payload());
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "failed", "{done}");
        let rounds = done["result"]["model_rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert_eq!(rounds[0]["round"], 1);
        assert_eq!(rounds[0]["finish_reason"], "error");
        assert!(rounds[0]["duration_ms"].as_u64().is_some());
        assert_eq!(rounds[0]["tool_count"], 0);
        assert_eq!(rounds[0]["total_tokens"], 0);
        assert_eq!(rounds[0]["assistant_chars"], 0);
        assert_eq!(rounds[0]["assistant_preview"], "");
        assert_eq!(rounds[0]["reasoning_chars"], 0);
    }

    #[test]
    fn token_budget_resolution_uses_default_minimum_and_env_override() {
        assert_eq!(resolve_max_tokens(None), 500_000);
        assert_eq!(resolve_max_tokens(Some("")), 500_000);
        assert_eq!(resolve_max_tokens(Some("not-a-number")), 500_000);
        assert_eq!(resolve_max_tokens(Some("0")), 500_000);
        assert_eq!(resolve_max_tokens(Some("-100")), 500_000);
        assert_eq!(resolve_max_tokens(Some("500")), 10_000);
        assert_eq!(resolve_max_tokens(Some(" 25000 ")), 25_000);
        assert_eq!(
            resolve_max_tokens(Some("999999999999999999999999999")),
            500_000
        );
    }

    #[tokio::test]
    async fn token_budget_stops_before_next_model_call_and_keeps_writes() {
        let mut env_map = EnvMap::new();
        env_map.insert(
            "LUMBARLABEL_AGENT_MAX_TOKENS".to_string(),
            "10000".to_string(),
        );
        let provider = make_job(vec![
            Turn::Message(
                json!({
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "s1",
                        "type": "function",
                        "function": {"name": "save_draft", "arguments": draft_args().to_string()}
                    }]
                }),
                json!({"prompt_tokens": 8000, "completion_tokens": 4000, "total_tokens": 12000}),
            ),
            final_turn("不应到达"),
        ]);
        let env = fixture_with_env(provider.clone(), env_map);
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "partial", "{done}");
        assert_eq!(provider.calls.lock().unwrap().len(), 1);
        assert_eq!(done["step_limit_reached"], false);
        assert_eq!(done["result"]["message"], BUDGET_STOP_MESSAGE);
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|warning| {
            warning
                .as_str()
                .unwrap()
                .contains("已达到单任务 token 预算上限（10000 tokens）")
        }));
        assert!(warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("仅保留已完成写入")));
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        assert_eq!(done["result"]["drafts"][0]["vertebra"], "L1");
        assert_eq!(done["result"]["usage"]["total_tokens"], 12000);
        let rounds = done["result"]["model_rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), 1);
        assert_eq!(rounds[0]["finish_reason"], Value::Null);
    }

    #[tokio::test]
    async fn repeated_no_write_rounds_stop_along_task_with_summary() {
        let turns: Vec<Turn> = (0..15)
            .map(|index| {
                // Alternate read tools so the toolbox adjacent-duplicate guard
                // is not what ends the run; this test exercises the manager's
                // no-write round limit.
                let name = if index % 2 == 0 {
                    "get_frame_context"
                } else {
                    "get_annotation_guide"
                };
                tool_call(&format!("c{index}"), name, json!({}))
            })
            .collect();
        let provider = make_job(turns);
        let env = fixture(provider.clone());
        env.manager
            .update_config(&json!({"max_steps": 30}))
            .unwrap();
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_vertebra", "vertebra": "L1"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "partial", "{done}");
        assert_eq!(done["step_limit_reached"], false);
        assert_eq!(provider.calls.lock().unwrap().len(), 13);
        assert_eq!(done["result"]["message"], STALL_STOP_MESSAGE);
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|warning| {
            let text = warning.as_str().unwrap();
            text.contains("连续 13 轮模型调用未产生任何写入") && text.contains("已停止该任务")
        }));
        assert_eq!(
            done["result"]["model_rounds"].as_array().unwrap().len(),
            13
        );
    }


    fn seed_measurement_for(
        env: &Env,
        level: &str,
        transform: &Transform,
        review_state: &str,
        source: &str,
        repeat: Option<&str>,
    ) {
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template(level).unwrap().clone();
        let mut measurement = Measurement::from_template(&template, transform);
        measurement.vertebra = level.to_string();
        measurement.review_state = review_state.to_string();
        measurement.source = source.to_string();
        match repeat {
            Some(repeat_id) => {
                session
                    .open_repeat(&env.image_path, repeat_id, 160, 120)
                    .unwrap();
            }
            None => {
                session.open_image(&env.image_path, 160, 120);
            }
        }
        session.add_measurement(measurement).unwrap();
    }

    fn adjust_payload(vertebra: &str, instruction: &str) -> Value {
        json!({
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "task": "adjust_annotation",
            "vertebra": vertebra,
            "instruction": instruction,
        })
    }

    #[tokio::test]
    async fn adjust_annotation_updates_only_target_draft_and_records_history() {
        let provider = make_job(vec![
            tool_call("r1", "render_vertebra", json!({"vertebra": "L1"})),
            tool_call(
                "a1",
                "adjust_candidate",
                json!({
                    "candidate": {
                        "vertebra": "L1", "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                        "sign": 1, "template_version": 1,
                        "template_source": "高剂量X线/R01.jpg"
                    },
                    "dx": 6, "dy": 4, "scale_factor": 1.0, "rotate_deg": 2.0
                }),
            ),
            tool_call(
                "s1",
                "save_draft",
                json!({
                    "vertebra": "L1", "cx": 76, "cy": 54, "lam": 0.8, "phi_deg": 2,
                    "sign": 1, "template_version": 1,
                    "template_source": "高剂量X线/R01.jpg"
                }),
            ),
        ]);
        let env = fixture(provider.clone());
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            None,
        );
        seed_measurement_for(
            &env,
            "L2",
            &Transform { cx: 60.0, cy: 90.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            None,
        );
        let instruction = "稍微向右下移动，贴合终板";
        let job = start(&env.manager, adjust_payload("L1", instruction));
        assert_eq!(job["task"], "adjust_annotation");
        assert_eq!(job["vertebra"], "L1");
        assert_eq!(job["instruction"], instruction);
        assert_eq!(job["max_steps"], 6);
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        assert_eq!(done["instruction"], instruction);
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        let draft = &done["result"]["drafts"][0];
        assert_eq!(draft["vertebra"], "L1");
        assert_eq!(draft["review_state"], "draft");
        assert_eq!(draft["source"], "llm");
        assert_eq!(draft["cx"], 76.0);
        assert_eq!(draft["cy"], 54.0);
        assert_eq!(draft["phi_deg"], 2.0);
        assert_eq!(draft["template_version"], 1);
        assert_eq!(draft["template_source"], "高剂量X线/R01.jpg");
        assert_eq!(done["result"]["history_recorded"], true);
        assert_eq!(done["result"]["history_label"], "Agent：调整 L1 草稿");

        // Prompt and tool schemas follow the adjust_annotation contract.
        let calls = provider.calls.lock().unwrap();
        assert!(!calls.is_empty());
        let prompt = calls[0][1]["content"].as_str().unwrap();
        assert!(
            prompt.contains("locally adjust ONLY the existing AI draft annotation for L1"),
            "{prompt}"
        );
        assert!(prompt.contains(instruction), "{prompt}");
        assert!(prompt.contains("Keep its vertebra label L1 unchanged"), "{prompt}");
        assert!(prompt.contains("preserve template_version/template_source"), "{prompt}");
        assert!(prompt.contains("save_draft exactly once for L1"), "{prompt}");
        let tools = provider.tool_names.lock().unwrap()[0].clone();
        for expected in [
            "get_frame_context",
            "list_templates",
            "render_template",
            "render_bone_enhanced",
            "render_vertebra",
            "fit_template",
            "adjust_candidate",
            "save_draft",
        ] {
            assert!(tools.contains(&expected.to_string()), "missing {expected}: {tools:?}");
        }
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
            assert!(!tools.contains(&forbidden.to_string()), "leaked {forbidden}: {tools:?}");
        }

        // Saved geometry changed only for L1; L2 is untouched.
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        let l1 = saved.vertebrae["L1"].transform.as_ref().unwrap();
        assert!((l1.cx - 76.0).abs() < 1e-6);
        assert!((l1.cy - 54.0).abs() < 1e-6);
        assert!((l1.phi_deg - 2.0).abs() < 1e-6);
        assert_eq!(saved.vertebrae["L1"].review_state, "draft");
        assert_eq!(saved.vertebrae["L1"].source, "llm");
        let l2 = saved.vertebrae["L2"].transform.as_ref().unwrap();
        assert!((l2.cx - 60.0).abs() < 1e-6);
        assert!((l2.cy - 90.0).abs() < 1e-6);
        assert!((l2.phi_deg - 0.0).abs() < 1e-6);

        // History captured the pre-write geometry so undo can restore it.
        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].1, "Agent：调整 L1 草稿");
        assert_eq!(history[0].2.len(), 1);
        let before_bytes = history[0].2[0].1.as_ref().expect("before snapshot");
        let before_value: Value = serde_json::from_slice(before_bytes).unwrap();
        let before_frame = crate::models::FrameAnnotation::from_value(&before_value).unwrap();
        let before_l1 = before_frame.vertebrae["L1"].transform.as_ref().unwrap();
        assert!((before_l1.cx - 70.0).abs() < 1e-6);
        assert!((before_l1.cy - 50.0).abs() < 1e-6);

        // Tool events expose before/transform/delta with template provenance.
        let tool_events: Vec<&Value> = done["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["kind"] == "tool")
            .collect();
        let names: Vec<&str> = tool_events
            .iter()
            .map(|event| event["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["render_vertebra", "adjust_candidate", "save_draft"]);
        let render_data = &tool_events[0]["data"];
        assert_eq!(render_data["action"], "observe_vertebra");
        assert_eq!(render_data["transform"]["cx"], 70.0);
        assert_eq!(render_data["transform"]["template_version"], 1);
        assert_eq!(render_data["transform"]["template_source"], "高剂量X线/R01.jpg");
        let adjust_data = &tool_events[1]["data"];
        assert_eq!(adjust_data["action"], "transform");
        assert_eq!(adjust_data["vertebra"], "L1");
        assert_eq!(adjust_data["before"]["cx"], 70.0);
        assert_eq!(adjust_data["transform"]["cx"], 76.0);
        assert_eq!(adjust_data["transform"]["cy"], 54.0);
        assert_eq!(adjust_data["transform"]["lam"], 0.8);
        assert_eq!(adjust_data["transform"]["phi_deg"], 2.0);
        assert_eq!(adjust_data["transform"]["template_version"], 1);
        assert_eq!(adjust_data["transform"]["template_source"], "高剂量X线/R01.jpg");
        assert_eq!(adjust_data["delta"]["dx"], 6.0);
        assert_eq!(adjust_data["delta"]["dy"], 4.0);
        assert_eq!(adjust_data["delta"]["rotate_deg"], 2.0);
        let save_data = &tool_events[2]["data"];
        assert_eq!(save_data["action"], "save_draft");
        assert_eq!(save_data["transform"]["cx"], 76.0);
        assert_eq!(save_data["transform"]["template_version"], 1);
        assert_eq!(save_data["transform"]["template_source"], "高剂量X线/R01.jpg");
    }

    #[tokio::test]
    async fn adjust_annotation_rejects_invalid_targets_and_inputs() {
        let env = fixture(make_job(vec![]));
        let manager = &env.manager;

        // Invalid vertebra.
        let err = manager
            .start_job(&adjust_payload("L9", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("vertebra"), "{err}");

        // Seed a valid AI draft, then test instruction validation.
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            None,
        );
        let missing_instruction = json!({
            "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
            "task": "adjust_annotation", "vertebra": "L1",
        });
        let err = manager.start_job(&missing_instruction, None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("instruction"), "{err}");
        let blank = adjust_payload("L1", "   \n\t ");
        let err = manager.start_job(&blank, None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("instruction"), "{err}");
        let long = adjust_payload("L1", &"a".repeat(501));
        let err = manager.start_job(&long, None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("instruction") && err.message().contains("500"), "{err}");

        // Confirmed records cannot be adjusted.
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "confirmed",
            "human",
            None,
        );
        let err = manager
            .start_job(&adjust_payload("L1", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("已确认") && err.message().contains("不能"), "{err}");

        // Human drafts cannot be overwritten by AI.
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "human",
            None,
        );
        let err = manager
            .start_job(&adjust_payload("L1", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("人工草稿"), "{err}");

        // Missing records are not adjustable.
        {
            let mut session = Session::new(&env.subject_root).unwrap();
            session.open_image(&env.image_path, 160, 120);
            session.remove_measurement("L1").unwrap();
            let mut missing = MissingRecord::new("L1");
            missing.review_state = "draft".to_string();
            missing.source = "llm".to_string();
            session.mark_missing(missing).unwrap();
        }
        let err = manager
            .start_job(&adjust_payload("L1", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("缺失") || err.message().contains("仅支持微调"), "{err}");

        // Non-existent target.
        let empty_env = fixture(make_job(vec![]));
        let err = empty_env
            .manager
            .start_job(&adjust_payload("L1", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(
            err.message().contains("仅支持微调") || err.message().contains("没有已有"),
            "{err}"
        );
        // Repeat scope must not read or accept a primary-only annotation.
        let repeat_env = fixture(make_job(vec![]));
        seed_measurement_for(
            &repeat_env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            None,
        );
        let mut repeat_payload = adjust_payload("L1", "向右移动");
        repeat_payload["repeat"] = json!("R2");
        let err = repeat_env
            .manager
            .start_job(&repeat_payload, None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("仅支持微调"), "{err}");

        // None of the rejected starts created a job.
        assert!(manager.list_jobs(None, 50).is_empty());
        assert!(empty_env.manager.list_jobs(None, 50).is_empty());
        assert!(repeat_env.manager.list_jobs(None, 50).is_empty());
    }

    #[tokio::test]
    async fn adjust_annotation_repeat_scope_reads_and_writes_repeat_only() {
        let provider = make_job(vec![
            tool_call("ctx", "get_frame_context", json!({})),
            tool_call(
                "a1",
                "adjust_candidate",
                json!({
                    "candidate": {
                        "vertebra": "L1", "cx": 72, "cy": 52, "lam": 0.8, "phi_deg": 0,
                        "sign": 1, "template_version": 1,
                        "template_source": "高剂量X线/R01.jpg"
                    },
                    "dx": 4, "dy": 0
                }),
            ),
            tool_call(
                "s1",
                "save_draft",
                json!({
                    "vertebra": "L1", "cx": 76, "cy": 52, "lam": 0.8, "phi_deg": 0,
                    "sign": 1, "template_version": 1,
                    "template_source": "高剂量X线/R01.jpg"
                }),
            ),
        ]);
        let env = fixture(provider.clone());
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 66.0, cy: 46.0, lam: 0.9, phi_deg: 0.0 },
            "confirmed",
            "human",
            None,
        );
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 72.0, cy: 52.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            Some("R2"),
        );
        let mut payload = adjust_payload("L1", "向右移动");
        payload["repeat"] = json!("R2");
        let job = start(&env.manager, payload);
        assert_eq!(job["repeat"], "R2");
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");

        let calls = provider.calls.lock().unwrap();
        let prompt = calls[0][1]["content"].as_str().unwrap();
        assert!(prompt.contains("Scope: blind repeat 'R2'"), "{prompt}");
        // The context tool result must reflect the repeat annotation only.
        let context_tool = calls[1]
            .iter()
            .rev()
            .find(|message| message["role"] == "tool" && message["name"] == "get_frame_context")
            .expect("context tool message");
        let context_text = context_tool["content"].as_str().unwrap();
        assert!(context_text.contains("\"blind_repeat\":\"R2\""), "{context_text}");
        assert!(context_text.contains("72"), "{context_text}");
        assert!(!context_text.contains("\"cx\":66"), "{context_text}");

        let store = SubjectStore::new(&env.subject_root).unwrap();
        let repeat_frame = store.load_repeat(&env.image_path, "R2", 160, 120).unwrap();
        let repeat_l1 = repeat_frame.vertebrae["L1"].transform.as_ref().unwrap();
        assert!((repeat_l1.cx - 76.0).abs() < 1e-6);
        assert_eq!(repeat_frame.vertebrae["L1"].review_state, "draft");
        assert_eq!(repeat_frame.vertebrae["L1"].source, "llm");
        let primary = store.load_frame(&env.image_path, 160, 120);
        let primary_l1 = primary.vertebrae["L1"].transform.as_ref().unwrap();
        assert!((primary_l1.cx - 66.0).abs() < 1e-6);
        assert_eq!(primary.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(primary.vertebrae["L1"].source, "human");

        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].1, "Agent：调整 L1 草稿");
        assert!(history[0].2[0].0.to_string_lossy().contains("repeats"));
    }

