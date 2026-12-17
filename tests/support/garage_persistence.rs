use super::{Pickle, dict, player_fixture::TestServer, vehicles_flow};
use std::collections::BTreeMap;
use wot_accounts::contract::SettingsOutcome;
use wot_accounts::test_support::{
    AccountRepository, AccountSnapshot, Accounts, GarageCatalog, PostgresAccounts,
    ProgressionCommand, ProgressionError,
};

pub async fn verify_concurrent_settings(
    server: &TestServer,
    accounts: &Accounts,
    repository: &PostgresAccounts,
    host: i64,
    guest: i64,
) -> (i64, i64) {
    let repeated_settings = BTreeMap::from([(10, 20), (102, 4 | 16)]);
    let (r1, r2, replay) = tokio::join!(
        accounts.save_settings(host, repeated_settings.clone()),
        accounts.save_settings(host, BTreeMap::from([(11, 21)])),
        accounts.save_settings(host, repeated_settings)
    );
    let mut commits = Vec::new();
    let mut unchanged = Vec::new();
    for result in [r1, r2, replay] {
        match result.unwrap() {
            SettingsOutcome::Unchanged { revision } => unchanged.push(revision),
            SettingsOutcome::Committed {
                previous_revision,
                snapshot,
            } => commits.push((previous_revision, snapshot)),
        }
    }
    commits.sort_by_key(|(previous, _)| *previous);
    let transitions: Vec<_> = commits
        .iter()
        .map(|(previous, snapshot)| (*previous, snapshot.revision()))
        .collect();
    assert_eq!(transitions, [(1, 2), (2, 3)]);
    let setting_count = |view| {
        wot_accounts::test_support::account_snapshot(view)
            .settings
            .len()
    };
    assert!(setting_count(&commits[0].1) < setting_count(&commits[1].1));
    assert!(matches!(unchanged.as_slice(), [2] | [3]));
    let stored = repository.snapshot(host).await.unwrap();
    let training_vehicle_id = stored.vehicles[0].inventory_id;
    let guest_vehicle_id = repository.snapshot(guest).await.unwrap().vehicles[0].inventory_id;
    assert_eq!(stored.revision, 3);
    assert_eq!(
        stored.settings,
        BTreeMap::from([(10, 20), (11, 21), (102, 4 | 16)])
    );
    assert!(
        repository
            .snapshot(guest)
            .await
            .unwrap()
            .settings
            .is_empty()
    );
    let reconnected = server.repository(2).await;
    assert_eq!(
        reconnected.snapshot(host).await.unwrap().settings,
        stored.settings
    );
    (training_vehicle_id, guest_vehicle_id)
}

pub struct StoredGarages<'a> {
    pub server: &'a TestServer,
    pub repository: &'a PostgresAccounts,
    pub pool: &'a sqlx::PgPool,
    pub catalog: &'a GarageCatalog,
}

impl StoredGarages<'_> {
    pub async fn restore_host(&self, host: i64, expected_revision: i64) -> AccountSnapshot {
        let stored = self.repository.snapshot(host).await.unwrap();
        assert_eq!(stored.revision, expected_revision);
        assert_eq!(
            self.server
                .repository(2)
                .await
                .snapshot(host)
                .await
                .unwrap()
                .vehicles,
            stored.vehicles
        );
        stored
    }

    pub async fn verify_vehicle_progression(
        &self,
        guest: i64,
        resources: &wot_resources::ResourceBundle,
        training_battle_available: bool,
    ) {
        let repository = self.repository;
        let catalog = self.catalog;
        let modules = repository.snapshot(guest).await.unwrap();
        assert_eq!(modules.revision, 37 + i64::from(training_battle_available));
        assert_eq!(modules.balances.slots, 101);
        assert_eq!(modules.vehicles.len(), 3);
        assert_eq!(modules.vehicles[1].catalog_key, "germany:G06_PzII");
        assert!(modules.vehicles[1].has_crew);
        assert_eq!(modules.vehicles[2].catalog_key, "italy:It06_M14_41");
        assert_eq!(
            modules.progression.vehicle_consumables(3).layout,
            [vehicles_flow::SMALL_REPAIR_KIT, 0, 0],
        );
        let reloaded_catalog =
            GarageCatalog::load(resources.clone(), &["germany:G12_Ltraktor".into()]).unwrap();
        assert_eq!(
            reloaded_catalog.prepare(modules.clone()).unwrap().cache,
            catalog.prepare(modules.clone()).unwrap().cache
        );
        assert!(modules.progression.unlocks.contains(&515604));
        assert_eq!(
            modules.progression.installed[&1][&wot_accounts::test_support::ModuleKind::Gun],
            515604
        );
        assert!(
            modules.vehicles[0]
                .ammunition
                .as_ref()
                .unwrap()
                .loaded
                .iter()
                .all(|&(_, n)| n == 0)
        );
        verify_capacity_limits(catalog, &modules);
        let module_change = catalog
            .plan_progression(
                modules,
                wot_accounts::test_support::ProgressionCommand::Buy {
                    item: 515604,
                    count: 1,
                },
            )
            .unwrap();
        let (first_commit, second_commit) = tokio::join!(
            repository.save_progression(&module_change),
            repository.save_progression(&module_change)
        );
        assert_ne!(first_commit.unwrap(), second_commit.unwrap());
        let fresh = self
            .server
            .repository(2)
            .await
            .snapshot(guest)
            .await
            .unwrap();
        assert_eq!(fresh.progression, module_change.snapshot.progression);
        assert_eq!(fresh.balances, module_change.snapshot.balances);
        self.verify_purchase_rollback(guest, &fresh).await;
    }

    async fn verify_purchase_rollback(&self, guest: i64, fresh: &AccountSnapshot) {
        let repository = self.repository;
        let catalog = self.catalog;
        let pool = self.pool;
        // Simulate an ownership insert conflict after the account debit.
        let mut conflicting_source = fresh.clone();
        conflicting_source
            .vehicles
            .retain(|v| v.catalog_key != "germany:G06_PzII");
        conflicting_source
            .crew
            .as_mut()
            .unwrap()
            .members
            .retain(|_, member| member.seat.is_none_or(|seat| seat.vehicle != 2));
        let conflicting_purchase = catalog
            .plan_progression(
                conflicting_source.clone(),
                wot_accounts::test_support::ProgressionCommand::BuyVehicle {
                    vehicle: 2065,
                    options: wot_accounts::test_support::VehiclePurchaseOptions {
                        crew: None,
                        ammunition: false,
                    },
                    consumables: Vec::new(),
                },
            )
            .unwrap();
        let diff = catalog
            .progression_diff(&conflicting_source, &conflicting_purchase)
            .unwrap();
        let Pickle::Dict(inventory) = dict(&diff, "inventory") else {
            panic!("Expected purchased vehicle inventory");
        };
        let Pickle::Dict(crew) = dict(&inventory[&Pickle::from(1)], "crew") else {
            panic!("Expected purchased vehicle crew slots");
        };
        assert_eq!(
            crew[&Pickle::from(conflicting_purchase.acquired_vehicle().unwrap())],
            wot_platform::pickle!([None, None, None])
        );
        assert!(
            repository
                .save_progression(&conflicting_purchase)
                .await
                .is_err()
        );
        let unchanged = repository.snapshot(guest).await.unwrap();
        assert_eq!(unchanged.balances, fresh.balances);
        assert_eq!(unchanged.revision, fresh.revision);
        assert_eq!(unchanged.vehicles, fresh.vehicles);

        let lost_ownership = catalog
            .plan_progression(
                fresh.clone(),
                wot_accounts::test_support::ProgressionCommand::Buy {
                    item: 515604,
                    count: 1,
                },
            )
            .unwrap();
        sqlx::query("DELETE FROM accounts.owned_vehicles WHERE account_id=$1")
            .bind(guest)
            .execute(pool)
            .await
            .unwrap();
        assert!(repository.save_progression(&lost_ownership).await.is_err());
        let rejected = repository.snapshot(guest).await.unwrap();
        assert_eq!(rejected.revision, fresh.revision);
        assert_eq!(rejected.progression, fresh.progression);
        assert_eq!(rejected.balances, fresh.balances);
    }

    pub async fn verify_ammunition_writes(&self, stored: AccountSnapshot) {
        let host = stored.id;
        let repository = self.repository;
        let catalog = self.catalog;
        let pool = self.pool;
        let ammunition = stored.vehicles[0].ammunition.as_ref().unwrap();
        let mut desired: Vec<_> = ammunition
            .loaded
            .iter()
            .map(|&(id, count)| wot_accounts::test_support::ShellSelection {
                id,
                count,
                alternate_price: false,
            })
            .collect();
        desired
            .iter_mut()
            .find(|shell| shell.count > 0)
            .unwrap()
            .count -= 1;
        let change = catalog.plan_ammunition(stored, 42, &desired).unwrap();
        let (first_commit, repeated_commit) = tokio::join!(
            repository.save_ammunition(&change),
            repository.save_ammunition(&change),
        );
        assert_ne!(first_commit.unwrap(), repeated_commit.unwrap());
        let committed = repository.snapshot(host).await.unwrap();
        assert_eq!(committed.revision, change.previous_revision + 1);
        assert_eq!(committed.vehicles, change.snapshot.vehicles);
        assert_eq!(committed.depot_shells, change.snapshot.depot_shells);
        assert_eq!(committed.balances, change.snapshot.balances);

        // A lost ownership row must roll back the preceding account update.
        desired
            .iter_mut()
            .find(|shell| shell.count > 0)
            .unwrap()
            .count -= 1;
        let orphaned_change = catalog
            .plan_ammunition(committed.clone(), 42, &desired)
            .unwrap();
        sqlx::query("DELETE FROM accounts.owned_vehicles WHERE account_id=$1")
            .bind(host)
            .execute(pool)
            .await
            .unwrap();
        assert!(repository.save_ammunition(&orphaned_change).await.is_err());
        let after_rejection = repository.snapshot(host).await.unwrap();
        assert_eq!(after_rejection.revision, committed.revision);
        assert_eq!(after_rejection.balances, committed.balances);
        assert_eq!(after_rejection.depot_shells, committed.depot_shells);
    }
}

fn verify_capacity_limits(catalog: &GarageCatalog, modules: &AccountSnapshot) {
    let mut full_barracks = modules.clone();
    full_barracks.balances.berths = 0;
    assert!(matches!(
        catalog.plan_progression(
            full_barracks,
            wot_accounts::test_support::ProgressionCommand::Crew(
                wot_accounts::test_support::CrewCommand::Hire {
                    vehicle: 3089,
                    role: 1,
                    course: wot_accounts::test_support::CrewRecruitment::Gold,
                },
            ),
        ),
        Err(wot_accounts::test_support::ProgressionError::NoFreeBerth)
    ));
    let mut free_slot = modules.clone();
    free_slot.balances.slots = 11;
    free_slot.balances.credits = 0;
    let free_slot = catalog
        .plan_progression(free_slot, ProgressionCommand::BuyVehicleSlot)
        .unwrap()
        .snapshot;
    assert_eq!(free_slot.balances.slots, 12);
    assert_eq!(free_slot.balances.credits, 0);
    for slots in [1024, i64::MAX] {
        let mut full_garage = modules.clone();
        full_garage.balances.slots = slots;
        assert!(matches!(
            catalog.plan_progression(full_garage, ProgressionCommand::BuyVehicleSlot),
            Err(ProgressionError::VehicleSlotLimit)
        ));
    }
}

pub async fn verify_conversation_history(
    fresh_social: &wot_social::contract::SocialService,
    host: i64,
    guest: i64,
) {
    assert!(fresh_social.roster(host).await.unwrap().is_empty());
    let contacts = fresh_social.roster(guest).await.unwrap();
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].player.id, host);
    assert!(!contacts[0].ignored);
    let conversations = fresh_social.restore(host).await.unwrap();
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0].peer(host).unwrap().id, guest);
    assert_eq!(conversations[0].history.len(), 3);
    assert_eq!(conversations[0].history[0].sender.id, host);
    assert_eq!(conversations[0].history[1].text, "Online reply");
    assert_eq!(conversations[0].history[2].sender.id, guest);
    assert_eq!(conversations[0].history[2].text, "Offline reply");
    assert!(
        fresh_social
            .send(host, conversations[0].id, " ")
            .await
            .is_err()
    );
    assert!(
        fresh_social
            .send(host, conversations[0].id, &"x".repeat(2049))
            .await
            .is_err()
    );
    for index in 0..105 {
        fresh_social
            .send(host, conversations[0].id, &format!("retained-{index}"))
            .await
            .unwrap();
    }
    let stored = fresh_social.restore(guest).await.unwrap();
    assert_eq!(stored[0].history.len(), 100);
    assert_eq!(stored[0].history[0].text, "retained-5");
    fresh_social
        .change(guest, host, wot_social::contract::ContactChange::Ignore)
        .await
        .unwrap();
    assert!(
        fresh_social
            .send(host, conversations[0].id, "Must not persist")
            .await
            .is_err()
    );
    assert!(fresh_social.restore(guest).await.unwrap().is_empty());
    fresh_social
        .change(
            guest,
            host,
            wot_social::contract::ContactChange::RemoveIgnored,
        )
        .await
        .unwrap();
    assert_eq!(
        fresh_social.restore(guest).await.unwrap()[0]
            .history
            .last()
            .unwrap()
            .text,
        "retained-104"
    );
}
