use super::{Gateway, TracedCompletion};
use crate::application::store::{
    GarageStoreAccess, StoreCheckout, StoreCustomer, StoreError, StoreReply, StoreRequest,
};
use std::{
    borrow::Cow,
    net::{IpAddr, SocketAddr},
};
use tokio::sync::mpsc;
use tracing::Instrument;
use wot_accounts::contract::StoreOrderError;
use wot_accounts::contract::garage::{CommittedGarageChange, GarageCommit};

pub(super) struct StoreAccess {
    origin: StoreOrigin,
    pub requests: mpsc::Receiver<StoreRequest>,
}

enum StoreOrigin {
    Explicit { origin: String, host: String },
    Listener(SocketAddr),
}

impl StoreAccess {
    pub(super) fn origin_for(&self, client: SocketAddr) -> Option<(Cow<'_, str>, Cow<'_, str>)> {
        self.origin.for_client(client)
    }
}

impl StoreOrigin {
    fn for_client(&self, client: SocketAddr) -> Option<(Cow<'_, str>, Cow<'_, str>)> {
        match self {
            Self::Explicit { origin, host } => Some((origin.as_str().into(), host.as_str().into())),
            Self::Listener(bound) => {
                let IpAddr::V4(peer) = client.ip() else {
                    return None;
                };
                if !peer.is_loopback() && !peer.is_private() {
                    return None;
                }
                let address = super::super::endpoint::advertised_base(None, *bound, client).ok()?;
                if !(address.ip().is_private()
                    || (peer.is_loopback() && address.ip().is_loopback()))
                {
                    return None;
                }
                Some((
                    format!("http://{address}").into(),
                    address.ip().to_string().into(),
                ))
            }
        }
    }
}

pub(super) struct Completion {
    account_id: i64,
    reply: StoreReply,
    result: Result<Box<CommittedGarageChange>, StoreError>,
}

impl Gateway {
    pub fn configure_store(&mut self, origin: String) -> anyhow::Result<GarageStoreAccess> {
        let uri: axum::http::Uri = origin.parse()?;
        let host = uri
            .host()
            .ok_or_else(|| anyhow::anyhow!("Store origin requires a host"))?;
        anyhow::ensure!(
            host.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
                || host
                    .strip_prefix('[')
                    .and_then(|host| host.strip_suffix(']'))
                    .is_some_and(|host| host.parse::<std::net::Ipv6Addr>().is_ok()),
            "Store origin requires an exact hostname or IP address"
        );
        let host = host.to_ascii_lowercase();
        Ok(self.set_store_origin(StoreOrigin::Explicit { origin, host }))
    }

    /// Advertise a local Store origin based on the bound HTTP listener and the game client.
    pub fn configure_store_on_listener(&mut self, bound: SocketAddr) -> GarageStoreAccess {
        self.set_store_origin(StoreOrigin::Listener(bound))
    }

    fn set_store_origin(&mut self, origin: StoreOrigin) -> GarageStoreAccess {
        let (handle, requests) = GarageStoreAccess::channel();
        self.store = Some(StoreAccess { origin, requests });
        handle
    }

    pub(super) fn handle_store(&mut self, request: StoreRequest) {
        let StoreRequest {
            parent,
            customer,
            checkout,
            reply,
        } = request;
        parent.in_scope(|| {
            if reply.is_closed() {
                return;
            }
            let account_id = match customer {
                StoreCustomer::Dashboard(account_id) => account_id,
                StoreCustomer::Garage(token) => {
                    let Some(session) = self.sessions.values().find(|session| {
                        session.location.synchronized_entity().is_some()
                            && session
                                .store_token
                                .as_ref()
                                .is_some_and(|value| value.matches(&token))
                    }) else {
                        let _ = reply.send(Err(StoreError::Unauthorized));
                        return;
                    };
                    let snapshot = &session.account.snapshot;
                    if checkout.is_none() {
                        tracing::Span::current().record("user.id", snapshot.id());
                        let _ = reply.send(Ok(snapshot.clone()));
                        return;
                    }
                    snapshot.id()
                }
            };
            tracing::Span::current().record("user.id", account_id);
            let checkout = match checkout {
                Some(Ok(checkout)) => checkout,
                Some(Err(error)) => {
                    let _ = reply.send(Err(error.into()));
                    return;
                }
                None => {
                    let _ = reply.send(Err(StoreError::Unauthorized));
                    return;
                }
            };

            let Some(permit) = self.reserve_worker_write(account_id) else {
                let _ = reply.send(Err(StoreError::Busy));
                return;
            };
            self.start_store_purchase(account_id, checkout, reply, permit);
        });
    }

    #[tracing::instrument(name = "player_sessions.store.purchase", skip_all, fields(ddd.bounded_context.name = "player_sessions", user.id = account_id, input.item = checkout.offer.item(), input.revision = checkout.revision, input.price.currency = checkout.offer.price().currency(), input.price.amount = checkout.offer.price().amount()))]
    fn start_store_purchase(
        &self,
        account_id: i64,
        checkout: StoreCheckout,
        reply: StoreReply,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) {
        let garage = self.garage.clone();
        let sender = self.sender.clone();
        self.runtime.spawn(
            async move {
                let result = match garage
                    .purchase_offer(account_id, checkout.revision, checkout.offer)
                    .await
                {
                    Ok(GarageCommit::Committed(change)) => Ok(change),
                    Ok(GarageCommit::Stale) => Err(StoreOrderError::Stale.into()),
                    Ok(GarageCommit::Rejected(error)) => Err(error.into()),
                    Err(error) => Err(error.into()),
                };
                tokio::task::spawn_blocking(wot_platform::observability::in_current_span(
                    move || {
                        let _permit = permit;
                        let _ = sender.send(TracedCompletion::new(super::Completion::Store(
                            Completion {
                                account_id,
                                reply,
                                result,
                            },
                        )));
                    },
                ))
                .await
                .ok();
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(name = "player_sessions.store.complete_purchase", skip_all, fields(ddd.bounded_context.name = "player_sessions", user.id = completion.account_id, output.success = completion.result.is_ok()))]
    pub(super) fn complete_store(&mut self, completion: Completion) {
        self.finish_account_write(completion.account_id);
        let result = completion.result.map(|change| {
            let snapshot = change.prepared.snapshot.clone();
            self.publish_account_change(*change);
            snapshot
        });
        let _ = completion.reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn selects_a_local_store_url_using_the_listener_and_client() {
        let wildcard = StoreOrigin::Listener("0.0.0.0:43210".parse().unwrap());
        let lan = StoreOrigin::Listener("192.168.50.3:8080".parse().unwrap());
        let loopback = StoreOrigin::Listener("127.0.0.1:8080".parse().unwrap());
        let local_buyer = Actor::named("Local buyer").who_can("127.0.0.1:42000".parse().unwrap());
        let lan_buyer = Actor::named("LAN buyer").who_can("192.168.50.42:42000".parse().unwrap());
        let public_buyer =
            Actor::named("Public buyer").who_can("198.51.100.42:42000".parse().unwrap());

        assert_eq!(
            local_buyer.asks(|&client| wildcard.for_client(client)),
            Some(("http://127.0.0.1:43210".into(), "127.0.0.1".into()))
        );
        assert_eq!(
            lan_buyer.asks(|&client| lan.for_client(client)),
            Some(("http://192.168.50.3:8080".into(), "192.168.50.3".into()))
        );
        assert!(
            lan_buyer
                .asks(|&client| loopback.for_client(client))
                .is_none()
        );
        assert!(
            public_buyer
                .asks(|&client| lan.for_client(client))
                .is_none()
        );
        assert!(
            public_buyer
                .asks(|&client| wildcard.for_client(client))
                .is_none()
        );
    }
}
