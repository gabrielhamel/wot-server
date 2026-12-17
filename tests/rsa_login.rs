#[path = "support/login_link.rs"]
mod login_link;

use login_link::LoginLink;
use rsa::{RsaPrivateKey, RsaPublicKey, rand_core::OsRng};
use std::{io, sync::Arc, time::Duration};
use wot_platform::mercury::app::login::{Event, element::LoginRequest};
use wot_platform::mercury::net::bundle::Bundle;
use wot_screenplay::Actor;

fn sign_in_with(key: &RsaPublicKey) -> impl FnOnce(&mut LoginLink) -> Event {
    move |link| {
        let mut bundle = Bundle::new();
        bundle
            .element_writer()
            .write_request(
                LoginRequest {
                    username: "test@example.test".into(),
                    password: "fixture".into(),
                    blowfish_key: vec![42; 56],
                    ..Default::default()
                },
                1,
                key,
            )
            .unwrap();
        link.send(bundle)
    }
}

#[test]
fn wrong_key_login_is_rejected_and_next_encrypted_login_still_works() {
    let private = Arc::new(RsaPrivateKey::new(&mut OsRng, 1024).unwrap());
    let public = RsaPublicKey::from(&*private);
    let wrong_public = RsaPublicKey::from(&RsaPrivateKey::new(&mut OsRng, 1024).unwrap());
    let mut link = LoginLink::local(Duration::from_secs(3));
    link.server.set_encryption(private);
    let mut player = Actor::named("Returning player").who_can(link);

    let rejected = player.attempts_to(sign_in_with(&wrong_public));
    let Event::IoError(error) = rejected else {
        panic!("Expected an invalid key error, got {rejected:?}");
    };
    assert_eq!(error.error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error
            .error
            .to_string()
            .contains("RSA login decryption failed")
    );
    assert_eq!(
        error.addr,
        Some(player.asks(|link| link.socket.addr().unwrap()))
    );

    let accepted = player.attempts_to(sign_in_with(&public));
    let Event::Login(event) = accepted else {
        panic!("Expected login after rejection, got {accepted:?}");
    };
    assert_eq!(event.request.username, "test@example.test");
    assert_eq!(event.request.password, "fixture");
}
