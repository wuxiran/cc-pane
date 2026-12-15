//! 编排宿主的窄端口（docs/123 S6 第二片）：`LateServices` 里原本直接持有的桌面服务
//! （`BotService`、`AcpChatService`、`NotifyPopupService`、`HeavyCommandRecorder`，都在 src-tauri），
//! 宿主无关的代码只经这里的 trait 用到它们各自的一两个方法。
//!
//! 另有 [`HostExtensions`]：宿主专属、宿主无关代码不碰的东西（桌面的 Bot / Mesh 工具要的
//! `BotService` / `BotMeshService` 解析器）挂在 `AppState` 上的类型表里，由宿主自己取。
use cc_cli_adapters::CcPaneEvent;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// 端口方法返回的 boxed future（对象安全）。
pub type PortFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 派发归属里 Bot 的显示名（桌面实现：`BotService::get(bot_id)` 的 `name`）。
pub trait BotNameLookup: Send + Sync {
    /// Bot 不存在或读取失败 → `None`；空名字的处理归调用方。
    fn bot_name(&self, bot_id: &str) -> Option<String>;
}

impl BotNameLookup for cc_panes_core::services::BotService {
    fn bot_name(&self, bot_id: &str) -> Option<String> {
        cc_panes_core::services::BotService::get(self, bot_id)
            .ok()
            .map(|bot| bot.name)
    }
}

/// 派发归属里 Agent 对话的标题（桌面实现：`AcpChatService::chat_title`）。
pub trait AgentChatTitles: Send + Sync {
    fn chat_title<'a>(&'a self, chat_id: &'a str) -> PortFuture<'a, Option<String>>;
}

impl AgentChatTitles for cc_panes_core::services::AcpChatService {
    fn chat_title<'a>(&'a self, chat_id: &'a str) -> PortFuture<'a, Option<String>> {
        Box::pin(cc_panes_core::services::AcpChatService::chat_title(
            self, chat_id,
        ))
    }
}

/// 通知卡片的「本轮耗时」时钟（桌面实现：`NotifyPopupService`）。状态机 listener 每次跃迁调用。
pub trait TurnClock: Send + Sync {
    fn note_transition(&self, session_id: &str, from_continues_turn: bool, to_busy: bool);
    /// 会话退出：清掉计时与观察项。
    fn forget_session(&self, session_id: &str);
}

/// hook 热路径上的重负载命令台账（桌面实现：`HeavyCommandRecorder`，docs/107 P2b）。
pub trait HookCommandRecorder: Send + Sync {
    /// 微秒级：解析 + 入队，不等存储。
    fn record_hook_event(&self, session_id: &str, event: &CcPaneEvent, payload: &serde_json::Value);
}

/// 宿主专属值的类型表（按 `TypeId` 存，构造后只读，`Clone` 只克隆 `Arc`）。
///
/// 宿主无关代码不读它；桌面把只给桌面工具用的解析器放进来，daemon 宿主可以不放。
/// 取不到（没放）时由取用方按「服务未就绪」处理，与解析器返回 `None` 同口径。
#[derive(Clone, Default)]
pub struct HostExtensions {
    values: Arc<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl HostExtensions {
    pub fn new() -> Self {
        Self::default()
    }

    /// 放入一个值（同类型后放的覆盖先放的）。只在组装期调用。
    pub fn with<T: Any + Send + Sync>(mut self, value: T) -> Self {
        Arc::make_mut(&mut self.values).insert(TypeId::of::<T>(), Arc::new(value));
        self
    }

    pub fn get<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.values
            .get(&TypeId::of::<T>())
            .and_then(|value| value.downcast_ref::<T>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_extensions_are_typed_and_shared_across_clones() {
        #[derive(Debug, PartialEq)]
        struct Marker(&'static str);

        let empty = HostExtensions::new();
        assert!(empty.get::<Marker>().is_none());

        let ext = HostExtensions::new().with(Marker("a")).with(7u32);
        let cloned = ext.clone();
        assert_eq!(cloned.get::<Marker>(), Some(&Marker("a")));
        assert_eq!(cloned.get::<u32>(), Some(&7));
        assert!(cloned.get::<u64>().is_none(), "按确切类型取");
        assert!(std::ptr::eq(
            ext.get::<Marker>().unwrap(),
            cloned.get::<Marker>().unwrap()
        ));

        let replaced = ext.with(Marker("b"));
        assert_eq!(replaced.get::<Marker>(), Some(&Marker("b")));
        assert_eq!(
            cloned.get::<Marker>(),
            Some(&Marker("a")),
            "已克隆出去的不受后来的 with 影响"
        );
    }
}
