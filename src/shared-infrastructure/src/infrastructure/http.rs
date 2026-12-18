use axum::{Router, http::HeaderMap};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpListener, sync::oneshot, task::JoinSet};

const MAX_CONNECTIONS: usize = 64;
const CONNECTION_LIFETIME: Duration = Duration::from_secs(20);
const EXTENDED_RESPONSE_TIMEOUT: Duration = Duration::from_secs(90);

/// Gives an authenticated operation one bounded extension on its HTTP/1 connection.
#[derive(Clone, Default)]
pub struct ResponseBudget(Arc<tokio::sync::Notify>);

impl ResponseBudget {
    pub fn extend(&self) {
        self.0.notify_one();
    }

    async fn run<F: Future>(&self, response: F) -> Result<F::Output, tokio::time::error::Elapsed> {
        tokio::pin!(response);
        tokio::select! {
            result = tokio::time::timeout(CONNECTION_LIFETIME, &mut response) => result,
            () = self.0.notified() => tokio::time::timeout(EXTENDED_RESPONSE_TIMEOUT, response).await,
        }
    }
}

pub async fn serve(
    listener: TcpListener,
    router: Router,
    service_name: &'static str,
    mut stop: oneshot::Receiver<()>,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = &mut stop => break,
            result = connections.join_next(), if !connections.is_empty() => {
                if let Some(Err(error)) = result {
                    tracing::error!(%error, service_name, "HTTP connection task failed");
                }
            }
            accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                match accepted {
                    Ok((stream, peer)) => {
                        let budget = ResponseBudget::default();
                        let service = TowerToHyperService::new(
                            router.clone().layer(axum::Extension(peer)).layer(axum::Extension(budget.clone()))
                        );
                        connections.spawn(async move {
                            let connection = http1::Builder::new()
                                .timer(TokioTimer::new())
                                .header_read_timeout(Duration::from_secs(5))
                                .max_buf_size(32 * 1024)
                                .serve_connection(TokioIo::new(stream), service);
                            match budget.run(connection).await {
                                Ok(Ok(())) => {}
                                Ok(Err(error)) => tracing::debug!(%peer, %error, service_name, "HTTP connection closed"),
                                Err(_) => tracing::debug!(%peer, service_name, "HTTP connection expired"),
                            }
                        });
                    }
                    Err(error) => {
                        tracing::error!(%error, service_name, "Accept HTTP connection failed");
                        tokio::select! {
                            _ = &mut stop => break,
                            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                        }
                    }
                }
            }
        }
    }
    drop(listener);
    connections.shutdown().await;
}

fn forwarded_client(
    peer: IpAddr,
    headers: &HeaderMap,
    trusted_proxies: &[IpAddr],
) -> Option<IpAddr> {
    if !trusted_proxies.contains(&peer) {
        return None;
    }
    let mut values = headers.get_all("x-forwarded-for").iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() || value.len() > 45 {
        return None;
    }
    value.trim().parse().ok()
}

pub fn record_client_address(peer: SocketAddr, headers: &HeaderMap, trusted_proxies: &[IpAddr]) {
    let forwarded = forwarded_client(peer.ip(), headers, trusted_proxies);
    let span = tracing::Span::current();
    span.record("network.peer.address", peer.ip().to_string());
    span.record("network.peer.port", peer.port());
    span.record("client.address", forwarded.unwrap_or(peer.ip()).to_string());
    if forwarded.is_none() {
        span.record("client.port", peer.port());
    }
}

pub fn set_remote_trace_parent(span: &tracing::Span, headers: &HeaderMap) {
    let mut values = headers.get_all("traceparent").iter();
    let Some(value) = values.next().and_then(|value| value.to_str().ok()) else {
        return;
    };
    if values.next().is_none() {
        super::observability::set_remote_trace_parent(span, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[tokio::test(start_paused = true)]
    async fn one_long_response_may_extend_a_connection_once() {
        let operator = Actor::named("Operator").who_can(ResponseBudget::default());
        let ordinary = operator.asks(Clone::clone);
        assert!(
            ordinary
                .run(tokio::time::sleep(CONNECTION_LIFETIME * 2))
                .await
                .is_err()
        );
        let extended = operator.asks(Clone::clone);
        let result = extended
            .run(async {
                tokio::time::sleep(CONNECTION_LIFETIME / 2).await;
                extended.extend();
                tokio::time::sleep(CONNECTION_LIFETIME).await;
            })
            .await;
        assert!(result.is_ok());
        let repeated = operator.asks(Clone::clone);
        let result = repeated
            .run(async {
                for _ in 0..10 {
                    repeated.extend();
                    tokio::time::sleep(CONNECTION_LIFETIME).await;
                }
            })
            .await;
        assert!(result.is_err());
    }
}
