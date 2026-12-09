//! Port forwarding for Kotlin: the vault's rules (read-only) and running
//! forwards. Each forward has a connection of its own, so its reconnects
//! never disturb a terminal, and a terminal closing never stops it.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use yutty_ssh::forward::{self, Ended, ForwardKind, ForwardSpec};
use yutty_vault::forwarding::{self, ForwardType, RuleProblem};

use crate::ssh::host_route;
use crate::{Core, FfiError, Prompts, Vault, on_runtime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ForwardingType {
    Local,
    Remote,
    Dynamic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ForwardingProblem {
    UnknownType,
    BadLocalPort,
    MissingRemoteHost,
    BadRemotePort,
    HostMissing,
}

/// A rule as the desktop saved it. `problem` is set when it cannot start.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ForwardingRule {
    pub id: String,
    pub label: String,
    pub kind: Option<ForwardingType>,
    pub local_port: Option<u16>,
    pub bind_address: String,
    pub remote_host: Option<String>,
    pub remote_port: Option<u16>,
    pub host_id: Option<String>,
    pub auto_reconnect: bool,
    pub problem: Option<ForwardingProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ForwardEnd {
    Stopped,
    ConnectionLost,
    Failed { detail: String },
}

#[uniffi::export]
impl Vault {
    /// Port-forwarding rules, in the desktop's order.
    pub fn forwarding_rules(&self) -> Result<Vec<ForwardingRule>, FfiError> {
        Ok(forwarding::rules(&self.snapshot()?).into_iter().map(record).collect())
    }
}

fn record(r: forwarding::Rule) -> ForwardingRule {
    ForwardingRule {
        id: r.id,
        label: r.label,
        kind: r.kind.map(|k| match k {
            ForwardType::Local => ForwardingType::Local,
            ForwardType::Remote => ForwardingType::Remote,
            ForwardType::Dynamic => ForwardingType::Dynamic,
        }),
        local_port: r.local_port,
        bind_address: r.bind_address,
        remote_host: r.remote_host,
        remote_port: r.remote_port,
        host_id: r.host_id,
        auto_reconnect: r.auto_reconnect,
        problem: r.problem.map(|p| match p {
            RuleProblem::UnknownType => ForwardingProblem::UnknownType,
            RuleProblem::BadLocalPort => ForwardingProblem::BadLocalPort,
            RuleProblem::MissingRemoteHost => ForwardingProblem::MissingRemoteHost,
            RuleProblem::BadRemotePort => ForwardingProblem::BadRemotePort,
            RuleProblem::HostMissing => ForwardingProblem::HostMissing,
        }),
    }
}

#[uniffi::export]
impl Core {
    /// Connects to the rule's host (through its jump hosts and proxy) and
    /// starts the rule. `keepalive_*` are the app's defaults; the vault's
    /// settings win.
    pub async fn start_forward(
        &self,
        vault: Arc<Vault>,
        rule_id: String,
        keepalive_secs: u32,
        keepalive_max: u32,
        prompts: Arc<dyn Prompts>,
    ) -> Result<Arc<PortForward>, FfiError> {
        let rule = forwarding::find(&vault.snapshot()?, &rule_id)
            .ok_or_else(|| FfiError::Vault { detail: "this forwarding rule no longer exists".into() })?;
        if let Some(p) = rule.problem {
            return Err(FfiError::Vault { detail: format!("this rule cannot start: {p:?}") });
        }
        let (Some(kind), Some(port), Some(host_id)) = (rule.kind, rule.local_port, rule.host_id) else {
            unreachable!("a rule without a problem is complete");
        };
        let target = || (rule.remote_host.clone().unwrap_or_default(), rule.remote_port.unwrap_or_default());
        let spec = ForwardSpec {
            kind: match kind {
                ForwardType::Local => ForwardKind::Local { host: target().0, port: target().1 },
                ForwardType::Remote => ForwardKind::Remote { host: target().0, port: target().1 },
                ForwardType::Dynamic => ForwardKind::Dynamic,
            },
            bind_address: rule.bind_address,
            port,
        };
        let route = host_route(&vault, &host_id, keepalive_secs, keepalive_max)?;
        let (conn, _) = self.connection(route, prompts).await?;
        let started = on_runtime(async move {
            let r = conn.start_forward(&spec).await;
            if r.is_err() {
                conn.disconnect().await;
            }
            r
        })
        .await
        .map_err(|e| match e {
            forward::ForwardError::Bind(..) | forward::ForwardError::RemoteRefused(_) => {
                FfiError::Remote { detail: e.to_string() }
            }
            forward::ForwardError::Ssh(e) => FfiError::Protocol { detail: e.to_string() },
        })?;
        Ok(Arc::new(PortForward { inner: Arc::new(started) }))
    }
}

/// A running forward.
#[derive(uniffi::Object)]
pub struct PortForward {
    inner: Arc<forward::Forward>,
}

#[uniffi::export]
impl PortForward {
    /// The port listened on.
    pub fn port(&self) -> u16 {
        self.inner.port()
    }

    pub fn active_connections(&self) -> u32 {
        self.inner.stats().active.load(Ordering::Relaxed) as u32
    }

    pub fn total_connections(&self) -> u64 {
        self.inner.stats().total.load(Ordering::Relaxed)
    }

    /// Resolves when the forward stops, with the reason.
    pub async fn ended(&self) -> ForwardEnd {
        match self.inner.ended().await {
            Ended::Stopped => ForwardEnd::Stopped,
            Ended::ConnectionLost => ForwardEnd::ConnectionLost,
            Ended::Failed(detail) => ForwardEnd::Failed { detail },
        }
    }

    /// Closes the listener and the connection.
    pub async fn stop(&self) {
        let f = self.inner.clone();
        on_runtime(async move { f.stop().await }).await;
    }
}
