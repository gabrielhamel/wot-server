use super::*;
use wot_accounts::contract::SettingsOutcome;
use wot_accounts::contract::garage::{CommittedGarageChange, GarageDelta};

pub(super) struct Completion {
    client: ClientKey,
    account_id: i64,
    request_id: i16,
    changes_count: usize,
    write: SettingsWrite,
}

enum SettingsWrite {
    Unchanged { revision: i64 },
    Failed(anyhow::Error),
    Committed(Box<CommittedGarageChange>),
    CommittedWithoutDiff { revision: i64, error: anyhow::Error },
}

fn project_settings(
    catalog: &GarageQueries,
    snapshot: wot_accounts::contract::AccountView,
    previous_revision: i64,
    changes: BTreeMap<i32, i32>,
) -> Result<CommittedGarageChange> {
    let revision = snapshot.revision();
    let settings = Value::Dict(
        changes
            .into_iter()
            .map(|(key, value)| (Value::from(key), Value::from(value)))
            .collect(),
    );
    Ok(CommittedGarageChange {
        previous_revision,
        prepared: catalog.prepare(snapshot)?,
        delta: GarageDelta::Native(wot_platform::pickle!({
            "prevRev": previous_revision,
            "rev": revision,
            "intUserSettings": settings
        })),
    })
}

impl Gateway {
    #[tracing::instrument(name = "player_sessions.settings.update", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.request_id = request_id, input.args.count = args.len(), output.outcome = tracing::field::Empty), err)]
    pub(super) fn change_settings(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        request_id: i16,
        args: &[i32],
    ) -> Result<()> {
        let Some(session) = self.sessions.get(&client) else {
            return Ok(());
        };
        let (pairs, remainder) = args.as_chunks::<2>();
        let id = session.account.snapshot.id();
        if !remainder.is_empty() || !self.account_writes.reserve(id) {
            let outcome = if !remainder.is_empty() {
                "invalid_request"
            } else {
                "busy"
            };
            tracing::Span::current().record("output.outcome", outcome);
            self.base.entity(entity)?.onCmdResponse(
                request_id,
                FAILURE,
                "Settings request invalid or busy".into(),
            )?;
            return Ok(());
        }
        tracing::Span::current().record("output.outcome", "queued");
        let changes: BTreeMap<_, _> = pairs.iter().map(|&[key, value]| (key, value)).collect();
        let accounts = self.accounts.clone();
        let sender = self.sender.clone();
        let catalog = self.catalog.clone();
        self.runtime
            .spawn(tracing::Instrument::in_current_span(async move {
                let changes_count = changes.len();
                let write = match accounts.change_settings(id, changes.clone()).await {
                    Err(error) => SettingsWrite::Failed(error),
                    Ok(SettingsOutcome::Unchanged { revision }) => {
                        SettingsWrite::Unchanged { revision }
                    }
                    Ok(SettingsOutcome::Committed {
                        previous_revision,
                        snapshot,
                    }) => {
                        let revision = snapshot.revision();
                        let projection = tokio::task::spawn_blocking(
                            wot_platform::observability::in_current_span(move || {
                                project_settings(&catalog, *snapshot, previous_revision, changes)
                            }),
                        )
                        .await;
                        match projection
                            .map_err(anyhow::Error::from)
                            .and_then(|change| change)
                        {
                            Ok(change) => SettingsWrite::Committed(Box::new(change)),
                            Err(error) => SettingsWrite::CommittedWithoutDiff { revision, error },
                        }
                    }
                };
                tokio::task::spawn_blocking(wot_platform::observability::in_current_span(
                    move || {
                        let _ = sender.send(super::TracedCompletion::new(
                            super::Completion::Settings(Completion {
                                client,
                                account_id: id,
                                request_id,
                                changes_count,
                                write,
                            }),
                        ));
                    },
                ))
                .await
                .ok();
            }));

        Ok(())
    }

    #[tracing::instrument(name = "player_sessions.settings.response", skip_all, fields(ddd.bounded_context.name = "player_sessions", user.id = completion.account_id, input.request_id = completion.request_id, input.changes.count = completion.changes_count, output.outcome = tracing::field::Empty, output.revision = tracing::field::Empty, output.delivery = tracing::field::Empty, otel.status_code = tracing::field::Empty))]
    pub(super) fn complete_settings(&mut self, completion: Completion) {
        let Completion {
            client,
            account_id,
            request_id,
            write,
            ..
        } = completion;
        let span = tracing::Span::current();
        self.finish_account_write(account_id);
        let session = self.sessions.get_mut(&client);
        let entity = session
            .as_ref()
            .and_then(|session| session.location.garage_entity());
        let (code, message) = match write {
            SettingsWrite::Unchanged { revision } => {
                span.record("output.outcome", "unchanged");
                span.record("output.revision", revision);
                let Some(session) = session else {
                    span.record("output.delivery", "unavailable");
                    return;
                };
                if session.account.snapshot.revision() != revision {
                    span.record("output.delivery", "failed");
                    span.record("otel.status_code", "ERROR");
                    tracing::warn!(
                        account_id,
                        revision,
                        "Reclaiming stale garage after unchanged settings"
                    );
                    self.base.disconnect_client(client);
                    return;
                }
                (SUCCESS, String::new())
            }
            SettingsWrite::Committed(change) => {
                span.record("output.outcome", "committed");
                span.record("output.revision", change.prepared.snapshot.revision());
                let Some(session) = session else {
                    span.record("output.delivery", "unavailable");
                    return;
                };
                if !session.apply_garage_change(&mut self.base, client, entity, *change) {
                    return;
                }
                (SUCCESS, String::new())
            }
            SettingsWrite::CommittedWithoutDiff { revision, error } => {
                span.record("output.outcome", "committed");
                span.record("output.revision", revision);
                span.record(
                    "output.delivery",
                    if session.is_some() {
                        "failed"
                    } else {
                        "unavailable"
                    },
                );
                span.record("otel.status_code", "ERROR");
                error!(%error, "Could not project committed settings for the garage");
                self.base.disconnect_client(client);
                return;
            }
            SettingsWrite::Failed(error) => {
                span.record("output.outcome", "error");
                span.record("otel.status_code", "ERROR");
                error!(%error, "Persist settings failed");
                (FAILURE, "Database unavailable".into())
            }
        };
        let Some(entity) = entity else {
            span.record("output.delivery", "unavailable");
            return;
        };
        let response = self
            .base
            .entity(entity)
            .and_then(|mut account| account.onCmdResponse(request_id, code, message));
        match response {
            Ok(()) => {
                span.record("output.delivery", "queued");
            }
            Err(error) => {
                span.record("output.delivery", "failed");
                span.record("otel.status_code", "ERROR");
                error!(%error, "Send settings result failed");
            }
        }
    }
}
