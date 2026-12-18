use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use rsa::{RsaPublicKey, pkcs1::DecodeRsaPublicKey};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Request,
    transport::{Certificate, ClientTlsConfig, Endpoint, Identity},
};
use tracing::{Instrument, Span};
use wot_bot_protocol::{
    ClientMessage, Connect, Register, bot_connector_client::BotConnectorClient, client_message,
    server_message::Message,
};
use wot_client::Login;
use wot_telemetry::traceparent;

use crate::application::Metrics;

fn pem_file(name: &str) -> Result<Vec<u8>> {
    let path = std::env::var_os(name).with_context(|| format!("Set {name} for HTTPS"))?;
    std::fs::read(path).with_context(|| format!("Read {name}"))
}

fn channel_endpoint(address: String) -> Result<Endpoint> {
    let endpoint = Endpoint::from_shared(address)?.connect_timeout(Duration::from_secs(10));
    let uri = endpoint.uri();
    match uri.scheme_str() {
        Some("https") => {
            let client =
                Identity::from_pem(pem_file("WOT_BOT_TLS_CERT")?, pem_file("WOT_BOT_TLS_KEY")?);
            let tls = ClientTlsConfig::new()
                .ca_certificate(Certificate::from_pem(pem_file("WOT_BOT_TLS_CA")?))
                .identity(client);
            Ok(endpoint.tls_config(tls)?)
        }
        Some("http") => {
            let host = uri.host().context("Missing connector server host")?;
            ensure!(
                host.trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback()),
                "Remote bot orchestration requires HTTPS with mutual TLS"
            );
            Ok(endpoint)
        }
        _ => anyhow::bail!("Expected an HTTP or HTTPS connector endpoint"),
    }
}

pub(super) fn login(connect: Connect) -> Result<Login> {
    let address: SocketAddr = connect.login_address.parse()?;
    let public_key = if connect.public_key_der.is_empty() {
        ensure!(
            address.ip().is_loopback(),
            "Remote LoginApp requires a public key"
        );
        None
    } else {
        Some(Arc::new(RsaPublicKey::from_pkcs1_der(
            &connect.public_key_der,
        )?))
    };
    Ok(Login {
        address,
        username: connect.username,
        password: connect.password,
        public_key,
    })
}

pub(super) async fn register(
    endpoint: String,
    name: String,
    metrics: &Metrics,
) -> Result<(
    tonic::Streaming<wot_bot_protocol::ServerMessage>,
    mpsc::Sender<ClientMessage>,
)> {
    let span = tracing::info_span!(
        "bot.register",
        ddd.bounded_context.name = "bot_controller",
        otel.kind = "client",
        input.bot.display_name_bytes = name.len(),
        output.bot.connector_id = tracing::field::Empty,
        output.reason = tracing::field::Empty,
        output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    );
    let mut reason = "connect_failed";
    let result = async {
        let mut client = BotConnectorClient::new(channel_endpoint(endpoint)?.connect().await?)
            .max_decoding_message_size(8 * 1024);
        reason = "registration_setup_failed";
        let (outbound, receiver) = mpsc::channel(128);
        outbound.try_send(ClientMessage {
            message: Some(client_message::Message::Register(Register {
                display_name: name,
            })),
        })?;
        let mut request = Request::new(ReceiverStream::new(receiver));
        if let Some(parent) = traceparent(&span) {
            request
                .metadata_mut()
                .insert("traceparent", parent.parse()?);
        }
        let mut input = client
            .open(request)
            .await
            .inspect_err(|error| reason = grpc_reason(error.code()))?
            .into_inner();
        let reply = input
            .message()
            .await
            .inspect_err(|error| reason = grpc_reason(error.code()))?
            .and_then(|message| message.message);
        reason = "missing_registration_ack";
        let Some(Message::Registered(registration)) = reply else {
            anyhow::bail!("Bot stream closed without a registration acknowledgement");
        };
        reason = "invalid_connector_id";
        if registration.session_id.len() != 32
            || !registration
                .session_id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            anyhow::bail!("Server returned an invalid connector ID");
        }
        span.record("output.bot.connector_id", registration.session_id.as_str());
        tracing::info!(connector = %registration.session_id, "Registered QuickyBaby");
        Ok((input, outbound))
    }
    .instrument(span.clone())
    .await;
    if result.is_ok() {
        span.record("output.outcome", "registered");
        metrics.registration("registered");
    } else {
        span.record("output.reason", reason);
        failed(&span, "failed");
        metrics.registration("failed");
        metrics.connection(0, reason);
    }
    result
}

pub(super) struct Connection<'a> {
    pub(super) metrics: &'a Metrics,
    pub(super) reason: &'static str,
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        self.metrics.connection(-1, self.reason);
        let span = tracing::info_span!(
            "bot.connection.closed",
            ddd.bounded_context.name = "bot_controller",
            output.reason = self.reason,
            output.outcome = tracing::field::Empty,
            otel.status_code = tracing::field::Empty,
        );
        if self.reason == "shutdown" {
            span.record("output.outcome", "shutdown");
        } else {
            failed(&span, "disconnected");
        }
    }
}

pub(super) fn grpc_reason(code: tonic::Code) -> &'static str {
    use tonic::Code;
    match code {
        Code::Cancelled => "grpc_cancelled",
        Code::DeadlineExceeded => "grpc_deadline_exceeded",
        Code::InvalidArgument => "grpc_invalid_argument",
        Code::PermissionDenied => "grpc_permission_denied",
        Code::Unauthenticated => "grpc_unauthenticated",
        Code::ResourceExhausted => "grpc_resource_exhausted",
        Code::Unavailable => "grpc_unavailable",
        Code::Internal => "grpc_internal",
        Code::Unknown => "grpc_unknown",
        _ => "grpc_other",
    }
}

pub(super) fn failed(span: &Span, outcome: &'static str) {
    span.record("output.outcome", outcome);
    span.record("otel.status_code", "ERROR");
    span.in_scope(|| tracing::error!(outcome, "Bot connector operation failed"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn only_literal_loopback_can_receive_assignments_over_plaintext() {
        let operator = Actor::named("Operator").who_can(channel_endpoint);
        for endpoint in ["http://127.0.0.1:20018", "http://[::1]:20018"] {
            assert!(operator.reads(endpoint.into()).is_ok());
        }
        for endpoint in [
            "http://192.0.2.1:20018",
            "http://controller:20018",
            "http://127.0.0.1.example.org",
        ] {
            assert!(operator.reads(endpoint.into()).is_err());
        }
    }

    #[test]
    fn rejects_invalid_credential_envelope_instead_of_falling_back_to_plaintext() {
        let connector = Actor::named("Connector").who_can(login);
        assert!(
            connector
                .reads(Connect {
                    login_address: "192.0.2.1:20016".into(),
                    ..Default::default()
                })
                .is_err()
        );
        assert!(
            connector
                .reads(Connect {
                    login_address: "127.0.0.1:20016".into(),
                    public_key_der: vec![0, 1, 2],
                    ..Default::default()
                })
                .is_err()
        );
    }
}
