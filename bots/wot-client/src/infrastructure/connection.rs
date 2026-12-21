use crate::Login;
use anyhow::{Context, Result, bail, ensure};
use blowfish::{Blowfish, cipher::KeyInit};
use rsa::rand_core::{OsRng, RngCore};
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, time::timeout};
use tracing::{Span, field::Empty};
use wot_mercury::mercury::{
    app::{
        base::element as base,
        login::element::{LoginRequest, LoginResponse},
    },
    net::{
        bundle::{Bundle, NextElementReader},
        packet::{PACKET_CAP, PACKET_HEADER_LEN, Packet, PacketConfig},
        proto::Protocol,
        seq::Seq,
        socket::{decrypt_packet, encrypt_packet},
    },
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(1200);

pub(crate) struct Connection {
    socket: UdpSocket,
    address: SocketAddr,
    cipher: Blowfish,
    protocol: Protocol,
    session: u32,
    unreliable: Option<Seq>,
    sent: Instant,
}

async fn read_packet(socket: &UdpSocket, cipher: Option<&Blowfish>) -> Result<Packet> {
    let mut buffer = [0; PACKET_CAP + 1];
    let len = socket.recv(&mut buffer).await?;
    ensure!(
        (PACKET_HEADER_LEN..=PACKET_CAP).contains(&len),
        "Invalid UDP packet size"
    );
    let mut packet = Packet::new();
    packet
        .buf_mut()
        .get_mut(..len)
        .context("Mercury packet capacity")?
        .copy_from_slice(buffer.get(..len).context("UDP packet capacity")?);
    packet.set_len(len);
    match cipher {
        Some(key) => decrypt_packet(packet, key)
            .map_err(|_| anyhow::anyhow!("Invalid encrypted Mercury datagram")),
        None => Ok(packet),
    }
}

struct Handshake {
    span: Span,
    attempts: u8,
    outcome: Option<&'static str>,
}

impl Drop for Handshake {
    fn drop(&mut self) {
        self.span.record("output.attempts", self.attempts);
        self.span
            .record("output.outcome", self.outcome.unwrap_or("cancelled"));
    }
}

impl Handshake {
    #[tracing::instrument(name = "client.handshake", skip_all, fields(
        ddd.bounded_context.name = "bot_controller", input.stage = stage,
        server.address = %address.ip(), server.port = address.port(),
        output.attempts = Empty, output.response_code = Empty,
        output.outcome = Empty, otel.status_code = Empty,
    ))]
    async fn run<T>(
        stage: &'static str,
        address: SocketAddr,
        exchange: impl AsyncFnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let mut handshake = Self {
            span: Span::current(),
            attempts: 0,
            outcome: None,
        };
        let result = exchange(&mut handshake).await;
        if result.is_ok() {
            handshake.outcome = Some("accepted");
        } else {
            let outcome = *handshake.outcome.get_or_insert("failed");
            handshake.span.record("otel.status_code", "ERROR");
            tracing::error!(stage, outcome, "Mercury handshake failed");
        }
        result
    }

    async fn request(
        &mut self,
        socket: &UdpSocket,
        address: SocketAddr,
        mut request: Bundle,
        cipher: Option<&Blowfish>,
    ) -> Result<Bundle> {
        let mut protocol = Protocol::new();
        protocol.off_channel(address).prepare(&mut request, false);
        for attempt in 1..=5 {
            self.attempts = attempt;
            for packet in request.iter() {
                socket.send(packet.slice()).await?;
            }
            let reply = timeout(HANDSHAKE_TIMEOUT, async {
                loop {
                    let packet = read_packet(socket, cipher).await?;
                    if let Ok(mut channel) = protocol.accept(packet, address)
                        && let Some(bundle) = channel.next_bundle()
                        && matches!(
                            bundle.element_reader().next_element(),
                            Some(NextElementReader::Reply(_))
                        )
                    {
                        return Ok::<_, anyhow::Error>(bundle);
                    }
                }
            })
            .await;
            if let Ok(reply) = reply {
                let response = reply?;
                self.outcome = Some("invalid_reply");
                return Ok(response);
            }
        }
        self.outcome = Some("timeout");
        bail!("Timed out waiting for Mercury handshake")
    }
}

impl Connection {
    pub(crate) async fn login(login: Login) -> Result<Self> {
        let (socket, cipher, success) =
            Handshake::run("login_app", login.address, async move |handshake| {
                let socket = UdpSocket::bind("0.0.0.0:0").await?;
                socket.connect(login.address).await?;
                let mut key = vec![0; 56];
                OsRng
                    .try_fill_bytes(&mut key)
                    .context("Generate session key")?;
                let cipher = Blowfish::new_from_slice(&key)
                    .map_err(|_| anyhow::anyhow!("Invalid session key"))?;
                let request = LoginRequest {
                    username: serde_json::json!({
                        "login": login.username,
                        "auth_method": "basic",
                        "auth_realm": "EU",
                        "temporary": "1",
                        "publication": "0"
                    })
                    .to_string(),
                    password: login.password,
                    context: r#"{"lang_id":"en"}"#.into(),
                    blowfish_key: key,
                    ..Default::default()
                };
                let mut bundle = Bundle::new();
                if let Some(public) = login.public_key {
                    bundle
                        .element_writer()
                        .write_request(request, 1, public.as_ref())?;
                } else {
                    bundle.element_writer().write_simple_request(request, 1)?;
                }
                let response = handshake
                    .request(&socket, login.address, bundle, None)
                    .await?;
                let mut reader = response.element_reader();
                let Some(NextElementReader::Reply(reply)) = reader.next_element() else {
                    bail!("Missing LoginApp reply")
                };
                ensure!(reply.request_id() == 1, "Invalid LoginApp request ID");
                let success = match reply.read::<LoginResponse, _>(&cipher)? {
                    LoginResponse::Success(success) => {
                        handshake.span.record("output.response_code", 1_u8);
                        success
                    }
                    LoginResponse::Error(code, _) => {
                        handshake.span.record("output.response_code", code as u8);
                        handshake.outcome = Some("rejected");
                        bail!("LoginApp refused admission ({code:?})")
                    }
                    LoginResponse::Unknown(code) => {
                        handshake.span.record("output.response_code", code);
                        bail!("Unknown LoginApp reply")
                    }
                };
                Ok((socket, cipher, success))
            })
            .await?;
        let address = SocketAddr::V4(success.addr.addr);
        let session = Handshake::run("base_app", address, async |handshake| {
            socket.connect(address).await?;
            let mut bundle = Bundle::new();
            bundle.element_writer().write_simple_request(
                base::LoginKey {
                    login_key: success.login_key,
                    attempt_num: 0,
                    unk: 0,
                },
                2,
            )?;
            let response = handshake
                .request(&socket, address, bundle, Some(&cipher))
                .await?;
            let mut reader = response.element_reader();
            let Some(NextElementReader::Reply(reply)) = reader.next_element() else {
                bail!("Missing BaseApp reply")
            };
            ensure!(reply.request_id() == 2, "Invalid BaseApp request ID");
            Ok(reply.read_simple::<base::SessionKey>()?.session_key)
        })
        .await?;
        let mut connection = Self {
            socket,
            address,
            cipher,
            protocol: Protocol::new(),
            session,
            unreliable: None,
            sent: Instant::now(),
        };
        let mut enable = connection.authenticated()?;
        enable
            .element_writer()
            .write_simple(base::EnableEntities {})?;
        connection.send(enable, true).await?;
        Ok(connection)
    }

    pub(crate) fn authenticated(&self) -> Result<Bundle> {
        let mut bundle = Bundle::new();
        bundle.element_writer().write_simple(base::SessionKey {
            session_key: self.session,
        })?;
        Ok(bundle)
    }

    async fn transmit(&mut self, packet: &Packet) -> Result<()> {
        let encrypted = encrypt_packet(packet, &self.cipher)?;
        self.socket.send(encrypted.slice()).await?;
        self.sent = Instant::now();
        Ok(())
    }

    pub(crate) async fn send(&mut self, mut bundle: Bundle, reliable: bool) -> Result<()> {
        ensure!(
            !reliable || self.protocol.can_queue_reliable(self.address, bundle.len()),
            "Client reliable queue full"
        );
        self.protocol
            .channel(self.address, None)
            .prepare(&mut bundle, reliable);
        for packet in bundle.iter() {
            self.transmit(packet).await?;
        }
        Ok(())
    }

    pub(crate) async fn maintain(&mut self) -> Result<()> {
        self.protocol.maintenance(Instant::now());
        for (_, packet) in self
            .protocol
            .take_resends(Duration::from_millis(300), Duration::from_secs(10))
        {
            self.transmit(&packet).await?;
        }
        if self.sent.elapsed() >= Duration::from_secs(1) {
            let mut heartbeat = self.authenticated()?;
            heartbeat
                .element_writer()
                .write_simple(base::ClientToServerHeartbeat)?;
            self.send(heartbeat, false).await?;
        }
        Ok(())
    }

    pub(crate) async fn disconnect(&mut self) -> Result<()> {
        let mut request = self.authenticated()?;
        request
            .element_writer()
            .write_simple(base::DisconnectClient { reason: 0 })?;
        self.send(request, true).await
    }

    pub(crate) async fn read(&self) -> Result<Packet> {
        read_packet(&self.socket, Some(&self.cipher)).await
    }

    pub(crate) async fn accept(&mut self, packet: Packet) -> Result<Vec<Bundle>> {
        let mut config = PacketConfig::new();
        packet
            .read_config(&mut config)
            .map_err(|_| anyhow::anyhow!("Invalid Mercury packet config"))?;
        if config.on_channel() && !config.reliable() {
            let sequence = config.sequence_num();
            if !config.has_sequence_num()
                || self
                    .unreliable
                    .is_some_and(|last| !sequence.wrapping_cmp(last).is_gt())
            {
                return Ok(Vec::new());
            }
            self.unreliable = Some(sequence);
        }
        let bundles = match self.protocol.accept(packet, self.address) {
            Ok(mut channel) => channel.pop_bundles().collect(),
            Err(_) => Vec::new(),
        };
        if config.reliable() {
            let mut ack = Bundle::new();
            ack.push_empty();
            self.send(ack, false).await?;
        }
        Ok(bundles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use wot_mercury::mercury::app::{base, client::element::UpdateFrequencyNotification, login};
    use wot_screenplay::Actor;

    #[tokio::test]
    async fn rejected_login_reports_only_the_admission_code() {
        let mut login = login::App::new(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        let driver = Actor::named("Driver").who_can(Login {
            address: login.addr().unwrap(),
            username: "test participant".into(),
            password: "test secret".into(),
            public_key: None,
        });
        let server = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let login::Event::Login(request) = login.poll_until(deadline) else {
                panic!("Missing LoginApp request")
            };
            assert!(login.answer_login_error(
                request.addr,
                login::element::LoginError::InvalidPassword,
                "private rejection details".into(),
            ));
            assert!(matches!(
                login.poll_until(Instant::now()),
                login::Event::Timeout
            ));
        });
        let Err(error) = Connection::login(driver.into_ability()).await else {
            panic!("Rejected login was accepted")
        };
        server.await.unwrap();
        assert_eq!(
            error.to_string(),
            "LoginApp refused admission (InvalidPassword)"
        );
    }

    #[tokio::test]
    async fn encrypted_login_hands_off_to_a_native_base_session() {
        let local = SocketAddr::from(([127, 0, 0, 1], 0));
        let mut login = login::App::new(local).unwrap();
        let mut base = base::App::new(local, Default::default()).unwrap();
        let private = Arc::new(rsa::RsaPrivateKey::new(&mut OsRng, 1024).unwrap());
        login.set_encryption(private.clone());
        let driver = Actor::named("Driver").who_can(Login {
            address: login.addr().unwrap(),
            username: "test participant".into(),
            password: "test secret".into(),
            public_key: Some(Arc::new(private.to_public_key())),
        });

        let server = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let login::Event::Login(request) = login.poll_until(deadline) else {
                panic!("Missing LoginApp request")
            };
            let credentials: serde_json::Value =
                serde_json::from_str(&request.request.username).unwrap();
            assert_eq!(credentials["login"], "test participant");
            assert_eq!(request.request.password, "test secret");
            let SocketAddr::V4(address) = base.addr().unwrap() else {
                panic!("Expected IPv4")
            };
            let key = login
                .answer_login_success(request.addr, address, 55, String::new())
                .unwrap();
            assert!(matches!(
                login.poll_until(Instant::now()),
                login::Event::Timeout
            ));
            let base::Event::Login(handoff) = base.poll_until(deadline) else {
                panic!("Missing BaseApp request")
            };
            assert_eq!(handoff.login_key, 55);
            let session = base.answer_login_success(handoff.addr, key).unwrap();
            let base::Event::EnableEntities(ready) = base.poll_until(deadline) else {
                panic!("Missing enableEntities")
            };
            assert_eq!(ready.client, session);
            base.update_frequency(session, 10, 0, 42).unwrap();
            base.flush_client(session).unwrap();
        });

        let mut session = Connection::login(driver.into_ability()).await.unwrap();
        server.await.unwrap();
        let packet = timeout(Duration::from_secs(2), session.read())
            .await
            .unwrap()
            .unwrap();
        let bundles = session.accept(packet).await.unwrap();
        let mut reader = bundles.first().unwrap().element_reader();
        let Some(NextElementReader::Element(element)) = reader.next_element() else {
            panic!("Missing response")
        };
        let update = element
            .read_simple::<UpdateFrequencyNotification>()
            .unwrap()
            .element;
        assert_eq!((update.frequency, update.game_time), (10, 42));
    }
}
