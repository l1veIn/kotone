//! 插件在地基共享状态表里的那一份（ADR 075 第 2 期）：桥的 `state.put` / `state.patch`、观察项拉回的结果，都写进
//! [`kotone_core::state::StateStore`] 里这个插件的命名空间 `<插件 id>`，和 `state.get` 读的是同一张表。
//!
//! - **表是外面给的**（[`super::HostConfig::state`]）：外壳给进程里那一张（`kotone_core::state::global()`），测试各建各的。
//!   这个模块在 `host` 特性里，默认特性照旧不依赖 kotone-core（`tests/boundaries.rs`）。
//! - **拥有者只从连接拿**（[`owner`]）：写的身份是这条连接登记的那个插件；插件在参数里写的 `namespace` 只拿来比对（不是自己
//!   的就拒），改不了身份。宿主替插件写观察项结果时也用那个插件的身份。
//! - **登记的 Schema**（[`namespace_schema`]）：清单 `[state]` 的 Schema（字段含义、单位），加上宿主按 `[[watches]]` 生成的
//!   `watches` 子树（每个观察项的事件一个键）。插件登记时注册进表（[`register`]，`state.schema` 查得到；只有观察项、没有
//!   `[state]` 的也注册），拿掉时注销（[`unregister`]）；同一个 id 换一份清单（升级）就是拿掉再登记。
//! - **`watches` 是宿主的**（[`WATCHES`]）：插件经桥写的不能带这个键（拒绝），查插件写的 Schema 时不算它；插件 `put` 整份换掉
//!   时宿主把表里现有的 `watches` 留着。
//! - **清空**：插件停了、崩了、出错了、报数据源不可用时宿主马上清空它的命名空间（`StateStore::clear`，订阅方立刻收到“已清空”
//!   一帧）。停 / 崩以后在路上的写不会写回来：写的时候在表的锁里查“这条连接还算不算数”（`StateStore::update`）。
//! - **写入频率**（[`Writes`]，做法在 `crate::state_writes`，和假宿主共用）：每个插件每秒最多直接写
//!   [`crate::bridge::STATE_WRITES_PER_SECOND`] 次；超了照样回 ok、只留最新一帧（尾沿合并），窗口到点时由一个按需的定时任务
//!   写进去（没有常驻线程）；停 / 崩 / 拿掉 / 报数据源不可用时丢掉待写的那份。只算插件经桥写的，观察项不算。

use std::sync::{Mutex, MutexGuard};

use kotone_core::state::{NamespaceSchema, Owner, StateError, StateStore};
use serde_json::{json, Map, Value};

use crate::bridge::ErrorKind;
use crate::state_writes::Coalescer;
use crate::{Compare, Manifest};

/// 观察项结果在命名空间里的键（宿主写的；插件不能写）。
pub(crate) const WATCHES: &str = super::watch::STATE_KEY;

/// 写这个插件命名空间的身份（只看连接登记的插件 id）。
pub(crate) fn owner(id: &str) -> Owner {
    Owner::plugin(id)
}

/// 这个插件命名空间登记的 Schema：清单 `[state]` 的（没有就是一个空的 object），有观察项时加上 `watches` 子树——每个观察项
/// 的事件全名一个键，值是那个观察项最近一次查工具拿回来的整份结果（说明写事件的 label 和查的哪个工具；`changed` 的再列上
/// 事件 Schema 里登记过的字段，去掉 `from` / `to`：这些字段是从结果顶层抄进事件的）。清单里自己写了 `watches` 的被这一份
/// 盖掉（那个键是宿主的）。`[state]` 和观察项都没有的是 None（不注册）。
pub(crate) fn namespace_schema(manifest: &Manifest) -> Option<Value> {
    if manifest.state.is_none() && manifest.watches.is_empty() {
        return None;
    }
    let mut schema = manifest
        .state
        .as_ref()
        .map_or_else(|| json!({"type": "object"}), |s| s.schema.clone());
    if manifest.watches.is_empty() {
        return Some(schema);
    }
    let mut events = Map::new();
    for watch in &manifest.watches {
        let event = manifest.event(&watch.event);
        let label = event.map_or(watch.event.as_str(), |e| e.label.as_str());
        let mut sub = json!({
            "type": "object",
            "description": format!(
                "{label}：观察项最近一次查 {} 拿回来的整份结果（Kotone 写的；变了时发事件 {}）",
                watch.tool, watch.event
            ),
        });
        if watch.compare == Compare::Changed {
            if let Some(props) = event
                .and_then(|e| e.schema.get("properties"))
                .and_then(Value::as_object)
            {
                let props: Map<String, Value> = props
                    .iter()
                    .filter(|(k, _)| *k != "from" && *k != "to")
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if !props.is_empty() {
                    sub["properties"] = Value::Object(props);
                }
            }
        }
        events.insert(watch.event.clone(), sub);
    }
    let watches = json!({
        "type": "object",
        "description": "观察项的结果（Kotone 替插件查、替插件写；键是事件全名，带点，读的时候写 watches[\"事件全名\"]）",
        "properties": events,
    });
    if let Some(object) = schema.as_object_mut() {
        let properties = object
            .entry("properties")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(properties) = properties.as_object_mut() {
            properties.insert(WATCHES.to_string(), watches);
        }
    }
    Some(schema)
}

/// 把这个插件的 Schema（[`namespace_schema`]）注册进表（`[state]` 和观察项都没有的什么都不做）。再注册一次换成新的。
pub(crate) fn register(store: &StateStore, manifest: &Manifest) -> Result<(), String> {
    let Some(schema) = namespace_schema(manifest) else {
        return Ok(());
    };
    store
        .register_schema(NamespaceSchema::new(
            manifest.id.clone(),
            owner(&manifest.id),
            manifest.name.clone(),
            schema,
        ))
        .map_err(|e| e.to_string())
}

/// 表里现在的那份去掉 `watches`：插件 `patch` 合并的底（插件写的那一半）。
pub(crate) fn plugin_part(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.remove(WATCHES);
    }
    value
}

/// 插件拿掉了：注销它的 Schema、清空它的命名空间。
pub(crate) fn unregister(store: &StateStore, id: &str) {
    store.unregister_schema(id);
    store.clear(id);
}

/// 表拒了的原因 → 桥的错误种类。
pub(crate) fn bridge_kind(error: &StateError) -> ErrorKind {
    match error {
        StateError::NotYours { .. } => ErrorKind::NotYours,
        StateError::TooLarge { .. } => ErrorKind::TooLarge,
        StateError::BadNamespace(_) | StateError::NotObject | StateError::BadPath(_) => {
            ErrorKind::InvalidParams
        }
    }
}

/// 一个插件写状态的窗口和待写槽（`crate::state_writes::Coalescer`）。写表时也拿着这把锁：同一个插件的写按先后进表。
#[derive(Default)]
pub(crate) struct Writes(Mutex<Coalescer>);

impl Writes {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Coalescer> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::state::{ChangeKind, UpdateError};
    use serde_json::{json, Value};

    /// 读-合并-写在表的一把锁里；拒绝的不写（原来在宿主自己那一份快照上的测试，ADR 075 第 2 期挪到地基那张表上）。
    #[test]
    fn update_reads_merges_and_writes_under_one_lock() {
        let store = StateStore::new();
        let me = owner("a");
        store
            .update::<()>(&me, "a", |now| {
                assert!(now.is_none());
                Ok(json!({"hp": 1}))
            })
            .unwrap();
        store
            .update::<()>(&me, "a", |now| {
                let mut next = now.cloned().unwrap();
                crate::json::merge_patch(&mut next, &json!({"mp": 2}));
                Ok(next)
            })
            .unwrap();
        assert_eq!(
            store.get("a", None).unwrap(),
            Some(json!({"hp": 1, "mp": 2}))
        );
        // 拒绝的不写
        assert_eq!(
            store.update(&me, "a", |_| Err("作废了")),
            Err(UpdateError::Rejected("作废了"))
        );
        assert_eq!(
            store.get("a", None).unwrap(),
            Some(json!({"hp": 1, "mp": 2}))
        );
        assert!(store.clear("a"));
        assert_eq!(store.get("a", None).unwrap(), None);
    }

    /// 停 / 崩以后在路上的写入不能把命名空间写回来：清空以后，查“连接还算不算数”的写一律不进。
    #[test]
    fn writes_from_a_dead_connection_never_come_back() {
        let store = StateStore::new();
        let live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let write = |store: &StateStore, live: &std::sync::atomic::AtomicBool, n: i64| {
            store.update(&owner("p"), "p", |_| {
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
        assert_eq!(store.get("p", None).unwrap(), None);
    }

    /// 身份只看连接：插件 `a` 的身份写不了 `b`、`kotone`。
    #[test]
    fn a_plugin_writes_only_its_own_namespace() {
        let store = StateStore::new();
        for namespace in ["b", kotone_core::state::KOTONE] {
            let error = store
                .put(&owner("a"), namespace, json!({"hp": 1}))
                .unwrap_err();
            assert_eq!(bridge_kind(&error), ErrorKind::NotYours, "{namespace}");
        }
        assert!(store.put(&owner("a"), "a", json!({"hp": 1})).is_ok());
    }

    /// 清单 `[state]` 注册进表、能查字段说明；注销以后查不到、命名空间清空（订阅方收到“已清空”）。
    #[test]
    fn the_manifest_schema_is_registered_and_unregistered() {
        let manifest = Manifest::from_toml(
            r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "farm"
name = "农场"
version = "0.1.0"

[state]
schema = { type = "object", properties = { gold = { type = "integer", description = "身上的金币（枚）" } } }
"#,
        )
        .unwrap();
        let store = StateStore::new();
        register(&store, &manifest).unwrap();
        let schema = store.schema("farm").expect("注册进去了");
        assert_eq!(schema.owner, owner("farm"));
        assert_eq!(schema.label, "农场");
        assert_eq!(schema.fields()[0].path, "gold");
        assert_eq!(
            schema.fields()[0].description.as_deref(),
            Some("身上的金币（枚）")
        );
        store
            .put(&owner("farm"), "farm", json!({"gold": 3}))
            .unwrap();
        let sub = store.subscribe("test", &["farm"], 4);
        unregister(&store, "farm");
        assert!(store.schema("farm").is_none());
        assert_eq!(store.get("farm", None).unwrap(), None::<Value>);
        assert_eq!(sub.try_recv().unwrap().kind, ChangeKind::Cleared);
        // 没有 [state] 的：不注册
        let mut bare = manifest.clone();
        bare.state = None;
        register(&store, &bare).unwrap();
        assert!(store.schema("farm").is_none());
    }

    /// 只有观察项、没有 `[state]` 的也注册；`watches` 子树每个观察项的事件一个键（带点的全名），`changed` 的列上事件登记的
    /// 字段（去掉 from / to）；字段表里带点的键写成方括号（和 `state.get` 的路径同一种写法）。清单里自己写的 `watches` 被盖掉。
    #[test]
    fn watches_get_a_schema_subtree_even_without_state() {
        let text = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "farm"
name = "农场"
version = "0.1.0"

[[tools]]
name = "farm.status"
description = "现在的状态"
effect = "read"
visible_to = ["automation"]

[[events]]
name = "farm.ripe"
label = "熟了"
schema = { type = "object", properties = { from = { description = "之前" }, to = { description = "现在" }, plot = { type = "integer", description = "哪块地" } } }

[[watches]]
event = "farm.ripe"
tool = "farm.status"
compare = "changed"
field = "status"
"#;
        let manifest = Manifest::from_toml(text).unwrap();
        assert!(manifest.state.is_none());
        let store = StateStore::new();
        register(&store, &manifest).unwrap();
        let schema = store.schema("farm").expect("只有观察项也注册");
        let ripe = &schema.schema["properties"]["watches"]["properties"]["farm.ripe"];
        assert!(
            ripe["description"].as_str().unwrap().contains("熟了"),
            "{ripe}"
        );
        assert_eq!(ripe["properties"]["plot"]["description"], "哪块地");
        assert!(ripe["properties"].get("from").is_none());
        let paths: Vec<String> = schema.fields().into_iter().map(|f| f.path).collect();
        assert!(
            paths.contains(&r#"watches["farm.ripe"].plot"#.to_string()),
            "{paths:?}"
        );

        // 有 [state] 的：合进去，清单里自己写的 watches 被盖掉
        let with_state = format!(
            "{text}\n[state]\nschema = {{ type = \"object\", properties = {{ gold = {{ type = \"integer\", description = \"金币\" }}, watches = {{ type = \"string\" }} }} }}\n"
        );
        let manifest = Manifest::from_toml(&with_state).unwrap();
        let schema = namespace_schema(&manifest).unwrap();
        assert_eq!(schema["properties"]["gold"]["description"], "金币");
        assert_eq!(schema["properties"]["watches"]["type"], "object");
        assert!(schema["properties"]["watches"]["properties"]
            .get("farm.ripe")
            .is_some());
    }
}
