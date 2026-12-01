//! 每个插件一份最新的状态快照（`state.put` / `state.patch`，给 ADR 075 留的口子）。
//!
//! 这一期只做到：校验只写自己的命名空间、大小上限、按清单 `[state]` 的 Schema 查，存进宿主里每个插件一份最新快照；
//! 插件停了、崩了、出错了、报数据源不可用时清空。**不做**共享状态表、`state.get` 能力、`on.when`、每秒次数上限（ADR 075）。

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::Value;

/// 宿主里每个插件一份最新快照。
#[derive(Default)]
pub struct StateStore {
    snapshots: Mutex<BTreeMap<String, Value>>,
}

impl StateStore {
    /// 某个插件现在的快照（没写过、清空了是 None）。
    pub fn get(&self, plugin: &str) -> Option<Value> {
        self.lock().get(plugin).cloned()
    }

    /// 换成新的一份。
    pub fn set(&self, plugin: &str, value: Value) {
        self.lock().insert(plugin.to_string(), value);
    }

    /// 一把锁里读-改-写：`f` 拿到现在的快照（没有是 None），返回新的一份或者拒绝的原因。和 [`StateStore::clear`] 用同一
    /// 把锁，所以 `f` 里查“这个连接还算不算数”（停了、崩了以后在路上的写入）不会和清空交错：查的时候还算数就写进去，
    /// 之后的清空会把它清掉；查的时候已经不算数就不写。
    pub fn update<E>(
        &self,
        plugin: &str,
        f: impl FnOnce(Option<&Value>) -> Result<Value, E>,
    ) -> Result<(), E> {
        let mut snapshots = self.lock();
        let next = f(snapshots.get(plugin))?;
        snapshots.insert(plugin.to_string(), next);
        Ok(())
    }

    /// 清空（停了、崩了、出错了、数据源不可用）。返回之前有没有。
    pub fn clear(&self, plugin: &str) -> bool {
        self.lock().remove(plugin).is_some()
    }

    /// 全部（按插件 id 排）。
    pub fn all(&self) -> BTreeMap<String, Value> {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Value>> {
        self.snapshots.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn update_reads_merges_and_writes_under_one_lock() {
        let store = StateStore::default();
        store
            .update::<()>("a", |now| {
                assert!(now.is_none());
                Ok(json!({"hp": 1}))
            })
            .unwrap();
        store
            .update::<()>("a", |now| {
                let mut next = now.cloned().unwrap();
                crate::json::merge_patch(&mut next, &json!({"mp": 2}));
                Ok(next)
            })
            .unwrap();
        assert_eq!(store.get("a"), Some(json!({"hp": 1, "mp": 2})));
        // 拒绝的不写
        assert_eq!(store.update("a", |_| Err("作废了")), Err("作废了"));
        assert_eq!(store.get("a"), Some(json!({"hp": 1, "mp": 2})));
        assert!(store.clear("a"));
        assert_eq!(store.get("a"), None);
    }

    /// 停 / 崩以后在路上的写入不能把命名空间写回来：清空以后，查“连接还算不算数”的写一律不进。
    #[test]
    fn writes_from_a_dead_connection_never_come_back() {
        let store = std::sync::Arc::new(StateStore::default());
        let live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let write = |store: &StateStore, live: &std::sync::atomic::AtomicBool, n: i64| {
            store.update("p", |_| {
                if live.load(std::sync::atomic::Ordering::SeqCst) {
                    Ok(json!({ "n": n }))
                } else {
                    Err("stale")
                }
            })
        };
        assert!(write(&store, &live, 1).is_ok());
        // 崩了：先作废连接，再清空
        live.store(false, std::sync::atomic::Ordering::SeqCst);
        store.clear("p");
        // 很多线程一起往里写，一件都进不去
        let handles: Vec<_> = (0..8)
            .map(|n| {
                let (store, live) = (store.clone(), live.clone());
                std::thread::spawn(move || write(&store, &live, n).is_err())
            })
            .collect();
        assert!(handles.into_iter().all(|h| h.join().unwrap()));
        assert_eq!(store.get("p"), None);
    }
}
