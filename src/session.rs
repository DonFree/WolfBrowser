use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SessionData {
    pub active_index: usize,
    pub tabs: Vec<SavedTab>,
}

/// SPEC §4.3: セッションの非同期保存ワーカー（UIスレッドをブロックしない）
pub struct SessionSaver {
    tx: Sender<Arc<SessionData>>,
    worker: Option<std::thread::JoinHandle<bool>>,
    path: PathBuf,
    /// M5: 直前に送った内容と同一（非固定タブのみ変化時）なら送信・ディスクI/Oを完全スキップ
    last_sent: Option<Arc<SessionData>>,
}

impl SessionSaver {
    pub fn spawn(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<Arc<SessionData>>();
        let worker_path = path.clone();
        let worker = std::thread::Builder::new()
            .name("wolfb-session".to_string())
            .spawn(move || {
                let mut saved = false;
                while let Ok(mut latest) = rx.recv() {
                    // 短時間に連続更新された場合は最新状態にまとめる
                    while let Ok(newer) = rx.try_recv() {
                        latest = newer;
                    }
                    saved = write_session_atomic(&worker_path, &latest);
                }
                saved
            })
            .ok();
        Self {
            tx,
            path,
            worker,
            last_sent: None,
        }
    }

    pub fn last_sent(&self) -> Option<&SessionData> {
        self.last_sent.as_deref()
    }

    pub fn save_async(&mut self, data: SessionData) {
        let data = Arc::new(data);
        if self.tx.send(data.clone()).is_ok() {
            self.last_sent = Some(data);
        }
    }

    pub fn finish(self, data: &SessionData) {
        // 送信済みでも書き込み途中の場合がある。古い保存が完了してから最終状態を確定。
        drop(self.tx);
        let saved = self.worker.and_then(|w| w.join().ok()).unwrap_or(false);
        if !saved || self.last_sent.as_deref() != Some(data) {
            write_session_atomic(&self.path, data);
        }
    }
}

pub fn load_session_fast(path: &PathBuf) -> Option<SessionData> {
    let text = std::fs::read_to_string(path).ok()?;
    let data: SessionData = serde_json::from_str(&text).ok()?;
    if data.tabs.is_empty() {
        return None;
    }
    Some(data)
}

pub fn save_session_sync(path: &PathBuf, data: &SessionData) {
    write_session_atomic(path, data);
}

fn write_session_atomic(path: &PathBuf, data: &SessionData) -> bool {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(json) = serde_json::to_string(data) else {
        return false;
    };
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, json).is_ok() && std::fs::rename(&tmp, path).is_ok()
}

#[cfg(test)]
#[test]
fn shutdown_persists_the_latest_snapshot() {
    let path = std::env::temp_dir().join(format!("wolfb-{}-session.json", std::process::id()));
    for same in [true, false] {
        let mut saver = SessionSaver::spawn(path.clone());
        let mut data = SessionData::default();
        data.tabs.push(SavedTab { url: "a".into(), title: String::new(), pinned: true });
        for i in 0..40 {
            data.tabs[0].title = i.to_string();
            saver.save_async(data.clone());
        }
        if !same {
            data.tabs[0].url = "b".into();
        }
        saver.finish(&data);
        assert_eq!(load_session_fast(&path), Some(data));
    }
    std::fs::remove_file(path).unwrap();
}
