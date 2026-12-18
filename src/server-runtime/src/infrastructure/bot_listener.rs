use std::{
    net::{SocketAddrV4, TcpListener},
    time::Duration,
};

use anyhow::{Context, Result};
use tokio::{runtime::Builder, sync::watch, task::JoinHandle};
use wot_player_sessions::contract::BotConnectors;

pub(crate) struct BotListener(TcpListener);

impl BotListener {
    pub(crate) fn bind(address: SocketAddrV4) -> Result<Self> {
        let listener = TcpListener::bind(address)
            .with_context(|| format!("Bind bot gRPC listener at {address}"))?;
        listener.set_nonblocking(true)?;
        Ok(Self(listener))
    }

    pub(crate) fn start(
        self,
        connectors: BotConnectors,
        mut shutdown: watch::Receiver<bool>,
    ) -> JoinHandle<Result<()>> {
        tokio::task::spawn_blocking(wot_platform::observability::in_current_span(move || {
            let address = self.0.local_addr()?;
            let runtime = Builder::new_current_thread()
                .enable_all()
                .build()
                .context("Create bot gRPC runtime")?;
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(self.0)?;
                tracing::info!(%address, "Bot gRPC listener started");
                let server = connectors.serve(listener, shutdown.clone());
                tokio::pin!(server);
                tokio::select! {
                    result = &mut server => result.context("Run bot gRPC listener"),
                    _ = shutdown.wait_for(|stop| *stop) => {
                        match tokio::time::timeout(Duration::from_secs(3), server).await {
                            Ok(result) => result.context("Stop bot gRPC listener"),
                            Err(_) => {
                                tracing::warn!("Bot gRPC listener shutdown deadline reached");
                                Ok(())
                            }
                        }
                    }
                }
            })
        }))
    }
}
