//! 调度器派发门禁。
//!
//! 配置事务期间，旧调度器必须先关闭派发，避免提交失败时新任务已产生文件副作用；
//! 已经进入任务体的执行继续运行，不等待它们结束。新调度器在事务成功落地前保持关闭。
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub struct DispatchGate {
    open: AtomicBool,
    in_flight: Mutex<usize>,
}

pub struct DispatchPermit {
    gate: Arc<DispatchGate>,
}

impl Drop for DispatchPermit {
    fn drop(&mut self) {
        let mut count = self
            .gate
            .in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *count = count.saturating_sub(1);
    }
}

impl DispatchGate {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn open(&self) {
        self.open.store(true, Ordering::Release);
    }

    pub fn close(&self) {
        self.open.store(false, Ordering::Release);
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    pub fn in_flight(&self) -> usize {
        *self.in_flight.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 只有门禁打开时才能进入任务体；检查与在途计数在同一临界区完成。
    pub fn begin(self: &Arc<Self>) -> Option<DispatchPermit> {
        let mut count = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if !self.open.load(Ordering::Acquire) {
            return None;
        }
        *count += 1;
        Some(DispatchPermit {
            gate: Arc::clone(self),
        })
    }
}

/// 事务未提交时自动恢复旧调度器派发；提交成功后调用 `commit` 接管。
pub struct GatePause {
    old: Arc<DispatchGate>,
    committed: bool,
}

impl GatePause {
    pub fn new(old: Arc<DispatchGate>) -> Self {
        old.close();
        Self {
            old,
            committed: false,
        }
    }

    pub fn commit(mut self) {
        self.committed = true;
    }

    /// 把仍处于暂停状态的旧门禁交还给配置内核，后续可继续安全重试。
    pub fn into_gate(mut self) -> Arc<DispatchGate> {
        self.committed = true;
        self.old.open();
        Arc::clone(&self.old)
    }
}

impl Drop for GatePause {
    fn drop(&mut self) {
        if !self.committed {
            self.old.open();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_gate_blocks_new_entries_but_existing_permit_continues() {
        let gate = DispatchGate::new();
        assert!(gate.begin().is_none(), "默认关闭");
        gate.open();
        let existing = gate.begin().expect("已打开");
        assert_eq!(gate.in_flight(), 1);
        gate.close();
        assert!(gate.begin().is_none(), "关闭后不能再进入");
        assert_eq!(gate.in_flight(), 1, "已进入的执行继续");
        drop(existing);
        assert_eq!(gate.in_flight(), 0);
    }

    #[test]
    fn failed_transaction_reopens_old_gate() {
        let gate = DispatchGate::new();
        gate.open();
        {
            let _pause = GatePause::new(Arc::clone(&gate));
            assert!(!gate.is_open());
        }
        assert!(gate.is_open());
    }

    #[test]
    fn returning_paused_gate_also_reopens_it() {
        let gate = DispatchGate::new();
        gate.open();
        let pause = GatePause::new(Arc::clone(&gate));
        let restored = pause.into_gate();
        assert!(restored.is_open());
    }
}
