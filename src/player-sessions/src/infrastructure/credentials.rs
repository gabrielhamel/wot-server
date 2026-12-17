use serde::Deserialize;
use wot_platform::mercury::app::login::element::LoginError;

#[derive(Deserialize)]
struct LoginEnvelope {
    login: String,
    auth_method: String,
}

pub fn account_username(wire_username: &str) -> Result<String, LoginError> {
    if !wire_username.trim_start().starts_with('{') {
        return Ok(wire_username.to_owned());
    }
    if wire_username.len() > 16 * 1024 {
        return Err(LoginError::MalformedRequest);
    }
    let envelope: LoginEnvelope =
        serde_json::from_str(wire_username).map_err(|_| LoginError::MalformedRequest)?;
    if envelope.auth_method != "basic" {
        return Err(LoginError::LoginNotAllowed);
    }
    Ok(envelope.login)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn extracts_basic_identity_and_rejects_official_tokens_and_malformed_envelopes() {
        let gateway = Actor::named("Gateway").who_can(account_username);
        assert_eq!(
            gateway
                .reads(r#"{"login":"demo","auth_method":"basic","session":"abc","temporary":"1"}"#)
                .unwrap(),
            "demo"
        );
        assert_eq!(gateway.reads("demo").unwrap(), "demo");
        assert_eq!(
            gateway.reads(r#"{"login":"demo","auth_method":"token2","token2":"opaque"}"#),
            Err(LoginError::LoginNotAllowed)
        );
        assert_eq!(
            gateway.reads(r#"{"login":"demo"}"#),
            Err(LoginError::MalformedRequest)
        );
        assert_eq!(gateway.reads("{invalid"), Err(LoginError::MalformedRequest));
    }
}
