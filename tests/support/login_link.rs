use std::time::{Duration, Instant};
use wot_platform::mercury::app::login::{App, Event};
use wot_platform::mercury::net::{bundle::Bundle, proto::Protocol, socket::PacketSocket};

pub struct LoginLink {
    pub server: App,
    pub socket: PacketSocket,
    protocol: Protocol,
    timeout: Duration,
}

impl LoginLink {
    pub fn local(timeout: Duration) -> Self {
        Self {
            server: App::new("127.0.0.1:0".parse().unwrap()).unwrap(),
            socket: PacketSocket::bind("127.0.0.1:0".parse().unwrap()).unwrap(),
            protocol: Protocol::new(),
            timeout,
        }
    }

    pub fn send(&mut self, mut bundle: Bundle) -> Event {
        let address = self.server.addr().unwrap();
        self.protocol
            .off_channel(address)
            .prepare(&mut bundle, false);
        self.socket.send_bundle(&bundle, address).unwrap();
        self.server.poll_until(Instant::now() + self.timeout)
    }
}
