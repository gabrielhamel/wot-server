use std::{io::ErrorKind, net::SocketAddr, path::Path, time::Duration};

use clap::Parser;
use tokio::{
    net::{TcpListener, UdpSocket},
    time::timeout,
};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Request, Response, Status, Streaming, transport::Server};
use wot_bot_protocol::{
    Cancel, Registered, ServerMessage,
    bot_connector_server::{BotConnector, BotConnectorServer},
};
use wot_screenplay::Actor;

use super::*;
use crate::infrastructure::telemetry::capture::{attribute, trace_capture};

struct Registration {
    reports: Streaming<ClientMessage>,
    assignments: mpsc::Sender<Result<ServerMessage, Status>>,
}

impl Registration {
    async fn instruct(&self, command: Message) {
        self.assignments
            .send(Ok(ServerMessage {
                message: Some(command),
            }))
            .await
            .unwrap();
    }

    async fn failure(&mut self) -> String {
        match self.reports.message().await.unwrap().unwrap().message {
            Some(client_message::Message::ConnectFailed(failure)) => failure.assignment_id,
            _ => panic!("Expected a failed assignment"),
        }
    }
}

struct Coordinator(mpsc::Sender<Registration>);

#[tonic::async_trait]
impl BotConnector for Coordinator {
    type OpenStream = ReceiverStream<Result<ServerMessage, Status>>;

    async fn open(
        &self,
        request: Request<Streaming<ClientMessage>>,
    ) -> Result<Response<Self::OpenStream>, Status> {
        let mut reports = request.into_inner();
        let name = reports.message().await?.and_then(|frame| frame.message);
        assert!(matches!(
            name, Some(client_message::Message::Register(register)) if register.display_name == "QuickyBaby"
        ));
        let (assignments, messages) = mpsc::channel(8);
        let registration = Registration {
            reports,
            assignments,
        };
        registration
            .instruct(Message::Registered(Registered {
                session_id: "a".repeat(32),
            }))
            .await;
        self.0.send(registration).await.unwrap();
        Ok(Response::new(ReceiverStream::new(messages)))
    }
}

fn connect(assignment: &str, address: SocketAddr) -> Message {
    Message::Connect(Connect {
        assignment_id: assignment.into(),
        login_address: address.to_string(),
        username: format!("seat-{assignment}"),
        password: "temporary".into(),
        ..Default::default()
    })
}

#[tokio::test]
#[ignore = "Requires WOT_RESOURCE_DIR with the full client resource bundle"]
async fn one_registration_starts_independent_udp_logins_only_on_assignment() {
    let (_provider, exporter, _guard) = trace_capture();
    let resources =
        ResourceBundle::open(Path::new(&std::env::var_os("WOT_RESOURCE_DIR").unwrap())).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (sender, mut registrations) = mpsc::channel(1);
    let server = tokio::spawn(
        Server::builder()
            .add_service(BotConnectorServer::new(Coordinator(sender)))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let connector = tokio::spawn(run(
        endpoint,
        "QuickyBaby".into(),
        resources,
        crate::Options::parse_from(["bot-quickybaby"])
            .settings
            .into(),
        Metrics::new(&opentelemetry::global::meter("test")),
    ));
    let login = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = login.local_addr().unwrap();
    let registration = timeout(Duration::from_secs(30), registrations.recv())
        .await
        .unwrap()
        .unwrap();
    let mut operator = Actor::named("Coordinator").who_can(registration);
    let mut packet = [0; 2048];
    timeout(Duration::from_secs(5), async {
        operator
            .ability()
            .instruct(Message::Connect(Connect {
                assignment_id: "malformed".into(),
                login_address: address.to_string(),
                public_key_der: vec![0, 1, 2],
                ..Default::default()
            }))
            .await;
        assert_eq!(
            operator.attempts_to_async(Registration::failure).await,
            "malformed"
        );
        assert_eq!(
            login.try_recv_from(&mut packet).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );

        operator.ability().instruct(connect("first", address)).await;
        let (_, first) = login.recv_from(&mut packet).await.unwrap();
        operator
            .ability()
            .instruct(connect("second", address))
            .await;
        let second = loop {
            let (_, sender) = login.recv_from(&mut packet).await.unwrap();
            if sender != first {
                break sender;
            }
        };
        login.send_to(&[0], second).await.unwrap();
        assert_eq!(
            operator.attempts_to_async(Registration::failure).await,
            "second"
        );

        operator
            .ability()
            .instruct(Message::Cancel(Cancel {
                assignment_id: "first".into(),
            }))
            .await;
        drop(operator);
        connector.await.unwrap().unwrap();
    })
    .await
    .unwrap();
    server.abort();

    let spans = exporter.get_finished_spans().unwrap();
    let assignment = spans
        .iter()
        .find(|span| {
            span.name == "bot.connect"
                && attribute(span, "output.outcome").as_deref() == Some("invalid_assignment")
        })
        .unwrap();
    assert!(matches!(
        assignment.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    let sessions: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "client.session")
        .collect();
    assert_eq!(sessions.len(), 2);
    for outcome in ["failed", "cancelled"] {
        let session = sessions
            .iter()
            .find(|span| attribute(span, "output.outcome").as_deref() == Some(outcome))
            .unwrap();
        let participant = spans
            .iter()
            .find(|span| {
                span.name == "bot.participant"
                    && span.span_context.span_id() == session.parent_span_id
            })
            .unwrap();
        assert!(spans.iter().any(|span| span.name == "bot.connect"
            && span.span_context.span_id() == participant.parent_span_id
            && span.span_context.trace_id() == session.span_context.trace_id()
            && attribute(span, "output.outcome").as_deref() == Some("started")));
    }
}
