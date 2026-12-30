use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lumbarlabel_core::agent::{AgentManager, HistoryCallback};
use lumbarlabel_core::app_settings::{default_data_root, write_data_root_setting};
use lumbarlabel_core::paths::{expand_user, resolve_path};
use lumbarlabel_core::store::StoreError;
use serde_json::Value;

use crate::common::ApiResult;
use crate::history::{
    history_for_root, history_state_value, record_history_entry, FileSnapshot, HistoryState,
};

pub const IMAGE_CACHE_SIZE: usize = 48;
pub const THUMBNAIL_CACHE_SIZE: usize = 320;

pub fn prepare_data_root(root: &Path) -> Option<String> {
    let exists = match fs::metadata(root) {
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => {
            return Some(format!(
                "无法访问数据目录，请检查路径或权限：{}",
                root.display()
            ))
        }
    };
    if exists {
        match fs::metadata(root) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Some(format!("路径不是目录：{}", root.display())),
            Err(_) => {
                return Some(format!(
                    "无法访问数据目录，请检查路径或权限：{}",
                    root.display()
                ))
            }
        }
    }
    if fs::create_dir_all(root).is_err() {
        return Some(format!(
            "无法创建数据目录，请检查路径或权限：{}",
            root.display()
        ));
    }
    match fs::metadata(root) {
        Ok(meta) if meta.is_dir() => None,
        Ok(_) => Some(format!("路径不是目录：{}", root.display())),
        Err(_) => Some(format!(
            "无法访问数据目录，请检查路径或权限：{}",
            root.display()
        )),
    }
}

#[derive(Default)]
struct CacheBucket {
    map: HashMap<String, Vec<u8>>,
    order: VecDeque<String>,
}

impl CacheBucket {
    fn get(&mut self, key: &str) -> Option<Vec<u8>> {
        let value = self.map.get(key).cloned();
        if value.is_some() {
            if let Some(pos) = self.order.iter().position(|item| item == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.to_string());
        }
        value
    }
    fn put(&mut self, key: String, value: Vec<u8>, limit: usize) {
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|item| item == &key) {
                self.order.remove(pos);
            }
        }
        self.map.insert(key.clone(), value);
        self.order.push_back(key);
        while self.map.len() > limit {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
    }
    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

#[derive(Default)]
struct CacheState {
    image: CacheBucket,
    thumbnail: CacheBucket,
}

pub struct ApiState {
    data_root: Mutex<PathBuf>,
    data_root_error: Mutex<Option<String>>,
    pub static_dir: Option<PathBuf>,
    /// Serialize sidecar-side mutations; external MCP writers are still
    /// detected by Session's frame file signature check.
    pub mutation_lock: Arc<Mutex<()>>,
    histories: Arc<Mutex<HashMap<String, HistoryState>>>,
    cache: Mutex<CacheState>,
    pub agent_manager: AgentManager,
}

impl ApiState {
    pub fn new(data_root: Option<&str>, static_dir: Option<&str>) -> Self {
        let root_raw = match data_root {
            Some(value) => PathBuf::from(value),
            None => default_data_root(),
        };
        let root = resolve_path(&expand_user(&root_raw));
        let error = prepare_data_root(&root);
        let static_path = static_dir.map(|value| resolve_path(&expand_user(Path::new(value))));
        let mutation_lock = Arc::new(Mutex::new(()));
        let histories = Arc::new(Mutex::new(HashMap::new()));
        let callback_histories = Arc::clone(&histories);
        let history_callback: HistoryCallback = Arc::new(move |root, label, before| {
            if before.is_empty() {
                return;
            }
            let snapshots: Vec<FileSnapshot> = before
                .iter()
                .map(|(path, data)| FileSnapshot {
                    path: path.clone(),
                    existed: data.is_some(),
                    data: data.clone().unwrap_or_default(),
                })
                .collect();
            if let Ok(mut map) = callback_histories.lock() {
                let history = history_for_root(&mut map, root);
                let _ = record_history_entry(history, label, snapshots, None, None);
            }
        });
        let agent_manager = AgentManager::new(&root)
            .with_mutation_lock(Arc::clone(&mutation_lock))
            .with_history_callback(history_callback);
        Self {
            data_root: Mutex::new(root),
            data_root_error: Mutex::new(error),
            static_dir: static_path,
            mutation_lock,
            histories,
            cache: Mutex::new(CacheState::default()),
            agent_manager,
        }
    }

    pub fn data_root(&self) -> PathBuf {
        self.data_root.lock().unwrap().clone()
    }

    pub fn data_root_error(&self) -> Option<String> {
        self.data_root_error.lock().unwrap().clone()
    }

    pub fn set_data_root(&self, value: &str) -> Result<PathBuf, String> {
        let root = resolve_path(&expand_user(Path::new(value)));
        if let Some(problem) = prepare_data_root(&root) {
            return Err(problem);
        }
        let _guard = self.mutation_lock.lock().unwrap();
        if write_data_root_setting(&root).is_err() {
            return Err(format!(
                "无法保存数据目录设置，请检查配置目录权限：{}",
                root.display()
            ));
        }
        self.agent_manager.set_data_root(&root);
        *self.data_root.lock().unwrap() = root.clone();
        *self.data_root_error.lock().unwrap() = None;
        let mut cache = self.cache.lock().unwrap();
        cache.image.clear();
        cache.thumbnail.clear();
        Ok(root)
    }

    pub fn history_summary(&self, root: &Path) -> Value {
        let key = fs::canonicalize(root)
            .unwrap_or_else(|_| root.to_path_buf())
            .to_string_lossy()
            .into_owned();
        let histories = self.histories.lock().unwrap();
        match histories.get(&key) {
            Some(history) => history_state_value(history),
            None => history_state_value(&HistoryState::default()),
        }
    }

    pub fn with_history<T>(&self, root: &Path, f: impl FnOnce(&mut HistoryState) -> T) -> T {
        let mut histories = self.histories.lock().unwrap();
        let history = history_for_root(&mut histories, root);
        f(history)
    }

    pub fn record_history(
        &self,
        root: &Path,
        label: &str,
        before: Vec<FileSnapshot>,
        series: Option<String>,
        frame: Option<String>,
    ) -> ApiResult<bool> {
        self.with_history(root, |history| {
            record_history_entry(history, label, before, series, frame)
        })
    }

    pub fn cache_get(&self, kind: &str, key: &str) -> Option<Vec<u8>> {
        let mut cache = self.cache.lock().unwrap();
        match kind {
            "thumbnail" => cache.thumbnail.get(key),
            "image" => cache.image.get(key),
            _ => None,
        }
    }

    pub fn cache_put(&self, kind: &str, key: &str, value: Vec<u8>) {
        let mut cache = self.cache.lock().unwrap();
        match kind {
            "thumbnail" => cache
                .thumbnail
                .put(key.to_string(), value, THUMBNAIL_CACHE_SIZE),
            "image" => cache.image.put(key.to_string(), value, IMAGE_CACHE_SIZE),
            _ => {}
        }
    }

    pub async fn shutdown(&self) {
        self.agent_manager.shutdown().await;
    }
}

pub fn store_error_message(err: &StoreError) -> String {
    err.to_string()
}
