use super::player_actions::{enter_garage, enter_with, player, request_ticket};
use super::{
    Peer, Pickle, Value, ammunition_flow, camouflage_flow, dict, player_fixture, telemetry_capture,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use wot_accounts::contract::{AccountView, GrantOperationId};
use wot_accounts::test_support::{
    AccountRepository, Accounts, GarageCatalog, GrantCurrency, GrantError, PlayerGrant,
    ProgressionError,
};
use wot_platform::mercury::app::dispatch::ScriptDispatch;
use wot_player_sessions::{
    Gateway, GatewayConfig,
    contract::{GrantDelivery, GrantRequestError, PlayerGrants},
};
use wot_screenplay::Actor;

struct GrantConsole<'a> {
    grants: &'a PlayerGrants,
    runtime: &'a tokio::runtime::Handle,
    recipient: i64,
}

type GrantResult = Result<(AccountView, GrantDelivery), GrantRequestError>;

fn grant(request: PlayerGrant) -> impl FnOnce(&mut GrantConsole<'_>) -> GrantResult {
    move |console| {
        console
            .runtime
            .block_on(console.grants.grant(console.recipient, request))
    }
}

fn grant_once(
    operation: GrantOperationId,
    request: PlayerGrant,
) -> impl FnOnce(&mut GrantConsole<'_>) -> GrantResult {
    move |console| {
        console.runtime.block_on(
            console
                .grants
                .grant_once(console.recipient, operation, request),
        )
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR; uses temporary accounts in that database"]
async fn admin_grants_reach_live_garage_and_survive_reconnect() {
    let exporter = telemetry_capture::exporter();
    let server = player_fixture::TestServer::from_environment();
    let resources = server.resources();
    let repository = server.repository(4).await;
    let accounts = Accounts::new(repository.clone());
    let username = format!(
        "grants_{}@example.test",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    let starter = "usa:A01_T1_Cunningham".to_owned();
    let id = player_fixture::insert_player(
        &repository,
        &username,
        "Grant test",
        "grants",
        std::slice::from_ref(&starter),
    )
    .await
    .unwrap();
    let catalog = Arc::new(GarageCatalog::load(resources.clone(), &[starter]).unwrap());
    let snapshot = accounts.snapshot(id).await.unwrap();
    let stale_grant = catalog
        .plan_grant(
            snapshot.clone(),
            PlayerGrant::Currency {
                currency: GrantCurrency::Credits,
                amount: 1,
            },
        )
        .unwrap();
    for key in [
        "germany:G90_DW_II_MapsTraining_Dummy_HT_1",
        "france:F28_105_leFH18B2_IGR",
        "ussr:Observer",
    ] {
        let entry = catalog.vehicle_catalog_entry(key).unwrap();
        assert!(
            !catalog
                .grantable_vehicles()
                .any(|vehicle| vehicle.id == entry.id),
            "{key}"
        );
        assert!(
            matches!(
                catalog.plan_grant(snapshot.clone(), PlayerGrant::Vehicle { vehicle: entry.id }),
                Err(GrantError::Vehicle(ProgressionError::VehicleNotFound))
            ),
            "{key}"
        );
    }
    for key in [
        "germany:G98_WT_auf_E_100_Phonix",
        "germany:G195_HWK_40",
        "poland:Pl43_Kruk",
        "uk:GB132_Taurus_CAT",
    ] {
        assert!(
            catalog.grantable_vehicles().any(|tank| tank.key == key),
            "{key}"
        );
    }
    let test_tank = catalog
        .grantable_vehicles()
        .find(|tank| tank.key == "ussr:R165_Object_703_II_2")
        .expect("The hidden Store variant is offered in the admin vehicle picker");
    catalog
        .plan_grant(
            snapshot.clone(),
            PlayerGrant::Vehicle {
                vehicle: test_tank.id,
            },
        )
        .expect("The admin grant can add the hidden Store variant");
    let tank_key = "china:Ch65_Type59_IC4_3DSt";
    let tank = catalog
        .grantable_vehicles()
        .find(|tank| tank.key == tank_key)
        .unwrap()
        .id;
    let books: Vec<_> = catalog.grantable_crew_books().collect();
    assert!(
        books
            .iter()
            .any(|(_, name)| name.contains("Training Booklet") && name.contains("U.S.S.R."))
    );
    assert!(
        books
            .iter()
            .any(|(_, name)| name.contains("Universal Guide"))
    );
    assert!(
        books
            .iter()
            .any(|(_, name)| name.contains("Personal Training Manual"))
    );
    let universal_guide = books
        .iter()
        .find(|(_, name)| name.contains("Universal Guide"))
        .unwrap()
        .0;
    let book = books
        .iter()
        .find(|(_, name)| name.contains("Personal Training Manual"))
        .unwrap()
        .0;
    let experimental: Vec<_> = catalog.grantable_experimental_equipment().collect();
    for tier in ["T1", "T2", "T3"] {
        assert!(experimental.iter().any(|(_, name)| name.ends_with(tier)));
    }
    let equipment = experimental
        .iter()
        .find(|(_, name)| name.starts_with("Fire-Control System") && name.ends_with("T3"))
        .unwrap()
        .0;
    let bounty: Vec<_> = catalog.grantable_bounty_equipment().collect();
    let (bounty_basic, bounty_upgraded) = (13049, 13305);
    for (id, level) in [(bounty_basic, " · Basic"), (bounty_upgraded, " · Upgraded")] {
        let (_, name) = bounty.iter().find(|(item, _)| *item == id).unwrap();
        assert!(name.starts_with("Bounty ") && name.ends_with(level));
        assert!(!catalog.store_offers().iter().any(|offer| offer.item == id));
    }
    let improved_item = (111 << 8) | 0xf9;
    assert!(
        catalog
            .grantable_improved_equipment()
            .any(|(id, name)| id == improved_item && !name.is_empty())
    );
    let regular_equipment = catalog
        .store_offers()
        .iter()
        .find(|offer| offer.category == wot_accounts::test_support::StoreCategory::Equipment)
        .unwrap()
        .item;
    assert!(!experimental.iter().any(|(id, _)| *id == regular_equipment));
    let mut at_limit = snapshot.clone();
    at_limit.progression.depot.insert(book, i32::MAX as u32);
    assert!(matches!(
        catalog.plan_grant(at_limit, PlayerGrant::CrewBook { id: book, count: 1 }),
        Err(GrantError::DepotLimit)
    ));
    let carro = catalog
        .vehicle_catalog_entry("italy:It20_Carro_Combattimento_45t")
        .expect("The Carro is available")
        .id;
    let style = catalog
        .grantable_styles_3d()
        .find(|style| style.id == 506)
        .expect("Proserpina is available as a grant");
    assert_eq!(style.max_owned, Some(1));
    let veteran = catalog
        .grantable_styles_2d()
        .find(|style| style.id == 644)
        .expect("The Carro's Veteran style is grantable")
        .id;
    assert!(
        catalog
            .grantable_styles_3d()
            .all(|style| style.id != veteran)
    );
    let skin = catalog
        .grantable_crew_skins()
        .find(|skin| skin.id == 197)
        .expect("Birthday Skill4ltu is available as a grant");
    let skin_offer = catalog
        .store_offers()
        .iter()
        .find(|offer| {
            offer.name == skin.name
                && offer.category == wot_accounts::test_support::StoreCategory::CrewSkins
        })
        .expect("The catalog credit price enables a Store purchase");
    let skin_item = skin_offer.item;
    assert_eq!(skin_offer.price.currency(), "credits");
    assert_eq!(skin_offer.price.amount(), 50_000);
    let bought =
        wot_accounts::test_support::plan_store_fulfillment(&catalog, snapshot.clone(), skin_offer)
            .unwrap();
    assert_eq!(
        bought.snapshot.balances.credits,
        snapshot.balances.credits - 50_000
    );
    assert_eq!(bought.snapshot.progression.depot.get(&skin_item), Some(&1));
    let female = catalog
        .grantable_special_recruits()
        .into_iter()
        .find(|entry| entry.name == "Female recruit")
        .and_then(|entry| {
            entry
                .countries
                .into_iter()
                .find(|country| country.name == "France")
        })
        .expect("The generic premium female group is grantable in France")
        .id;
    let female_recruit = catalog
        .plan_grant(snapshot.clone(), PlayerGrant::SpecialRecruit { id: female })
        .unwrap();
    let member = female_recruit.hired_crew_member.unwrap();
    let mut crew_with_skins = female_recruit.snapshot;
    for id in [110, 197] {
        crew_with_skins = catalog
            .plan_grant(crew_with_skins, PlayerGrant::CrewSkin { id, count: 1 })
            .unwrap()
            .snapshot;
    }
    let apply_skin = |snapshot, member, skin| {
        catalog.plan_progression(
            snapshot,
            wot_accounts::test_support::ProgressionCommand::Crew(
                wot_accounts::test_support::CrewCommand::EquipSkin {
                    member,
                    skin: Some(skin),
                },
            ),
        )
    };
    assert!(matches!(
        apply_skin(crew_with_skins.clone(), member, 197),
        Err(ProgressionError::InvalidRequest)
    ));
    assert!(matches!(
        apply_skin(crew_with_skins.clone(), 1, 110),
        Err(ProgressionError::InvalidRequest)
    ));
    let equipped = apply_skin(crew_with_skins, member, 110).unwrap();
    assert_eq!(
        equipped.snapshot.crew.unwrap().members[&member].skin,
        Some(110)
    );
    let recruit = catalog
        .grantable_special_recruits()
        .into_iter()
        .find(|entry| {
            entry.name.starts_with("Miho Nishizumi")
                || entry.name.starts_with("Girls und panzer nishizumi")
        })
        .and_then(|entry| {
            entry
                .countries
                .into_iter()
                .find(|country| country.name == "Germany")
        })
        .expect("Miho is available for Germany")
        .id;

    let script = ScriptDispatch::new(wot_platform::mercury::script::load(&resources).unwrap());
    let gateway = Gateway::bind(
        wot_battles::mercury::bind,
        GatewayConfig {
            training_room_visible: true,
            periphery_id: 250,
            login_bind: "127.0.0.1:0".parse().unwrap(),
            base_bind: "127.0.0.1:0".parse().unwrap(),
            advertised_base: None,
            private_key: None,
            max_clients: 2,
            max_pending: 4,
        },
        &resources,
        player_fixture::gateway_accounts(&repository, &catalog),
        wot_social::postgres::service(
            repository.connection_pool(),
            wot_accounts::test_support::directory(repository.connection_pool()),
        ),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let (login, _) = gateway.addresses().unwrap();
    let grants = gateway.player_grants();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = tokio::task::spawn_blocking(move || gateway.run(worker_stop));
    let runtime = tokio::runtime::Handle::current();
    let grant_catalog = catalog.clone();
    let test = tokio::task::spawn_blocking(move || {
        let currency = |currency, amount| PlayerGrant::Currency { currency, amount };
        let mut admin = Actor::named("Administrator").who_can(GrantConsole {
            grants: &grants, runtime: &runtime, recipient: id,
        });
        let expected_depot_update = |request| {
            let previous = runtime.block_on(accounts.snapshot(id)).unwrap();
            let change = catalog.plan_grant(previous.clone(), request).unwrap();
            catalog.progression_diff(&previous, &change).unwrap()
        };
        let before = runtime.block_on(accounts.snapshot(id)).unwrap();
        let lost_commit = player_fixture::race_garage_commit(&accounts, id, || admin.attempts_to(grant(currency(GrantCurrency::Gold, 1))));
        assert!(matches!(lost_commit, Err(GrantRequestError::Busy)));
        let after = runtime.block_on(accounts.snapshot(id)).unwrap();
        assert_eq!(after.revision, before.revision + 1);
        assert_eq!(after.balances.gold, before.balances.gold);
        assert!(matches!(admin.attempts_to(grant(currency(GrantCurrency::Gold, 0))), Err(GrantRequestError::Rejected(_))));
        assert!(matches!(admin.attempts_to(grant(currency(GrantCurrency::Credits, i64::MAX))), Err(GrantRequestError::Rejected(_))));
        assert!(matches!(runtime.block_on(grants.grant(i64::MAX, currency(GrantCurrency::Gold, 1))), Err(GrantRequestError::NotFound)));
        assert_eq!(admin.attempts_to(grant(currency(GrantCurrency::Gold, 7))).unwrap().1, GrantDelivery::OnNextSync);

        let operation = wot_accounts::contract::GrantOperationId::parse("offline-bounty-stock").unwrap();
        let request = PlayerGrant::BountyEquipment { id: bounty_basic, count: 1 };
        let (committed, delivery) = admin.attempts_to(grant_once(operation.clone(), request)).unwrap();
        assert_eq!(delivery, GrantDelivery::OnNextSync);
        let (retried, delivery) = admin.attempts_to(grant_once(operation, request)).unwrap();
        assert_eq!(delivery, GrantDelivery::AlreadyApplied { committed_revision: committed.revision() });
        assert_eq!(retried.revision(), committed.revision());

        let mut recipient = player("Grant recipient");
        let ticket = recipient.attempts_to(request_ticket(login, &username, "grants"));
        let (after, delivery) = admin.attempts_to(grant(currency(GrantCurrency::Bonds, 11))).unwrap();
        let after = wot_accounts::test_support::account_snapshot(&after);
        assert_eq!(delivery, GrantDelivery::OnNextSync);
        recipient.attempts_to(enter_with(ticket, &script));
        let initial = recipient.attempts_to(|peer| sync(peer, &script, 300));
        let mut peer = recipient.into_ability();
        assert_eq!(dict(&initial, "rev"), Pickle::from(after.revision));
        assert_eq!(depot_count(&initial, 9, bounty_basic), 1);
        assert_eq!(dict(&dict(&initial, "stats"), "crystal"), Pickle::from(after.balances.bonds));
        assert_eq!(dict(&dict(&initial, "stats"), "gold"), Pickle::from(after.balances.gold));

        let mut last_revision = after.revision;
        for (resource, key) in [(GrantCurrency::Credits, "credits"), (GrantCurrency::Gold, "gold"), (GrantCurrency::Bonds, "crystal"), (GrantCurrency::FreeXp, "freeXP"), (GrantCurrency::EquipmentComponents, "equipCoin")] {
            let (after, delivery) = admin.attempts_to(grant(currency(resource, 31))).unwrap();
            let after = wot_accounts::test_support::account_snapshot(&after);
            assert_eq!(delivery, GrantDelivery::QueuedForGarage);
            peer.until(&script, |p| p.methods.iter().any(|(name, _)| name.ends_with("update")));
            let diff = ammunition_flow::update(&peer, after.revision);
            assert_eq!(dict(&diff, "prevRev"), Pickle::from(last_revision));
            assert_eq!(dict(&diff, "stats"), wot_platform::pickle!({(key): (wot_accounts::test_support::currency_balance(resource, &after.balances))}));
            last_revision = after.revision;
            peer.methods.clear();
        }

        assert!(matches!(
            admin.attempts_to(grant(currency(GrantCurrency::EquipmentComponents, i64::from(i32::MAX)))),
            Err(GrantRequestError::Rejected(GrantError::BalanceLimit))
        ));
        assert!(matches!(
            admin.attempts_to(grant(PlayerGrant::CrewBook { id: equipment, count: 1 })),
            Err(GrantRequestError::Rejected(GrantError::UnknownCrewBook))
        ));
        assert!(matches!(
            admin.attempts_to(grant(PlayerGrant::ExperimentalEquipment { id: regular_equipment, count: 1 })),
            Err(GrantRequestError::Rejected(GrantError::UnknownExperimentalEquipment))
        ));
        assert!(matches!(
            admin.attempts_to(grant(PlayerGrant::CrewBook { id: book, count: 101 })),
            Err(GrantRequestError::Rejected(GrantError::InvalidDepotCount))
        ));
        for (request, item_type, id, quantity) in [
            (PlayerGrant::CrewBook { id: book, count: 2 }, 14, book, 2),
            (PlayerGrant::CrewBook { id: book, count: 3 }, 14, book, 5),
            (PlayerGrant::ExperimentalEquipment { id: equipment, count: 1 }, 9, equipment, 1),
            (PlayerGrant::BountyEquipment { id: bounty_basic, count: 2 }, 9, bounty_basic, 3),
            (PlayerGrant::BountyEquipment { id: bounty_upgraded, count: 1 }, 9, bounty_upgraded, 1),
            (PlayerGrant::ImprovedEquipment { id: improved_item, count: 1 }, 9, improved_item, 1),
        ] {
            let expected = expected_depot_update(request);
            let (after, delivery) = admin.attempts_to(grant(request)).unwrap();
            let after = wot_accounts::test_support::account_snapshot(&after);
            assert_eq!(delivery, GrantDelivery::QueuedForGarage);
            assert_eq!(after.revision, last_revision + 1);
            peer.until(&script, |p| p.methods.iter().any(|(name, _)| name.ends_with("update")));
            let diff = ammunition_flow::update(&peer, after.revision);
            assert_eq!(dict(&diff, "prevRev"), Pickle::from(last_revision));
            assert_eq!(depot_count(&diff, item_type, id), quantity);
            assert_eq!(diff, expected);
            last_revision = after.revision;
            peer.methods.clear();
        }

        let mut member_id = None;
        for (request, item_type) in [
            (PlayerGrant::Style2d { id: veteran, count: 1 }, 12),
            (PlayerGrant::Style3d { id: 506, count: 1 }, 12),
            (PlayerGrant::CrewSkin { id: 197, count: 1 }, 13),
            (PlayerGrant::SpecialRecruit { id: recruit }, 8),
        ] {
            let expected = matches!(request, PlayerGrant::CrewSkin { .. }).then(|| expected_depot_update(request));
            let (after, delivery) = admin.attempts_to(grant(request)).unwrap();
            let after = wot_accounts::test_support::account_snapshot(&after);
            assert_eq!(delivery, GrantDelivery::QueuedForGarage);
            assert_eq!(after.revision, last_revision + 1);
            peer.until(&script, |p| p.methods.iter().any(|(name, _)| name.ends_with("update")));
            let diff = ammunition_flow::update(&peer, after.revision);
            let Pickle::Dict(inventory) = dict(&diff, "inventory") else { panic!("Inventory delta") };
            assert!(inventory.contains_key(&Pickle::from(item_type)));
            match request {
                PlayerGrant::Style2d { id, .. } |
                PlayerGrant::Style3d { id, .. } => assert_eq!(after.progression.cosmetics.owned().get(&wot_accounts::test_support::CosmeticKind::Style).unwrap().get(&id), Some(&1)),
                PlayerGrant::CrewSkin { id, .. } => {
                    assert_eq!(after.progression.depot.get(&skin_item), Some(&1));
                    assert_eq!(inventory[&Pickle::from(13)], wot_platform::pickle!({1: {(i32::from(id)): 1}}));
                    assert_eq!(diff, expected.unwrap());
                }
                PlayerGrant::SpecialRecruit { .. } => {
                    member_id = after.crew.as_ref().unwrap().members.iter().find(|(_, member)| member.special_recruit.is_some()).map(|(&id, member)| {
                        assert!(member.seat.is_none());
                        assert_eq!(member.passport.portrait, 15_531);
                        id
                    });
                    let Pickle::Dict(rows) = dict(&inventory[&Pickle::from(8)], "compDescr") else {
                        panic!("Missing crew descriptors");
                    };
                    let Pickle::Bytes(descriptor) = &rows[&Pickle::from(member_id.unwrap())] else {
                        panic!("Missing special recruit descriptor");
                    };
                    assert_eq!(descriptor[1] & 0x60, 0x60);
                    assert!(member_id.is_some());
                }
                _ => unreachable!(),
            }
            last_revision = after.revision;
            peer.methods.clear();
        }
        assert!(matches!(admin.attempts_to(grant(PlayerGrant::Style3d { id: 506, count: 1 })), Err(GrantRequestError::Rejected(GrantError::StyleLimit))));
        assert!(matches!(admin.attempts_to(grant(PlayerGrant::SpecialRecruit { id: recruit })), Err(GrantRequestError::Rejected(GrantError::SpecialRecruitOwned))));

        let purchase = |peer: &mut Peer, request| peer.command(&script, "doCmdInt3", vec![
            Value::Int16(request), Value::Int16(205), Value::Int64(1), Value::Int64(0), Value::Int64(0),
        ]);
        purchase(&mut peer, 301);
        let first_attempt = admin.attempts_to(grant(PlayerGrant::Vehicle { vehicle: tank }));
        peer.until(&script, |p| p.responses.iter().any(|&(request, _)| request == 301));
        let (after, delivery) = match first_attempt {
            Ok(result) => result,
            Err(GrantRequestError::Busy) => admin.attempts_to(grant(PlayerGrant::Vehicle { vehicle: tank })).unwrap(),
            Err(error) => panic!("Grant failed: {error}"),
        };
        let battle_vehicle = wot_accounts::test_support::garage_queries(catalog.clone())
            .battle_vehicle(&after, 2)
            .unwrap()
            .expect("Granted vehicle can enter a Training Battle");
        assert!(battle_vehicle.health > 0);
        let decoded = wot_accounts::test_support::decode_outfits(
            &[15], [battle_vehicle.outfits.summer.as_slice()].into_iter(), None,
        ).unwrap();
        assert_eq!(decoded[&wot_accounts::test_support::OutfitSeason::Common].style, Some(986));
        let outfit_row = wot_platform::pickle!({15: (Pickle::Bytes(battle_vehicle.outfits.summer))});
        let after = wot_accounts::test_support::account_snapshot(&after);
        if peer.responses.contains(&(301, -5)) {
            purchase(&mut peer, 302);
            peer.until(&script, |p| p.responses.contains(&(302, 0)));
        } else {
            assert!(peer.responses.contains(&(301, 0)));
        }
        assert_eq!(delivery, GrantDelivery::QueuedForGarage);
        peer.until(&script, |p| p.methods.iter().filter(|(name, _)| name.ends_with("update")).count() >= 2);
        let diff = ammunition_flow::update(&peer, after.revision);
        let Pickle::Dict(inventory) = dict(&diff, "inventory") else { panic!("Inventory delta") };
        let tanks = &inventory[&Pickle::from(1)];
        let built_in_style = |customization: &Pickle| {
            let Pickle::Dict(tables) = customization else { panic!("Customization tables") };
            let Pickle::Dict(outfits) = &tables[&Pickle::from(2)] else { panic!("Vehicle outfits") };
            outfits.get(&Pickle::from(tank)).cloned()
        };
        assert_eq!(built_in_style(&inventory[&Pickle::from(12)]), Some(outfit_row.clone()));
        assert!(matches!(dict(tanks, "compDescr"), Pickle::Dict(rows) if rows.contains_key(&Pickle::from(2))));
        assert!(matches!(dict(tanks, "shells"), Pickle::Dict(rows) if rows.contains_key(&Pickle::from(2))));
        assert!(matches!(dict(tanks, "crew"), Pickle::Dict(rows) if rows.contains_key(&Pickle::from(2))));
        assert!(matches!(admin.attempts_to(grant(PlayerGrant::Vehicle { vehicle: tank })), Err(GrantRequestError::Rejected(_))));

        let persisted = runtime.block_on(accounts.snapshot(id)).unwrap();
        assert_eq!(persisted.revision, last_revision + 2);
        assert_eq!(persisted.balances.slots, 101);
        assert_eq!(persisted.balances.equipment_components, 31);
        assert_eq!(persisted.progression.depot.get(&book), Some(&5));
        assert_eq!(persisted.progression.depot.get(&skin_item), Some(&1));
        assert!(persisted.crew.as_ref().unwrap().members.contains_key(&member_id.unwrap()));
        assert_eq!(persisted.progression.depot.get(&equipment), Some(&1));
        assert_eq!(persisted.balances.credits, 100_000_031 - 250_000);
        assert_eq!(persisted.vehicles[1].catalog_key, tank_key);
        assert!(persisted.vehicles[1].has_crew);
        assert!(persisted.vehicles[1].ammunition.as_ref().unwrap().loaded.iter().any(|&(_, count)| count > 0));
        peer.disconnect();
        let mut returning = player("Returning grant recipient");
        returning.attempts_to(enter_garage(&script, login, &username, "grants"));
        let cache = returning.attempts_to(|peer| sync(peer, &script, 303));
        let mut peer = returning.into_ability();
        assert_eq!(dict(&cache, "rev"), Pickle::from(persisted.revision));
        assert_eq!(dict(&dict(&cache, "stats"), "freeXP"), Pickle::from(persisted.balances.free_xp));
        assert_eq!(dict(&dict(&cache, "stats"), "equipCoin"), Pickle::from(31));
        assert_eq!(depot_count(&cache, 14, book), 5);
        assert_eq!(depot_count(&cache, 9, equipment), 1);
        assert_eq!(depot_count(&cache, 9, bounty_basic), 3);
        assert_eq!(depot_count(&cache, 9, bounty_upgraded), 1);
        let Pickle::Dict(rows) = dict(&cache, "inventory") else { panic!("Garage inventory") };
        assert_eq!(built_in_style(&rows[&Pickle::from(12)]), Some(outfit_row));
        let Pickle::Dict(owned) = dict(&rows[&Pickle::from(1)], "compDescr") else { panic!("Owned tanks") };
        let Pickle::Dict(granted) = dict(tanks, "compDescr") else { panic!("Granted tank") };
        assert_eq!(owned.len(), 2);
        assert_eq!(owned[&Pickle::from(2)], granted[&Pickle::from(2)]);
        let proserpina = [4, 16, 250, 3];
        let rows = [(15, proserpina.as_slice())];
        camouflage_flow::send_outfits(&mut peer, &script, 321, 1, &rows, -1);
        peer.methods.clear();
        let (after, delivery) = admin.attempts_to(grant(PlayerGrant::Vehicle { vehicle: carro })).unwrap();
        assert_eq!(delivery, GrantDelivery::QueuedForGarage);
        let after = wot_accounts::test_support::account_snapshot(&after);
        let carro = after.vehicles.iter().find(|vehicle| vehicle.catalog_key == "italy:It20_Carro_Combattimento_45t").unwrap();
        peer.until(&script, |p| p.methods.iter().any(|(name, _)| name.ends_with("update")));
        peer.methods.clear();
        camouflage_flow::send_outfits(&mut peer, &script, 329, carro.inventory_id, &rows, 0);
        peer.until(&script, |p| p.methods.iter().any(|(name, _)| name.ends_with("update")));
        let fitted = runtime.block_on(accounts.snapshot(id)).unwrap();
        assert!(fitted.progression.cosmetics.mounted().any(|(vehicle, (kind, item), _)| {
            vehicle == carro.inventory_id && kind == wot_accounts::test_support::CosmeticKind::Style && item == 506
        }));
        let veteran_outfit = [4, 16, 132, 5];
        peer.methods.clear();
        camouflage_flow::send_outfits(&mut peer, &script, 330, carro.inventory_id, &[(15, veteran_outfit.as_slice())], 0);
        peer.until(&script, |p| p.methods.iter().any(|(name, _)| name.ends_with("update")));
        let fitted = runtime.block_on(accounts.snapshot(id)).unwrap();
        assert!(fitted.progression.cosmetics.mounted().any(|(vehicle, (kind, item), _)| {
            vehicle == carro.inventory_id && kind == wot_accounts::test_support::CosmeticKind::Style && item == veteran
        }));

        admin.attempts_to(grant(PlayerGrant::CrewBook { id: universal_guide, count: 1 })).unwrap();
        exercise_crew_book(&mut peer, &script, &accounts, id, universal_guide, &runtime);

    }).await;
    stop.store(true, Ordering::Relaxed);
    worker.await.unwrap().unwrap();
    let before = repository.snapshot(id).await.unwrap();
    assert!(!repository.save_progression(&stale_grant).await.unwrap());
    let after = repository.snapshot(id).await.unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.balances, before.balances);
    assert!(after.vehicles.len() > 1);
    let racing_grant = grant_catalog
        .plan_grant(after.clone(), PlayerGrant::CrewBook { id: book, count: 1 })
        .unwrap();
    let (first, second) = tokio::join!(
        repository.save_progression(&racing_grant),
        repository.save_progression(&racing_grant),
    );
    assert_ne!(first.unwrap(), second.unwrap());
    let committed = repository.snapshot(id).await.unwrap();
    assert_eq!(committed.revision, after.revision + 1);
    assert_eq!(committed.progression, racing_grant.snapshot.progression);
    assert_eq!(committed.vehicles, after.vehicles);
    sqlx::query("DELETE FROM accounts.accounts WHERE id = $1")
        .bind(id)
        .execute(&repository.connection_pool())
        .await
        .unwrap();
    test.unwrap();
    let spans = exporter.get_finished_spans().unwrap();
    let race: Vec<_> = spans
        .iter()
        .filter(|span| {
            span.name == "accounts.postgres.save_progression"
                && has_field(span, "user.id", &id.to_string())
                && has_field(span, "input.previous_revision", &after.revision.to_string())
        })
        .collect();
    assert_eq!(race.len(), 2);
    for write in race {
        let finish = if has_field(write, "output.outcome", "committed") {
            "COMMIT"
        } else {
            "ROLLBACK"
        };
        assert_eq!(
            transaction_statements(write, &spans),
            ["BEGIN", DEPOT_GRANT_UPDATE, finish]
        );
    }
    assert_depot_grant_trace(id, book, &spans);
    assert_crew_book_trace(id, universal_guide, &spans);
    assert_currency_grant_writes(id, &spans);
    assert_recruit_decision(id, recruit, &spans);
    assert_new_grant_traces(veteran, skin_item, &spans);
    let vehicle_plans: Vec<_> = spans
        .iter()
        .filter(|span| {
            span.name == "accounts.grants.plan_grant"
                && span.attributes.iter().any(|attr| {
                    attr.key.as_str() == "input.grant"
                        && attr.value.as_str() == format!("Vehicle {{ vehicle: {tank} }}")
                })
        })
        .collect();
    assert!(
        vehicle_plans
            .iter()
            .any(|span| span.status == opentelemetry::trace::Status::Unset)
    );
    assert!(
        vehicle_plans
            .iter()
            .any(|span| matches!(span.status, opentelemetry::trace::Status::Error { .. }))
    );
    for plan in vehicle_plans {
        let gateway = spans
            .iter()
            .find(|span| span.span_context.span_id() == plan.parent_span_id)
            .unwrap();
        assert_eq!(gateway.name, "player_sessions.gateway.grant");
        assert!(spans.iter().any(|span| {
            span.name == "player_sessions.gateway.grant_response"
                && span.parent_span_id == gateway.span_context.span_id()
        }));
    }
}

fn exercise_crew_book(
    peer: &mut Peer,
    script: &ScriptDispatch,
    accounts: &Accounts,
    player: i64,
    book: i32,
    runtime: &tokio::runtime::Handle,
) {
    let snapshot = || runtime.block_on(accounts.snapshot(player)).unwrap();
    let before = snapshot();
    let members = &before.crew.as_ref().unwrap().members;
    let (&last_member, last_seat) = members
        .iter()
        .filter_map(|(id, member)| {
            member
                .seat
                .filter(|seat| seat.vehicle == 2)
                .map(|seat| (id, seat.slot))
        })
        .max_by_key(|(_, slot)| *slot)
        .unwrap();
    assert!(last_seat > 0);
    let send = |peer: &mut Peer, request: i16, command: i16, args: &[i32], expected| {
        peer.command(
            script,
            "doCmdIntArr",
            vec![
                Value::Int16(request),
                Value::Int16(command),
                Value::Seq(args.iter().copied().map(Value::Int32).collect()),
            ],
        );
        peer.until(script, |peer| {
            peer.responses.iter().any(|&(id, _)| id == request)
        });
        assert!(
            peer.responses.contains(&(request, expected)),
            "Command {request}: {:?}",
            peer.responses
        );
    };
    let slot = i32::try_from(last_seat).unwrap();
    send(peer, 450, 105, &[2, slot, -1, 0, 1], 0);
    let incomplete = snapshot();
    send(peer, 451, 162, &[book, 1, 2, -1, 0, 1], -1);
    let rejected = snapshot();
    assert_eq!(rejected.revision, incomplete.revision);
    assert_eq!(rejected.crew, incomplete.crew);
    assert_eq!(rejected.progression.depot.get(&book), Some(&1));

    send(
        peer,
        452,
        105,
        &[2, slot, last_member.try_into().unwrap(), 0, 1],
        0,
    );
    send(peer, 453, 162, &[book, 1, 2, -1, 0, 1], 0);
    assert_eq!(
        ammunition_flow::receipt(peer, 453),
        wot_platform::pickle!([((book), 1)])
    );
    let trained = snapshot();
    assert_eq!(trained.revision, incomplete.revision + 2);
    assert!(!trained.progression.depot.contains_key(&book));
    for (id, original) in members {
        let training = &trained.crew.as_ref().unwrap().members[id].training;
        if original.seat.is_some_and(|seat| seat.vehicle == 2) {
            assert!(training.skill_xp() > original.training.skill_xp());
        } else {
            assert_eq!(training, &original.training);
        }
    }
}

fn assert_crew_book_trace(player: i64, item: i32, spans: &[opentelemetry_sdk::trace::SpanData]) {
    for (request, outcome, reply_outcome) in [
        ("451", "rejected", "rejected"),
        ("453", "trained", "committed"),
    ] {
        let root = spans
            .iter()
            .find(|span| {
                span.name == "game.command"
                    && has_field(span, "user.id", &player.to_string())
                    && has_field(span, "input.request_id", request)
            })
            .unwrap();
        let same_trace = |name| {
            spans
                .iter()
                .find(|span| {
                    span.name == name
                        && span.span_context.trace_id() == root.span_context.trace_id()
                })
                .unwrap()
        };
        let gateway = same_trace("player_sessions.gateway.change_progression");
        let plan = same_trace("accounts.progression.plan_progression");
        let training = same_trace("accounts.crew.use_book");
        let dispatch = same_trace("player_sessions.commands.command");
        assert_eq!(dispatch.parent_span_id, root.span_context.span_id());
        assert_eq!(gateway.parent_span_id, dispatch.span_context.span_id());
        assert_eq!(plan.parent_span_id, gateway.span_context.span_id());
        assert_eq!(training.parent_span_id, plan.span_context.span_id());
        assert!(has_field(training, "ddd.bounded_context.name", "accounts"));
        assert!(has_field(training, "input.item", &item.to_string()));
        assert!(has_field(training, "input.count", "1"));
        assert!(has_field(training, "input.inventory_id", "2"));
        assert!(has_field(training, "output.outcome", outcome));
        assert_eq!(
            matches!(training.status, opentelemetry::trace::Status::Error { .. }),
            outcome == "rejected"
        );
        let reply = same_trace("player_sessions.gateway.progression_response");
        assert_eq!(reply.parent_span_id, gateway.span_context.span_id());
        assert!(has_field(reply, "output.outcome", reply_outcome));
        assert!(has_field(reply, "output.delivery", "queued"));
        assert!(spans.iter().any(|span| span.name == "mercury.response"
            && span.parent_span_id == reply.span_context.span_id()
            && has_field(span, "input.request_id", request)
            && has_field(span, "output.delivery", "sent")));
        if outcome == "trained" {
            let committed = same_trace("accounts.postgres.save_progression");
            assert!(has_field(committed, "output.outcome", "committed"));
            assert!(
                training
                    .attributes
                    .iter()
                    .any(|field| field.key.as_str() == "output.recipients.count"
                        && field.value.to_string().parse::<usize>().unwrap() > 1)
            );
        }
    }
}

fn has_field(span: &opentelemetry_sdk::trace::SpanData, key: &str, value: &str) -> bool {
    span.attributes
        .iter()
        .any(|field| field.key.as_str() == key && field.value.to_string() == value)
}

fn assert_currency_grant_writes(id: i64, spans: &[opentelemetry_sdk::trace::SpanData]) {
    for (currency, column) in [
        ("Credits", "credits"),
        ("Gold", "gold"),
        ("Bonds", "bonds"),
        ("FreeXp", "free_xp"),
        ("EquipmentComponents", "equipment_components"),
    ] {
        let decision = spans
            .iter()
            .find(|span| {
                span.name == "accounts.grants.grant"
                    && has_field(span, "input.currency", currency)
                    && has_field(span, "input.amount", "31")
                    && spans.iter().any(|parent| {
                        parent.span_context.span_id() == span.parent_span_id
                            && has_field(parent, "user.id", &id.to_string())
                    })
            })
            .unwrap();
        let transaction = spans
            .iter()
            .find(|span| {
                span.name == "accounts.postgres.save_progression"
                    && span.span_context.trace_id() == decision.span_context.trace_id()
            })
            .unwrap();
        assert!(has_field(transaction, "output.outcome", "committed"));
        let statement = format!(
            "UPDATE accounts.accounts SET {column}=$3, revision=$4 WHERE id=$1 AND revision=$2"
        );
        let sql = transaction_statements(transaction, spans);
        assert_eq!(sql, ["BEGIN", statement.as_str(), "COMMIT"]);
    }
    let stale = spans
        .iter()
        .find(|span| {
            span.name == "accounts.postgres.save_progression"
                && has_field(span, "user.id", &id.to_string())
                && has_field(span, "output.outcome", "stale")
        })
        .unwrap();
    assert!(
        spans
            .iter()
            .any(|span| span.parent_span_id == stale.span_context.span_id()
                && has_field(span, "db.query.text", "ROLLBACK"))
    );
}

const DEPOT_GRANT_UPDATE: &str = "UPDATE accounts.accounts SET progression=jsonb_set(progression,ARRAY['depot',$3],to_jsonb($4::bigint)), revision=$5 WHERE id=$1 AND revision=$2";

fn transaction_statements(
    transaction: &opentelemetry_sdk::trace::SpanData,
    spans: &[opentelemetry_sdk::trace::SpanData],
) -> Vec<String> {
    spans
        .iter()
        .filter(|span| span.parent_span_id == transaction.span_context.span_id())
        .flat_map(|span| &span.attributes)
        .filter(|field| field.key.as_str() == "db.query.text")
        .map(|field| field.value.to_string())
        .collect()
}

fn assert_recruit_decision(
    account: i64,
    recruit: i32,
    spans: &[opentelemetry_sdk::trace::SpanData],
) {
    for outcome in ["granted", "already_owned"] {
        let decision = spans
            .iter()
            .find(|decision| {
                decision.name == "accounts.crew.grant_special_recruit"
                    && has_field(decision, "output.outcome", outcome)
                    && spans.iter().any(|parent| {
                        parent.name == "accounts.grants.add_special_recruit"
                            && decision.parent_span_id == parent.span_context.span_id()
                            && has_field(parent, "input.item", &recruit.to_string())
                            && has_field(parent, "user.id", &account.to_string())
                    })
            })
            .unwrap();
        assert!(has_field(decision, "ddd.bounded_context.name", "accounts"));
        assert!(has_field(
            decision,
            "input.nation",
            &(recruit >> 16).to_string()
        ));
        assert!(has_field(
            decision,
            "input.group",
            &(recruit & 0xffff).to_string()
        ));
        assert_eq!(
            matches!(decision.status, opentelemetry::trace::Status::Error { .. }),
            outcome == "already_owned"
        );
    }
}

fn depot_count(cache: &Pickle, item_type: i32, id: i32) -> i64 {
    let Pickle::Dict(inventory) = dict(cache, "inventory") else {
        panic!("Missing garage inventory");
    };
    let Pickle::Dict(stock) = &inventory[&Pickle::from(item_type)] else {
        panic!("Missing depot item table");
    };
    let Pickle::I64(quantity) = stock[&Pickle::from(id)] else {
        panic!("Missing depot stock");
    };
    quantity
}

fn assert_new_grant_traces(
    veteran: u16,
    skin_item: i32,
    spans: &[opentelemetry_sdk::trace::SpanData],
) {
    let has = |span: &opentelemetry_sdk::trace::SpanData, key: &str, expected: &str| {
        span.attributes
            .iter()
            .any(|attr| attr.key.as_str() == key && attr.value.to_string() == expected)
    };
    for (operation, item_attribute, item) in [
        ("accounts.cosmetics.add_style", "input.style_id", "506"),
        (
            "accounts.cosmetics.add_style",
            "input.style_id",
            &veteran.to_string(),
        ),
        (
            "accounts.grants.grant_depot_stock",
            "input.item",
            &skin_item.to_string(),
        ),
        ("accounts.grants.add_special_recruit", "output.member", ""),
    ] {
        let gateway = spans
            .iter()
            .filter(|span| span.name == "player_sessions.gateway.grant")
            .find(|gateway| {
                spans.iter().any(|plan| {
                    plan.name == "accounts.grants.plan_grant"
                        && plan.parent_span_id == gateway.span_context.span_id()
                        && spans.iter().any(|child| {
                            child.parent_span_id == plan.span_context.span_id()
                                && child.name == operation
                                && !matches!(
                                    child.status,
                                    opentelemetry::trace::Status::Error { .. }
                                )
                                && if item.is_empty() {
                                    child
                                        .attributes
                                        .iter()
                                        .any(|attr| attr.key.as_str() == item_attribute)
                                } else {
                                    has(child, item_attribute, item)
                                }
                        })
                })
            })
            .unwrap_or_else(|| panic!("Missing live grant trace for {operation}"));
        let response = spans
            .iter()
            .find(|span| {
                span.parent_span_id == gateway.span_context.span_id()
                    && span.name == "player_sessions.gateway.grant_response"
            })
            .unwrap();
        assert!(has(response, "output.success", "true"));
    }
}

fn assert_depot_grant_trace(account: i64, item: i32, spans: &[opentelemetry_sdk::trace::SpanData]) {
    let has = |span: &opentelemetry_sdk::trace::SpanData, key: &str, expected: &str| {
        span.attributes.iter().any(|attribute| {
            attribute.key.as_str() == key && attribute.value.to_string() == expected
        })
    };
    for (count, success) in [("3", true), ("101", false)] {
        let (gateway, plan, depot) = spans
            .iter()
            .filter(|span| {
                span.name == "player_sessions.gateway.grant"
                    && has(span, "user.id", &account.to_string())
            })
            .find_map(|gateway| {
                let plan = spans.iter().find(|plan| {
                    plan.name == "accounts.grants.plan_grant"
                        && plan.parent_span_id == gateway.span_context.span_id()
                })?;
                let depot = spans.iter().find(|span| {
                    span.name == "accounts.grants.grant_depot_stock"
                        && span.parent_span_id == plan.span_context.span_id()
                        && has(span, "input.item", &item.to_string())
                        && has(span, "input.count", count)
                })?;
                Some((gateway, plan, depot))
            })
            .unwrap();
        let in_trace = |name: &'static str| {
            spans.iter().filter(move |span| {
                span.name == name && span.span_context.trace_id() == gateway.span_context.trace_id()
            })
        };
        let request = in_trace("player_sessions.grants.grant").next().unwrap();
        let reply = in_trace("player_sessions.gateway.grant_response")
            .next()
            .unwrap();
        assert_eq!(gateway.parent_span_id, request.span_context.span_id());
        assert_eq!(reply.parent_span_id, gateway.span_context.span_id());
        assert!(has(
            reply,
            "output.success",
            if success { "true" } else { "false" }
        ));

        if success {
            assert!(has(depot, "output.owned.count", "5"));
            assert!(
                plan.attributes
                    .iter()
                    .any(|attr| attr.key.as_str() == "output.revision")
            );
            let write = in_trace("accounts.postgres.save_progression")
                .next()
                .unwrap();
            let sql = transaction_statements(write, spans);
            assert_eq!(sql, ["BEGIN", DEPOT_GRANT_UPDATE, "COMMIT"]);
            let publish = in_trace("player_sessions.publish_account_change")
                .next()
                .unwrap();
            assert_eq!(publish.parent_span_id, reply.span_context.span_id());
            assert!(in_trace("mercury.response").any(|span| {
                span.parent_span_id == publish.span_context.span_id()
                    && has(span, "rpc.method", "update")
                    && has(span, "output.delivery", "sent")
            }));
        } else {
            assert!(matches!(
                depot.status,
                opentelemetry::trace::Status::Error { .. }
            ));
            assert_eq!(in_trace("accounts.postgres.save_progression").count(), 0);
        }
    }
}

fn sync(peer: &mut Peer, script: &ScriptDispatch, request: i16) -> Pickle {
    peer.command(
        script,
        "doCmdInt3",
        vec![
            Value::Int16(request),
            Value::Int16(100),
            Value::Int64(0),
            Value::Int64(0),
            Value::Int64(0),
        ],
    );
    peer.until(script, |p| p.has_resource(request as u16));
    peer.resource(request as u16)
}
