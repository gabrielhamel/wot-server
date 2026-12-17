use super::garage_response::{GarageCommandCompletion, queue_response};
use super::{Account, ClientKey, EntityKey, Gateway, Pickle};
use wot_accounts::contract::{AmmoError, ShellSelection};

pub(super) const SET_AND_FILL_LAYOUTS: i16 = 108;
const WRONG_ARGS: i16 = -2;
const SHOP_DESYNC: i16 = -4;
const BUSY: i16 = -5;
const MAX_SHELL_TYPES: usize = 16;

struct Request {
    shop_revision: i32,
    inventory_id: i64,
    shells: Vec<ShellSelection>,
}

impl Request {
    fn decode(args: &[i32]) -> Option<Self> {
        let &[shop_revision, inventory_id, shell_len, ref payload @ ..] = args else {
            return None;
        };
        let len = usize::try_from(shell_len).ok()?;
        if inventory_id <= 0 || len == 0 || len > 2 * MAX_SHELL_TYPES {
            return None;
        }
        let (shells, equipment) = payload.split_at_checked(len)?;
        // The shell-only client command supplies equipment type 0 and no equipment.
        if equipment != [0, 0] {
            return None;
        }
        let shells = decode_shells(shells)?;
        Some(Self {
            shop_revision,
            inventory_id: i64::from(inventory_id),
            shells,
        })
    }
}

pub(super) fn decode_shells(shells: &[i32]) -> Option<Vec<ShellSelection>> {
    if shells.len() > 2 * MAX_SHELL_TYPES {
        return None;
    }
    let (pairs, []) = shells.as_chunks::<2>() else {
        return None;
    };
    pairs
        .iter()
        .map(|&[id, count]| {
            Some(ShellSelection {
                id: id.checked_abs().filter(|&id| id > 0)?,
                count: u32::try_from(count).ok()?,
                alternate_price: id < 0,
            })
        })
        .collect()
}

pub(super) type Completion = GarageCommandCompletion<AmmoError>;

impl Gateway {
    #[tracing::instrument(name = "player_sessions.gateway.change_ammunition", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.request_id = request_id, input.args.count = args.len(), input.inventory_id = tracing::field::Empty, input.shop_revision = tracing::field::Empty, input.requested.count = tracing::field::Empty, output.outcome = tracing::field::Empty), err)]
    pub(super) fn change_ammunition(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        request_id: i16,
        args: &[i32],
    ) -> anyhow::Result<()> {
        let Some(session) = self.sessions.get(&client) else {
            return Ok(());
        };
        let span = tracing::Span::current();
        let Some(request) = Request::decode(args) else {
            span.record("output.outcome", "invalid_request");
            self.base.entity(entity)?.onCmdResponse(
                request_id,
                WRONG_ARGS,
                "invalidShells".into(),
            )?;
            return Ok(());
        };
        span.record("input.inventory_id", request.inventory_id);
        span.record("input.shop_revision", request.shop_revision);
        span.record("input.requested.count", request.shells.len());
        let shop_revision = self.catalog.shop_revision();
        if request.shop_revision != shop_revision {
            span.record("output.outcome", "stale_shop");
            self.base.entity(entity)?.onCmdResponseExt(
                request_id,
                SHOP_DESYNC,
                String::new(),
                Pickle(wot_platform::pickle!({"shopRev": shop_revision})),
            )?;
            return Ok(());
        }
        let revision = session.account.snapshot.revision();
        let account_id = session.account.snapshot.id();
        let Some(permit) = self.reserve_worker_write(account_id) else {
            span.record("output.outcome", "busy");
            self.base
                .entity(entity)?
                .onCmdResponse(request_id, BUSY, "accountBusy".into())?;
            return Ok(());
        };
        span.record("output.outcome", "queued");
        let garage = self.garage.clone();
        let sender = self.sender.clone();
        self.runtime
            .spawn(tracing::Instrument::in_current_span(async move {
                let result = garage
                    .change_ammunition(account_id, revision, request.inventory_id, request.shells)
                    .await;
                queue_response(
                    sender,
                    permit,
                    super::Completion::Ammunition(Completion {
                        client,
                        account_id,
                        request_id,
                        result,
                    }),
                )
                .await;
            }));
        Ok(())
    }

    #[tracing::instrument(name = "player_sessions.gateway.ammunition_response", skip_all, fields(ddd.bounded_context.name = "player_sessions", user.id = completion.account_id, input.request_id = completion.request_id, output.outcome = tracing::field::Empty, output.delivery = tracing::field::Empty, otel.status_code = tracing::field::Empty))]
    pub(super) fn complete_ammunition(&mut self, completion: Completion) {
        self.finish_garage_command(completion);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn rejects_malformed_and_mixed_equipment_requests() {
        let gateway = Actor::named("Gateway").who_can(Request::decode);
        for args in [
            vec![],
            vec![1, 42],
            vec![1, 42, -1, 0, 0],
            vec![1, 42, 0, 0, 0],
            vec![1, 42, 33, 0, 0],
            vec![1, 42, 2, 10],
            vec![1, 42, 1, 10, 0, 0],
            vec![1, 42, 2, 0, 1, 0, 0],
            vec![1, 42, 2, i32::MIN, 1, 0, 0],
            vec![1, 42, 2, 10, -1, 0, 0],
            vec![1, 42, 2, 10, 1, 1, 0],
            vec![1, 42, 2, 10, 1, 0, 2, 0, 0],
            vec![1, 42, 2, 10, 1, 0, 0, 0],
        ] {
            assert!(gateway.reads(&args).is_none(), "{args:?}");
        }
        let valid = gateway.reads(&[1, 42, 2, -20, 3, 0, 0]).unwrap();
        assert_eq!(valid.shells[0].id, 20);
        assert_eq!(valid.shells[0].count, 3);
        assert!(valid.shells[0].alternate_price);
    }
}
