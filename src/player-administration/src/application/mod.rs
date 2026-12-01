use argon2::password_hash::rand_core::{OsRng, RngCore};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use wot_accounts::contract::{PlayerAccess, PlayerAccount, is_player_login};

pub(super) const SESSION_SECONDS: i64 = 60 * 24 * 60 * 60;

pub(super) struct SessionSecret(String);

impl SessionSecret {
    pub fn parse(value: &str) -> Option<Self> {
        if value.len() != 43 || URL_SAFE_NO_PAD.decode(value).ok()?.len() != 32 {
            return None;
        }
        Some(Self(value.to_owned()))
    }

    fn generate() -> anyhow::Result<Self> {
        let mut bytes = [0; 32];
        OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(|error| anyhow::anyhow!("Generate web session secret: {error}"))?;
        Ok(Self(URL_SAFE_NO_PAD.encode(bytes)))
    }

    pub fn value(&self) -> &str {
        &self.0
    }

    fn digest(&self) -> [u8; 32] {
        Sha256::digest(self.0.as_bytes()).into()
    }
}

#[derive(Clone)]
pub(super) struct DashboardSessions {
    players: PlayerAccess,
}

pub(super) enum DashboardSessionStatus {
    SetupRequired,
    SignedOut { registration_open: bool },
    Authenticated(PlayerAccount),
}

impl DashboardSessions {
    pub fn new(players: PlayerAccess) -> Self {
        Self { players }
    }

    #[tracing::instrument(name = "admin.authenticate", skip_all, fields(
        ddd.bounded_context.name = "player_administration", input.session.present = secret.is_some(),
        output.outcome = tracing::field::Empty, user.id = tracing::field::Empty,
    ), err)]
    pub async fn find(
        &self,
        secret: Option<&SessionSecret>,
    ) -> anyhow::Result<Option<PlayerAccount>> {
        let span = tracing::Span::current();
        let player = match secret {
            Some(secret) => self.players.find_web_session(&secret.digest()).await?,
            None => None,
        };
        if let Some(player) = &player {
            span.record("user.id", player.id);
        }
        span.record(
            "output.outcome",
            if player.is_some() {
                "authorized"
            } else {
                "rejected"
            },
        );
        Ok(player)
    }

    pub async fn status(
        &self,
        secret: Option<&SessionSecret>,
    ) -> anyhow::Result<DashboardSessionStatus> {
        if let Some(player) = self.find(secret).await? {
            Ok(DashboardSessionStatus::Authenticated(player))
        } else if self.players.setup_available().await? {
            Ok(DashboardSessionStatus::SetupRequired)
        } else {
            Ok(DashboardSessionStatus::SignedOut {
                registration_open: self.players.registration_enabled().await?,
            })
        }
    }

    #[tracing::instrument(name = "admin.verify_credentials", skip_all, fields(ddd.bounded_context.name = "player_administration", input.username.bytes = login.len(), output.outcome = tracing::field::Empty, user.id = tracing::field::Empty), err)]
    pub async fn sign_in(
        &self,
        login: &str,
        password: String,
    ) -> anyhow::Result<Option<SessionSecret>> {
        let span = tracing::Span::current();
        if !is_player_login(login)
            || !(1..=1024).contains(&password.len())
            || password.chars().any(char::is_control)
        {
            span.record("output.outcome", "rejected");
            return Ok(None);
        }
        let Some(id) = self.players.authenticate_web(login, password).await? else {
            span.record("output.outcome", "rejected");
            return Ok(None);
        };
        let secret = SessionSecret::generate()?;
        if !self
            .players
            .open_web_session(id, &secret.digest(), SESSION_SECONDS)
            .await?
        {
            span.record("output.outcome", "rejected");
            return Ok(None);
        }
        span.record("user.id", id);
        span.record("output.outcome", "authorized");
        Ok(Some(secret))
    }

    #[tracing::instrument(name = "admin.sign_out", skip_all, fields(
        ddd.bounded_context.name = "player_administration", input.session.present = secret.is_some(),
    ), err)]
    pub async fn sign_out(&self, secret: Option<&SessionSecret>) -> anyhow::Result<()> {
        if let Some(secret) = secret {
            self.players.close_web_session(&secret.digest()).await?;
        }
        Ok(())
    }
}
